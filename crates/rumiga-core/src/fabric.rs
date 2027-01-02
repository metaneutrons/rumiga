use crate::io::Io;
use crate::{Error, Lanes, MachineState, Output, Tick};
use rumiga_gary::{Select, decode};
use rumiga_memory::{sample, strobe};
use rumiga_signals::E_PERIOD;

/// CIA-B PRB and DDRB both change the pins sampled by DF0.
pub const fn drive_port(select: Select) -> bool {
    matches!(select, Select::CiaB(1 | 3))
}

/// External test pins, driven at a specified tick. Word addresses must be even.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Overlay(bool),
    Port(crate::GamePort, crate::PortInput),
    /// Raw Amiga make or break code (bit 7 is release), before wire encoding.
    Key(u8),
    /// Rising edges on the active-low sync outputs, independently driven.
    VsyncEnd,
    HsyncEnd,
    /// Bench injection at the disk word boundary and committed receiver read.
    DiskWord(u16),
    DiskAccept,
    /// Disconnect DF0 at the specified tick. The surface remains available
    /// for collection through `MachineController::eject`.
    Eject,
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
    Busy,
}

/// The single-entry stimulus slot bounds this interval to at most one reply.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interval {
    pub end: Tick,
    pub e_edges: u64,
    pub observation: Option<(Tick, Reply)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    At(Tick),
    Wrap,
}

#[derive(Clone, Copy)]
pub struct Fabric {
    pub now: Tick,
    pub(crate) io: Io,
    pub overlay: bool,
    pub(crate) removed: bool,
    pending: Option<(Trigger, Input)>,
}

impl Default for Fabric {
    fn default() -> Self {
        Self {
            now: Tick(0),
            io: Io::default(),
            overlay: true,
            removed: false,
            pending: None,
        }
    }
}

impl Fabric {
    pub const fn eject_pending(&self) -> bool {
        matches!(self.pending, Some((_, Input::Eject)))
    }
    pub const fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub const fn schedule(&mut self, at: Trigger, input: Input) -> Result<(), Error> {
        if matches!(at, Trigger::At(t) if t.0<=self.now.0) {
            return Err(Error::Late);
        }
        if self.pending.is_some() || (matches!(input, Input::Key(_)) && self.io.keyboard.full()) {
            return Err(Error::Full);
        }
        self.pending = Some((at, input));
        Ok(())
    }
}

