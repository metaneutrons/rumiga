//! Optional timing of a buffered DD image. `WinUAE` 877cde8b disk.cpp
//! `DISK_update`, `DISK_update_predict`, `drive_motor` and `rand_shifter`.
//! Only the DKRD source differs. No second FIFO, DMA or interrupt path.
use crate::{Medium, io::Io};
use rumiga_agnus::PAL_LINE_TICKS;
use rumiga_signals::{DD_CELL, TICKS_PER_CCK};

#[derive(Clone, Copy)]
pub struct Clock {
    elapsed: u16,
    until_sample: u8,
    random: u32,
    held_service: Option<u16>,
}

impl Clock {
    pub(crate) const fn new(seed: u32) -> Self {
        Self {
            elapsed: 0,
            held_service: None,
            until_sample: DD_CELL,
            random: if seed == 0 { 1 } else { seed },
        }
    }

    const fn draw(&mut self) -> u32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random
    }

    // WinUAE custom.cpp fakehsync_handler keeps disk service running
    // while external sync stops Agnus. This does not emit a board sync,
    // a raster wrap or a DMAL grant. DISK_update uses horizontal position,
    // so the first real strobe after release closes a whole line too.
    const fn hold(&mut self) -> bool {
        let Some(left) = self.held_service else {
            self.held_service = Some(PAL_LINE_TICKS);
            return false;
        };
        if left > 1 {
            self.held_service = Some(left - 1);
            return false;
        }
        self.held_service = Some(PAL_LINE_TICKS);
        self.elapsed = PAL_LINE_TICKS + TICKS_PER_CCK as u16;
        true
    }

    // One CCK separates the disk horizontal origin from the line callback.
    // Register strobes use horizontal coordinates. Line-to-line service
    // still spans exactly one line. Keep the offset out of the DD period.
    const fn close(&mut self, line: bool) -> u16 {
        let ticks = self.elapsed;
        self.elapsed = if line { TICKS_PER_CCK as u16 } else { 0 };
        self.until_sample = DD_CELL;
        self.draw(); // update_jitter consumes one draw per disk service.
        ticks.saturating_sub(self.elapsed)
    }
}

impl Io {
    // A replacement cannot contribute data to time spent on the old
    // surface. Consume complete windows before disconnecting its pins.
    pub(crate) fn exchange_drive(&mut self, old: Option<&Medium<'_>>) {
        if let Some(clock) = &mut self.buffered {
            let ticks = core::mem::take(&mut clock.elapsed);
            clock.until_sample = DD_CELL;
            if !self.transmitting() {
                self.read_batch(old, ticks);
            }
        }
        self.drive.exchange();
    }

    pub(crate) fn select_drive(&mut self, present: bool) {
        let running = self.drive.running();
        let stepped = self.drive.select(self.drive_lines(), present);
        let Some(clock) = &mut self.buffered else {
            return;
        };
        let started = !running && self.drive.running();
        if running != self.drive.running() {
            clock.draw(); // ready delay on either motor edge
        }
        // disk.cpp drive_step and drive_motor both call rand_shifter.
        // The shifter sees the edge only with selection still asserted.
        if (started || stepped) && self.drive.selected() {
            let count = 1 + ((clock.draw() >> 4) & 7);
            for _ in 0..count {
                self.paula.shift_bit(clock.draw() & 0x1000 != 0);
            }
        }
    }

    pub(crate) fn buffered_tick(&mut self, disk: Option<&Medium<'_>>, line: bool) {
        let Some(clock) = &mut self.buffered else {
            return;
        };
        if self.raster.held() {
            if clock.hold() {
                self.close_read(disk, true);
            }
            return;
        }
        if clock.held_service.take().is_some() {
            clock.elapsed = PAL_LINE_TICKS;
        } else {
            clock.elapsed += 1;
        }
        if line {
            self.close_read(disk, true);
            return;
        }
        // Outside a transfer the selection at service applies to the
        // whole interval. Active DMA also has sub-line deadlines.
        if self.dma.direction().is_none() || clock.until_sample == 0 {
            return;
        }
        clock.until_sample -= 1;
        if clock.until_sample == 0 && self.drive.running() && disk.is_some() {
            clock.elapsed -= u16::from(DD_CELL);
            clock.until_sample = DD_CELL;
            self.read_batch(disk, u16::from(DD_CELL));
        }
    }

    pub(crate) fn close_read(&mut self, disk: Option<&Medium<'_>>, line: bool) {
        if let Some(clock) = &mut self.buffered {
            let ticks = clock.close(line);
            if !self.transmitting() {
                self.read_batch(disk, ticks);
            }
        }
    }

    fn read_batch(&mut self, disk: Option<&Medium<'_>>, ticks: u16) {
        if self.drive.running()
            && let Some(medium) = disk
        {
            for _ in 0..self.drive.read_windows(ticks) {
                let pulse = self.drive.buffered_read(medium, self.paula.fast());
                if pulse.index {
                    self.index();
                }
                if pulse.bit.is_some() {
                    self.serial(pulse.bit, self.channel());
                }
                if self.transmitting() {
                    break;
                }
            }
            if self.drive.selected() {
                return;
            }
        }
        // A deselected spindle retains fractional cell time, but the
        // undriven receiver counts only complete periods in this interval.
        // A selected stopped drive without DMA supplies no serial clock.
        if self.select_driven()
            && (!self.drive.selected() || self.drive.running() || self.dma.direction().is_some())
        {
            for _ in 0..ticks / u16::from(DD_CELL) {
                self.serial(None, self.channel());
            }
        }
    }
}
