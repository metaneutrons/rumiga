//! E-clock input and load pipelines. Control writes never advance the clock.
const START: u8 = 1;
const ONESHOT: u8 = 8;
const LOAD: u8 = 16;

#[derive(Clone, Copy)]
pub struct Timer {
    pub count: u16,
    latch: u16,
    pub control: u8,
    pulses: u8,
    loads: u8,
}
impl Default for Timer {
    fn default() -> Self {
        Self {
            count: u16::MAX,
            latch: u16::MAX,
            control: 0,
            pulses: 0,
            loads: 0,
        }
    }
}
impl Timer {
    pub fn write_byte(&mut self, high: bool, value: u8) {
        let mut bytes = self.latch.to_le_bytes();
        bytes[usize::from(high)] = value;
        self.latch = u16::from_le_bytes(bytes);
        if high {
            if self.control & START == 0 {
                self.loads |= 0b110;
            }
            if self.control & ONESHOT != 0 {
                self.control |= START;
                self.loads |= 0b100;
            }
        }
    }

    pub const fn configure(&mut self, value: u8) {
        if value & LOAD != 0 {
            self.loads |= if self.control & START == 0 {
                0b110
            } else {
                0b100
            };
        }
        if value & START == 0 {
            self.pulses &= !1;
        }
        self.control = value & !LOAD;
    }

    // HRM Appendix F, input modes. Bit 6 selects serial direction on
    // A, but selects the cascade source on B.
    pub const fn cnt_rise(&mut self, cascade: bool) -> bool {
        if cascade || self.control & 0x21 != 0x21 {
            return false;
        }
        self.external()
    }

    pub const fn cascade(self) -> bool {
        self.control & 0x41 == 0x41
    }

    // See WinUAE 877cde8b process_pipe and CIA_update_check. Timer B
    // receives A's terminal pulse after both input stages have shifted.
    pub const fn clock(&mut self, cascade: bool) -> bool {
        if self.loads & 1 != 0 {
            self.count = self.latch;
            self.pulses &= !1;
        }
        self.loads >>= 1;
        let output = self.pulses & 1 != 0;
        self.pulses >>= 1;
        if self.control & 0x21 == START && !cascade {
            self.pulses |= 2;
        }
        let zero = self.count == 0 && self.latch == 0 && self.pulses & 1 != 0;
        if !zero {
            if !output {
                return false;
            }
            if cascade {
                return self.external();
            }
            self.count = self.count.wrapping_sub(1);
            if self.count != 0 {
                return false;
            }
        }
        self.underflow()
    }

    const fn external(&mut self) -> bool {
        if self.count == 0 {
            self.underflow()
        } else {
            self.count -= 1;
            false
        }
    }

    const fn underflow(&mut self) -> bool {
        self.count = self.latch;
        if self.control & ONESHOT != 0 {
            self.control &= !START;
            self.pulses = 0;
        } else {
            self.pulses &= !1;
        }
        true
    }
    pub const fn feed(&mut self, cnt: bool) {
        if self.cascade() && (self.control & 0x20 == 0 || cnt) {
            self.pulses |= 2;
        }
    }
}
