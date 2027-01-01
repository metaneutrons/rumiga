use crate::{Error, Lanes, MachineState, Tick};
use rumiga_gary::{Select, decode};
use rumiga_memory::{sample, strobe};
use rumiga_signals::Clock;

/// External test pins, driven at a specified tick. Word addresses must be even.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Overlay(bool),
    Read(u32),
    Write(u32, Lanes, u16),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reply {
    Applied,
    Data(u16),
    ReadOnly,
    NoSelect,
    Unaligned,
}

/// The single-entry stimulus slot bounds this interval to at most one reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interval {
    pub end: Tick,
    pub e_edges: u64,
    pub observation: Option<(Tick, Reply)>,
}

#[derive(Clone, Copy)]
pub struct Fabric {
    pub now: Tick,
    e: Clock,
    pub overlay: bool,
    pending: Option<(Tick, Input)>,
}

impl Default for Fabric {
    fn default() -> Self {
        Self {
            now: Tick(0),
            e: Clock::new(1, 40).expect("fixed E period"),
            overlay: true,
            pending: None,
        }
    }
}

impl Fabric {
    pub const fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub const fn schedule(&mut self, at: Tick, input: Input) -> Result<(), Error> {
        if at.0 <= self.now.0 {
            return Err(Error::Late);
        }
        if self.pending.is_some() {
            return Err(Error::Full);
        }
        self.pending = Some((at, input));
        Ok(())
    }
}

impl MachineState<'_> {
    pub(crate) fn advance(&mut self, ticks: u64) -> Result<Interval, Error> {
        let end = self.fabric.now.after(ticks).ok_or(Error::TimeOverflow)?;
        let mut result = Interval {
            end,
            e_edges: 0,
            observation: None,
        };
        while self.fabric.now < end {
            self.fabric.now.0 += 1;
            result.e_edges += self.fabric.e.advance(1);
            if let Some((at, input)) = self.fabric.pending
                && at == self.fabric.now
            {
                self.fabric.pending = None;
                result.observation = Some((at, self.apply(input)));
            }
        }
        Ok(result)
    }

    pub(crate) fn apply(&mut self, input: Input) -> Reply {
        let (address, write) = match input {
            Input::Overlay(level) => {
                self.fabric.overlay = level;
                return Reply::Applied;
            }
            Input::Read(addr) => (addr, None),
            Input::Write(addr, lanes, data) => (addr, Some((lanes, data))),
        };
        if !address.is_multiple_of(2) {
            return Reply::Unaligned;
        }
        let (chip, slow) = self.ram.split_at_mut(self.board.chip_bytes());
        let (bank, offset) = match decode(address, self.fabric.overlay, self.board.expanded()) {
            Some(Select::Chip(i)) => (chip, i),
            Some(Select::Slow(i)) => (slow, i),
            Some(Select::Rom(i)) => {
                return if write.is_some() {
                    Reply::ReadOnly
                } else {
                    read(self.rom, i)
                };
            }
            None => return Reply::NoSelect,
        };
        if let Some((lanes, data)) = write {
            assert!(
                strobe(bank, offset, lanes, data),
                "decoded address must fit physical RAM"
            );
            Reply::Applied
        } else {
            read(bank, offset)
        }
    }
}

fn read(bank: &[u8], offset: usize) -> Reply {
    Reply::Data(sample(bank, offset).expect("decoded address must fit physical bank"))
}
