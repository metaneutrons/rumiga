//! Optional timing of a buffered DD image. `WinUAE` 877cde8b disk.cpp
//! `DISK_update`, `DISK_update_predict`, `drive_motor` and `rand_shifter`.
//! Only the DKRD source differs. No second FIFO, DMA or interrupt path.
use crate::{Medium, io::Io};
use rumiga_agnus::PAL_LINE_TICKS;
use rumiga_signals::{DD_CELL, TICKS_PER_CCK};

#[derive(Clone, Copy)]
pub struct Clock {
    elapsed: u16,
    split_line: bool,
    until_sample: u8,
    random: u32,
}

impl Clock {
    pub(crate) const fn new(seed: u32) -> Self {
        Self {
            elapsed: 0,
            split_line: false,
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

    // WinUAE cfgfile.cpp defaults and disk.cpp update_jitter.
    // Sub-line samples use the draw of the service that will close
    // this interval. Preview on a copy so only close() consumes it.
    const fn next_jitter(mut self) -> u8 {
        1 + ((self.draw() >> 4) % 3) as u8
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
            let jitter = clock.next_jitter();
            if !self.transmitting() {
                self.read_batch(old, ticks, jitter);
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

    pub(crate) fn buffered_tick(
        &mut self,
        disk: Option<&Medium<'_>>,
        phase: crate::Tick,
        service: bool,
        drive_write: bool,
    ) {
        let Some(clock) = &mut self.buffered else {
            return;
        };
        if self.raster.held() {
            if service {
                clock.elapsed = PAL_LINE_TICKS + u16::from(TICKS_PER_CCK);
                self.close_read(disk, true);
            }
            return;
        }
        // The raster origin becomes zero on release. DISK_update
        // closes a full line at the first resumed strobe.
        if phase.0 == 0 {
            clock.elapsed = PAL_LINE_TICKS;
        } else {
            clock.elapsed += 1;
        }
        if service {
            // At hpos 1 a register can precede DISK_hsync. If an earlier
            // strobe already advanced disk_hpos to >= 1, DISK_update(1)
            // does nothing. Finish the idle tail after the bus strobe so
            // a new transfer resets its fractional window first.
            // WinUAE 98487502 samples CIA-B drive lines after a coincident
            // port write. Only the idle batch waits for the strobe.
            let tail = clock.elapsed <= PAL_LINE_TICKS
                && self.drive.running()
                && self.drive.selected()
                && disk.is_some();
            if self.dma.direction().is_none() && (drive_write || tail) {
                clock.split_line = true;
                return;
            }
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
            let jitter = clock.next_jitter();
            // WinUAE 877cde8b DISK_update_predict schedules a disk
            // service for the last serial word, before the FIFO drains.
            // A line service already closes its own interval above.
            let last =
                self.dma.remaining() == 1 && self.channel() == Some(crate::DiskDirection::Read);
            self.read_batch(disk, u16::from(DD_CELL), jitter);
            if last && self.dma.remaining() == 0 {
                self.close_read(disk, false);
            }
        }
    }

    pub(crate) fn close_read(&mut self, disk: Option<&Medium<'_>>, line: bool) {
        if let Some(clock) = &mut self.buffered {
            if clock.split_line && !line {
                return;
            }
            clock.split_line = false;
            let jitter = clock.next_jitter();
            let ticks = clock.close(line);
            if !self.transmitting() {
                self.read_batch(disk, ticks, jitter);
            }
        }
    }

    fn read_batch(&mut self, disk: Option<&Medium<'_>>, ticks: u16, jitter: u8) {
        if self.drive.running()
            && let Some(medium) = disk
        {
            for _ in 0..self.drive.read_windows(ticks) {
                let pulse = self.drive.buffered_read(medium, self.paula.fast(), jitter);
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

    pub(crate) fn line_pending(&self) -> bool {
        self.buffered.is_some_and(|clock| clock.split_line)
    }
}

impl crate::MachineState<'_> {
    pub(crate) fn settle_disk_line(&mut self) {
        if self.fabric.io.line_pending() {
            let disk = if self.fabric.removed {
                None
            } else {
                self.disk.as_ref()
            };
            self.fabric.io.close_read(disk, true);
            self.fabric.io.idle_sync(disk.is_some());
        }
    }
}
