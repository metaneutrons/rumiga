//! Serial disk shifter and readback. The drive supplies cell edges.
//! `WinUAE` 877cde8b disk.cpp `wordsync_detected`, DSKBYTR and doreaddma.
use super::{Paula, set_clear};
use rumiga_signals::{DiskDirection, TICKS_PER_CCK};

#[derive(Clone, Copy, Default)]
pub struct Serial {
    shift: u16,
    bits: u8,
    byte: u16,
    sync: u16,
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
    pub const fn start_disk(&mut self) {
        self.clear_disk();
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

    /// Returns a completed serial word. Sync realigns the following word.
    pub fn cell(&mut self, bit: bool, dma: Option<DiskDirection>) -> Option<u16> {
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
        let s = &mut self.serial;
        let matched = s.shift == s.sync;
        s.shift = (s.shift << 1) | u16::from(bit);
        s.bits = (s.bits + 1) & 15;
        if s.bits.is_multiple_of(8) {
            s.byte = 0x8000 | (s.shift & 255);
        }
        let word =
            (s.bits == 0 && !s.waiting && dma == Some(DiskDirection::Read)).then_some(s.shift);
        if s.shift == s.sync {
            if !matched && dma != Some(DiskDirection::Write) {
                self.changes[self.slot].external |= 0x1000;
            }
            if s.adkcon & 0x400 != 0 {
                s.bits = 0;
                s.waiting = false;
            }
        }
        word
    }
}
