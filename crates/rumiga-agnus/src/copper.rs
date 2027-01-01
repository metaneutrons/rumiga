//! OCS Copper on the short PAL raster. See `WinUAE` 877cde8b custom.cpp
//! `generate_copper`, `process_copper`, `coppercomp` and `COPJMP`.
use super::{CCK, DmaControl, Owner, Pal, Raster, SLOTS};
use rumiga_signals::Tick;

#[derive(Clone, Copy, Default)]
enum Stage {
    #[default]
    Halt,
    Reload(usize),
    First,
    Second,
    Drain,
    Compare,
    Skip,
}

#[derive(Clone, Copy)]
enum Fetch {
    Dummy,
    Reload(usize),
    First,
    Second,
}

/// A committed Chip RAM read and any simultaneous custom register write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CopperBeat {
    pub address: u32,
    pub data: u16,
    pub write: Option<(u16, u16)>,
}

#[derive(Clone, Copy, Default)]
pub struct Copper {
    lists: [u32; 2],
    pc: u32,
    danger: bool,
    stage: Stage,
    first: u16,
    second: u16,
    skip: bool,
    restart: Option<(usize, u8)>,
    enabled: bool,
    pending: Option<(u32, Fetch)>,
    bus: Option<CopperBeat>,
}

impl Copper {
    /// COPCON, COP1LC/COP2LC or a COPJMP strobe. Pointers are even
    /// byte addresses on the OCS 512 KiB bus.
    pub const fn write(&mut self, reg: u16, value: u16) {
        match reg {
            0x02e => self.danger = value & 2 != 0,
            0x080 | 0x082 | 0x084 | 0x086 => {
                let ptr = &mut self.lists[((reg >> 2) & 1) as usize];
                *ptr = if reg & 2 == 0 {
                    (*ptr & 0xffff) | (((value & 7) as u32) << 16)
                } else {
                    (*ptr & 0x70000) | ((value & 0xfffe) as u32)
                };
            }
            0x088 | 0x08a => self.restart = Some((((reg >> 1) & 1) as usize, 2)),
            _ => {}
        }
    }

    #[must_use]
    pub const fn bus(&self) -> Option<CopperBeat> {
        self.bus
    }

    #[must_use]
    pub const fn address(&self) -> Option<u32> {
        match self.pending {
            Some((address, _)) => Some(address),
            None => None,
        }
    }

    fn decode(&mut self, data: u16) -> Option<(u16, u16)> {
        self.second = data;
        let skip = core::mem::take(&mut self.skip);
        if self.first & 1 != 0 {
            self.stage = Stage::Drain;
            return None;
        }
        let reg = self.first & 0x1fe;
        if reg < if self.danger { 0x40 } else { 0x80 } {
            self.stage = Stage::Halt;
            return None;
        }
        self.stage = Stage::First;
        (!skip).then_some((reg, data))
    }

    /// Retire the last address phase before evaluating the next request.
    /// A broken rollover read does not load either IR or advance the PC.
    pub fn retire(&mut self, data: u16) -> Option<(u16, u16)> {
        self.bus = None;
        let (address, fetch) = self.pending.take()?;
        let mut write = None;
        match fetch {
            Fetch::Dummy => {}
            Fetch::Reload(list) => {
                self.pc = self.lists[list];
                self.stage = Stage::First;
            }
            Fetch::First | Fetch::Second => {
                self.pc = (address + 2) & 0x7fffe;
                if matches!(fetch, Fetch::First) {
                    self.first = data;
                    self.stage = Stage::Second;
                } else {
                    write = self.decode(data);
                }
            }
        }
        self.bus = Some(CopperBeat {
            address,
            data,
            write,
        });
        write
    }

    const fn reached(&self, beam: u16, busy: bool) -> bool {
        // Bit 15 disables the blitter test. Vertical bit 7 always compares.
        let mask = (self.second | 0x8000) & 0xfffe;
        (!busy || self.second & 0x8000 != 0) && (beam & mask) >= (self.first & mask)
    }

    const fn request(&mut self, beam: u16, busy: bool) -> Option<Fetch> {
        match self.stage {
            Stage::Halt => return None,
            Stage::Reload(list) => return Some(Fetch::Reload(list)),
            Stage::First => return Some(Fetch::First),
            Stage::Second => return Some(Fetch::Second),
            Stage::Drain => self.stage = Stage::Compare,
            Stage::Compare => {
                if self.second & 1 != 0 {
                    self.stage = Stage::Skip;
                } else if self.reached(beam, busy) {
                    self.stage = Stage::First;
                }
            }
            Stage::Skip => {
                self.skip = self.reached(beam, busy);
                return Some(Fetch::First);
            }
        }
        None
    }

    /// Once per CCK after retirement. DMACON feeds the following CCK.
    /// The caller supplies the same raster that generates the refresh strobes.
    pub fn clock(&mut self, at: Tick, raster: &Raster, control: DmaControl, busy: bool) {
        let active = self.enabled;
        self.enabled = control.copper();
        if let Some((list, delay)) = self.restart {
            if delay == 1 {
                self.stage = Stage::Reload(list);
                self.skip = false;
                self.restart = None;
            } else {
                self.restart = Some((list, delay - 1));
            }
        }
        if Raster::line_start(at) && raster.line == 0 {
            self.restart = Some((0, 2));
        }
        if !active {
            return;
        }
        let phase = Pal::from_reset(at);
        let slot = Pal::owner(Tick(phase.0 + CCK), true);
        let h = (at.0 / CCK) % SLOTS;
        let beam = (raster.comparator_line << 8) | u16::from(h.to_le_bytes()[0]);
        match slot {
            Owner::Copper => {
                if let Some(fetch) = self.request(beam, busy) {
                    self.pending = Some((self.pc, fetch));
                }
            }
            Owner::Dummy if matches!(self.stage, Stage::First | Stage::Second | Stage::Skip) => {
                self.pending = Some((0, Fetch::Dummy));
            }
            _ => {}
        }
    }
}