impl MachineState<'_> {
    pub(crate) fn advance_observed(
        &mut self,
        ticks: u64,
        strobe: Option<Select>,
        output: &mut impl Output,
        mut observe: impl FnMut(Tick, &Io, (u16, u16)),
    ) -> Result<Interval, Error> {
        let end = self.fabric.now.after(ticks).ok_or(Error::TimeOverflow)?;
        let mut result = Interval {
            end,
            e_edges: 0,
            observation: None,
        };
        while self.fabric.now < end {
            self.fabric.io.emit_audio(self.fabric.now, output);
            self.fabric.now.0 += 1;
            let now = self.fabric.now;
            result.e_edges += u64::from(now.0.is_multiple_of(E_PERIOD));
            // Emit the completed dot before accepting bus strobes on this edge.
            if now.0.is_multiple_of(2) && !self.fabric.io.raster.held() {
                let phase =
                    rumiga_agnus::Pal::from_reset(self.fabric.io.raster.phase(Tick(now.0 - 2)));
                let dot = u16::try_from(phase.0 / 2).expect("PAL horizontal phase");
                output.video(now, self.fabric.io.denise.clock(dot));
            }
            let service = self.fabric.io.tick(now);
            // The drive disconnects before the next possible cell sample.
            if self.fabric.pending == Some((Trigger::At(now), Input::Eject)) {
                self.fabric.pending = None;
                result.observation = Some((now, self.apply(Input::Eject)));
            }
            let drive_write = service
                && (now == end && strobe.is_some_and(drive_port)
                    || self.scheduled_drive_write(now));
            self.disk_tick(now, service, drive_write);
            self.audio_tick(now);
            // The dispatch tap precedes this CCK's custom write. A settled
            // pin view includes that write, even on a shared timestamp.
            let paula = &self.fabric.io.paula;
            let interrupts = (paula.enabled(), paula.requests());
            if now.0.is_multiple_of(rumiga_signals::CCK) && !self.fabric.io.raster.held() {
                self.chip_tick(now);
            }
            if let Some((trigger, input)) = self.fabric.pending
                && match trigger {
                    Trigger::At(t) => t == now,
                    Trigger::Wrap => {
                        let raster = &self.fabric.io.raster;
                        raster.field_start(raster.phase(now))
                    }
                }
            {
                self.fabric.pending = None;
                result.observation = Some((now, self.apply(input)));
            }
            if service && !(strobe.is_some() && now == end) {
                self.settle_disk_line();
            }
            observe(now, &self.fabric.io, interrupts);
        }
        Ok(result)
    }

    fn scheduled_drive_write(&self, now: Tick) -> bool {
        matches!(self.fabric.pending,
            Some((Trigger::At(t), Input::Write(addr, _, _)))
            if t == now && self.route(addr).is_some_and(drive_port))
    }

    fn chip_tick(&mut self, master: Tick) {
        use rumiga_agnus::{CCK, Pal};
        let now = self.fabric.io.raster.phase(master);
        let io = &mut self.fabric.io;
        let data = io.copper.address().map_or(0, |address| {
            sample(&self.ram[..self.board.chip_bytes()], address as usize).expect("OCS Chip RAM")
        });
        let write = io.copper.retire(data);
        let chip = &mut self.ram[..self.board.chip_bytes()];
        let word = io.blitter.read_address().map_or(0, |address| {
            sample(chip, address as usize).expect("OCS Chip RAM")
        });
        io.blitter.retire(word);
        if let Some(beat) = io.blitter.bus() {
            io.chip_latch = beat.data;
            if beat.is_write() {
                assert!(strobe(chip, beat.address as usize, Lanes::Both, beat.data));
            }
        }
        let word = io.sprites.view().grant.map_or(0, |grant| {
            sample(chip, grant.address as usize).expect("OCS Chip RAM")
        });
        io.sprites
            .clock(now, &io.raster, io.control, io.bitplanes.running(), word);
        let sprites = io.sprites.view();
        if let Some(fetch) = sprites.fetch {
            io.chip_latch = fetch.data;
            io.denise.write(fetch.grant.reg, fetch.data);
        }
        let word = io.bitplanes.view().grant.map_or(0, |grant| {
            sample(chip, grant.address as usize).expect("OCS Chip RAM")
        });
        io.bitplanes.clock(now, &io.raster, io.control, word);
        let planes = io.bitplanes.view();
        if let Some(fetch) = planes.fetch {
            io.chip_latch = fetch.data;
            io.denise
                .write(0x110 + 2 * u16::from(fetch.plane - 1), fetch.data);
        }
        let reserved = sprites.grant.is_some()
            || planes.grant.is_some()
            || io.dma.pending().is_some()
            || io.audio.view().grant.is_some();
        io.copper.clock(
            now,
            &io.raster,
            io.control,
            io.blitter.copper_busy(),
            reserved,
        );
        let next = Tick(Pal::from_reset(now).0 + CCK);
        let free = Pal::available(next, io.copper.address().is_some(), reserved);
        // The current CPU request can only lose another slot if this
        // data phase is occupied. A successful grant ends the streak.
        let wait = if io.cpu_slot(master) {
            0
        } else {
            io.cpu_wait.saturating_add(1)
        };
        if io.blitter.clock(io.control, free, wait) {
            io.paula.blitter_done();
        }
        if let Some((reg, value)) = write {
            self.transfer_word(Select::Custom(reg), Lanes::Both, Some(value));
        }
    }

    fn apply(&mut self, input: Input) -> Reply {
        let (address, write) = match input {
            Input::VsyncEnd => return self.fabric.io.sync(true, self.fabric.now),
            Input::HsyncEnd => return self.fabric.io.sync(false, self.fabric.now),
            Input::DiskWord(v) => return self.fabric.io.receive(v),
            Input::Eject => {
                self.fabric.io.exchange_drive(self.disk.as_ref());
                self.fabric.removed = true;
                return Reply::Applied;
            }
            Input::DiskAccept => return self.fabric.io.take_word(),
            Input::Port(port, event) => {
                self.fabric.io.port_input(port, event);
                return Reply::Applied;
            }
            Input::Key(code) => {
                self.fabric.io.keyboard.enqueue(code);
                return Reply::Applied;
            }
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
        let Some(select) = self.route(address) else {
            return Reply::NoSelect;
        };
        let lanes = write.map_or(Lanes::Both, |w| w.0);
        self.strobe_word(select, lanes, write.map(|w| w.1))
    }

    pub(crate) const fn route(&self, address: u32) -> Option<Select> {
        decode(address & !1, self.fabric.overlay, self.board.expanded())
    }

    pub(crate) fn strobe_word(&mut self, select: Select, lanes: Lanes, data: Option<u16>) -> Reply {
        let reply = self.transfer_word(select, lanes, data);
        if matches!(
            select,
            Select::Chip(_) | Select::Slow(_) | Select::Custom(_) | Select::LocalCustom(_)
        ) {
            if let Some(value) = data {
                self.fabric.io.chip_latch = value;
            } else if let Reply::Data(value) = reply {
                self.fabric.io.chip_latch = value;
            }
        }
        reply
    }

    fn transfer_word(&mut self, select: Select, lanes: Lanes, data: Option<u16>) -> Reply {
        let (chip, slow) = self.ram.split_at_mut(self.board.chip_bytes());
        let (bank, offset) = match select {
            Select::CiaA(reg) => {
                let pins = self.fabric.io.drive.status(self.medium());
                self.fabric.io.status(pins);
                let reply = self.fabric.io.cia(false, reg, lanes, data);
                if matches!(reply, Reply::Applied) && matches!(reg, 0 | 2) {
                    self.fabric.overlay = self.fabric.io.overlay();
                }
                return reply;
            }
            Select::CiaB(reg) => {
                let io = &mut self.fabric.io;
                let reply = io.cia(true, reg, lanes, data);
                if matches!(reply, Reply::Applied) && drive_port(select) {
                    io.select_drive(!self.fabric.removed && self.disk.is_some());
                }
                return reply;
            }
            Select::Custom(reg) | Select::LocalCustom(reg) => {
                if matches!(reg, 0x004 | 0x006) {
                    // VPOSR and VHPOSR still complete the write half of
                    // a read-modify-write. The beam write ports have separate offsets.
                    if data.is_some() {
                        return Reply::ReadOnly;
                    }
                    let (high, low) = self.fabric.io.raster.position(self.fabric.now);
                    return Reply::Data(if reg == 4 { high } else { low });
                }
                let medium = if self.fabric.removed {
                    None
                } else {
                    self.disk.as_ref()
                };
                return self.fabric.io.custom(reg, lanes, data, medium);
            }
            Select::VacantChipBus | Select::EmptyExtension => return Reply::NoSelect,
            Select::Chip(i) => (chip, i),
            Select::Slow(i) => (slow, i),
            Select::Rom(i) => {
                return if data.is_some() {
                    Reply::ReadOnly
                } else {
                    read(self.rom, i)
                };
            }
        };
        if let Some(data) = data {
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
