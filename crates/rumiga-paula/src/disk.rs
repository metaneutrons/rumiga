//! Serial disk shifter and readback. DKRD pulses and sample windows are independent.
//! `WinUAE` 877cde8b disk.cpp `wordsync_detected`, DSKBYTR and doreaddma.
use super::{Paula, set_clear};
use rumiga_signals::{DiskDirection, TICKS_PER_CCK};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WritePulse {
    Gap,
    Data(bool),
}

// Equality at reset has not yet been sampled. A disconnected input
// can qualify a match before the board services the idle comparator.
#[derive(Clone, Copy, Default)]
enum Comparison {
    #[default]
    Armed,
    IdleMatch,
    Reported,
}

#[derive(Clone, Copy, Default)]
pub struct Serial {
    phase: u8,
    transition: bool,
    shift: u16,
    bits: u8,
    byte: u16,
    sync: u16,
    comparison: Comparison,
    adkcon: u16,
    waiting: bool,
    transmit: Option<u16>,
    output: u8,
    block: u8,
}

impl Paula {
    pub const fn adkcon(&mut self, v: u16) {
        self.serial.adkcon = set_clear(self.serial.adkcon, v);
        if self.serial.adkcon & 0x400 == 0 {
            self.serial.waiting = false;
        }
    }
    #[must_use]
    pub const fn adkconr(&self) -> u16 {
        self.serial.adkcon
    }
    pub const fn dsksync(&mut self, v: u16) {
        self.serial.sync = v;
        // A register strobe can create an edge without shifting a cell.
        // It never releases WORDSYNC or consumes a DMA word.
        self.compare_sync();
    }

    /// Sample an undriven read line at a disk service edge.
    pub const fn idle_sync(&mut self) {
        if matches!(self.serial.comparison, Comparison::IdleMatch)
            && self.serial.adkcon & 0x200 == 0
        {
            self.compare_sync();
        }
    }

    const fn compare_sync(&mut self) {
        if self.serial.shift != self.serial.sync {
            self.serial.comparison = Comparison::Armed;
        } else if !matches!(self.serial.comparison, Comparison::Reported) {
            self.changes[self.slot].external |= 0x1000;
            self.serial.comparison = Comparison::Reported;
        }
    }
    #[must_use]
    pub const fn waiting(&self) -> bool {
        self.serial.waiting
    }
    pub const fn byter(&mut self, active: bool, writing: bool) -> u16 {
        let v = self.serial.byte
            | ((active as u16) << 14)
            | ((writing as u16) << 13)
            | (((self.serial.shift == self.serial.sync) as u16) << 12);
        self.serial.byte &= 0xff;
        v
    }
    pub const fn clear_disk(&mut self) {
        self.used = 0;
        self.serial.output = 0;
        self.serial.transmit = None;
        self.serial.waiting = false;
    }
    /// Shift without sampling the comparator, also used for motor transients.
    pub const fn shift_bit(&mut self, high: bool) {
        self.serial.shift = (self.serial.shift << 1) | high as u16;
        self.serial.bits = (self.serial.bits + 1) & 15;
    }

    #[must_use]
    pub const fn fast(&self) -> bool {
        self.serial.adkcon & 0x100 != 0
    }

    pub const fn start_disk(&mut self) {
        self.clear_disk();
        // DISK_start in both pinned references clears fractional time.
        // Neither the word divider nor the rotating surface restarts.
        self.serial.phase = 0;
        self.serial.transition = false;
        self.serial.waiting = self.serial.adkcon & 0x400 != 0;
    }
    #[must_use]
    pub const fn block_pending(&self) -> bool {
        self.serial.block != 0
    }
    pub const fn block_done(&mut self) {
        self.clear_disk();
        self.serial.block = 2 * TICKS_PER_CCK;
    }
    pub(crate) const fn disk_tick(&mut self) {
        if self.serial.block != 0 {
            self.serial.block -= 1;
            if self.serial.block == 0 {
                self.request |= 2;
                self.pin_request |= 2;
            }
        }
    }
    #[must_use]
    pub const fn occupied(&self) -> u8 {
        self.used
    }
    #[must_use]
    pub fn output(&self) -> Option<bool> {
        if self.serial.waiting {
            return None;
        }
        let value = self.serial.transmit.or_else(|| self.front())?;
        Some(value & (0x8000 >> self.serial.output) != 0)
    }

    /// DKWD uses the board oscillator even with no selected disk. In slow
    /// mode each data bit is preceded by one raw cell without a transition.
    #[must_use]
    pub fn write_pulse(&self, at: rumiga_signals::Tick) -> Option<WritePulse> {
        let period = u64::from(rumiga_signals::DD_CELL);
        if !at.0.is_multiple_of(period) {
            return None;
        }
        let bit = self.output()?;
        Some(
            if self.adkconr() & 0x100 == 0 && !at.0.is_multiple_of(period * 2) {
                WritePulse::Gap
            } else {
                WritePulse::Data(bit)
            },
        )
    }

    /// Integrate DKRD pulses over a full sample window. The divider runs
    /// through idle periods. FAST taps both halves of the slow period.
    /// HRM 3rd ed., chapter 8, ADKCON bit 8.
    pub const fn sample(&mut self, transition: bool) -> Option<bool> {
        let s = &mut self.serial;
        s.transition |= transition;
        s.phase += 1;
        if s.phase == 2 * rumiga_signals::DD_CELL {
            s.phase = 0;
        } else if s.phase != rumiga_signals::DD_CELL || s.adkcon & 0x100 == 0 {
            return None;
        }
        let bit = s.transition;
        s.transition = false;
        Some(bit)
    }

    /// Returns a completed serial word. None on DKRD clocks the divider
    /// without presenting a live bit to the comparator.
    pub fn cell(&mut self, bit: Option<bool>, dma: Option<DiskDirection>) -> Option<u16> {
        if dma == Some(DiskDirection::Write) && !self.waiting() {
            self.serial.byte = 0;
            // Once the first bit leaves the shift register, the FIFO
            // position is available to the next DMAL sample.
            if self.serial.transmit.is_none() {
                self.serial.transmit = self.take_word();
            }
            self.serial.transmit?;
            self.serial.output += 1;
            if self.serial.output == 16 {
                self.serial.output = 0;
                return self.serial.transmit.take();
            }
            return None;
        }
        let matched = self.serial.shift == self.serial.sync;
        self.shift_bit(bit.unwrap_or(false));
        let s = &mut self.serial;
        if s.bits.is_multiple_of(8) {
            s.byte = 0x8000 | (s.shift & 255);
        }
        let word =
            (s.bits == 0 && !s.waiting && dma == Some(DiskDirection::Read)).then_some(s.shift);
        if s.shift != s.sync {
            s.comparison = Comparison::Armed;
        } else if bit.is_none() {
            if matches!(s.comparison, Comparison::Armed) {
                s.comparison = Comparison::IdleMatch;
            }
        } else if s.adkcon & 0x200 == 0 {
            if s.adkcon & 0x400 != 0 {
                s.bits = 0;
                s.waiting = false;
            }
            if !matched && dma != Some(DiskDirection::Write) {
                self.compare_sync();
            }
        }
        word
    }
}
