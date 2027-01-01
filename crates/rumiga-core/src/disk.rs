//! DF0 wiring. Mechanical rotation, serial shifts and RAM ownership are
//! distinct even when a cell edge coincides with a bus transfer.
use crate::{DiskDirection, MachineState, Reply, Tick, io::Io};
use DiskDirection::{Read, Write};
use rumiga_agnus::{Beat, CCK, Command};
use rumiga_memory::{sample, strobe};
use rumiga_paula::WritePulse;
use rumiga_signals::Lanes;

#[derive(Default, Debug, Eq, PartialEq, Clone, Copy)]
pub struct DiskView {
    pub direction: Option<DiskDirection>,
    pub remaining: u16,
    pub address: u32,
    pub pending: Option<Beat>,
    pub depth: u8,
    pub block_pending: bool,
}

impl Io {
    pub(crate) const fn disk_view(&self) -> DiskView {
        DiskView {
            direction: self.dma.direction(),
            remaining: self.dma.remaining(),
            address: self.dma.address(),
            pending: self.dma.pending(),
            depth: self.paula.occupied(),
            block_pending: self.paula.block_pending(),
        }
    }
    const fn finish(&mut self) {
        self.dma.stop();
        self.paula.block_done();
    }
    // Idle comparison is observable at disk register service or the
    // horizontal service edge. Neither event advances the physical track.
    pub(crate) fn idle_sync(&mut self, present: bool) {
        let idle = if self.drive.selected() {
            self.drive.running() && !present
        } else {
            self.select_driven()
        };
        if idle && self.dma.direction() != Some(Write) {
            self.paula.idle_sync();
        }
    }

    pub(crate) fn disk_register(
        &mut self,
        reg: u16,
        data: Option<u16>,
        medium: Option<&crate::Medium<'_>>,
    ) -> Reply {
        if matches!(
            (reg, data),
            (0x01a, None) | (0x024 | 0x07e | 0x09e, Some(_))
        ) {
            let present = medium.is_some();
            self.close_read(medium, false);
            self.idle_sync(present);
        }
        match (reg, data) {
            (0x010, None) => return Reply::Data(self.paula.adkconr()),
            (0x01a, None) => {
                return Reply::Data(self.paula.byter(
                    self.control.disk() && self.dma.direction().is_some(),
                    self.dma.direction() == Some(Write),
                ));
            }
            (0x020 | 0x022, Some(v)) => self.dma.pointer(reg == 0x020, v),
            (0x024, Some(v)) => match self.dma.length(v) {
                Command::Arm | Command::Reload => {}
                Command::Abort => self.paula.clear_disk(),
                Command::Start => {
                    self.paula.start_disk();
                    if self.buffered.is_some() {
                        self.drive.restart_window();
                    }
                    if self.dma.remaining() == 0 && !self.paula.waiting()
                        || self.dma.direction() == Some(Write) && self.dma.remaining() == 1
                    {
                        self.finish();
                    }
                }
            },
            (0x07e, Some(v)) => self.paula.dsksync(v),
            (0x09e, Some(v)) => self.paula.adkcon(v),
            _ => return Reply::NoSelect,
        }
        Reply::Applied
    }

    pub(crate) const fn channel(&self) -> Option<DiskDirection> {
        if self.control.disk() {
            self.dma.direction()
        } else {
            None
        }
    }

    pub(crate) fn transmitting(&self) -> bool {
        self.channel() == Some(Write) && !self.paula.waiting()
    }

    pub(crate) fn serial(&mut self, bit: Option<bool>, channel: Option<DiskDirection>) {
        let Some(word) = self.paula.cell(bit, channel) else {
            if channel.is_some()
                && self.dma.remaining() == 0
                && self.paula.occupied() == 0
                && !self.paula.waiting()
            {
                self.finish();
            }
            return;
        };
        if self.dma.remaining() == 0 {
            return;
        }
        if channel == Some(Read) {
            // A final receive with an empty FIFO completes before insertion.
            if self.dma.remaining() == 1 && self.paula.occupied() == 0 {
                self.finish();
                return;
            }
            if !self.paula.offer_word(word) {
                return;
            }
        }
        self.dma.counted();
        if channel == Some(Write) && self.dma.remaining() == 0 {
            self.finish();
        }
    }

    fn bus(&mut self, now: Tick, chip: &mut [u8]) {
        if let Some(beat) = self.dma.retire() {
            let addr = beat.address as usize;
            match beat.direction {
                Read => {
                    if let Some(word) = self.paula.take_word() {
                        assert!(strobe(chip, addr, Lanes::Both, word));
                        if self.dma.read_complete(beat.slot, self.paula.occupied()) {
                            self.finish();
                        }
                    }
                }
                Write => {
                    let value = sample(chip, addr).expect("A500 DMA address");
                    assert!(self.paula.offer_word(value));
                }
            }
        }
        self.dma.grant(now, self.paula.occupied(), self.control);
    }
}

impl MachineState<'_> {
    pub(crate) fn disk_tick(&mut self, now: Tick, service: bool, drive_write: bool) {
        let io = &mut self.fabric.io;
        let channel = io.channel();
        let tx = io.transmitting();
        let outgoing = if tx { io.paula.write_pulse(now) } else { None };
        let disk = if self.fabric.removed {
            None
        } else {
            self.disk.as_mut()
        };
        let present = disk.is_some();
        let phase = io.raster.phase(now);
        let line = !io.raster.held() && service;
        if io.buffered.is_some() && !tx {
            io.buffered_tick(disk.as_deref(), phase, service, drive_write);
            if present {
                io.drive.spin_tick();
            }
        } else {
            let pulse = io
                .drive
                .tick(disk, outgoing.map(|p| matches!(p, WritePulse::Data(true))));
            if pulse.index {
                io.index();
            }
            let sample = io.paula.sample(!tx && pulse.bit == Some(true));
            if matches!(outgoing, Some(WritePulse::Data(_))) {
                io.serial(None, channel);
            } else if !tx && let Some(bit) = sample {
                let connected = io.drive.selected() && io.drive.running() && present;
                io.serial((connected || bit).then_some(bit), channel);
            }
        }
        if line && !io.line_pending() {
            io.idle_sync(present);
        }
        if !io.raster.held()
            && now.0.is_multiple_of(CCK)
            && (io.dma.direction().is_some() || io.dma.occupied())
        {
            io.bus(phase, &mut self.ram[..self.board.chip_bytes()]);
        }
    }
}
