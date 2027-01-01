//! HRM Appendix F, serial port. A released line reads high.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SerialPins {
    pub sp: bool,
    pub cnt: bool,
}
impl Default for SerialPins {
    fn default() -> Self {
        Self {
            sp: true,
            cnt: true,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub struct Serial {
    pub input: SerialPins,
    pub drive: SerialPins,
    pub sdr: u8,
    shift: u8,
    bits: u8,
    queued: bool,
}

impl Serial {
    pub const fn direction(&mut self, output: bool) {
        self.bits = 0;
        self.shift = 0;
        self.queued = false;
        self.drive = SerialPins {
            sp: !output,
            cnt: true,
        };
    }

    pub const fn pins(self) -> SerialPins {
        SerialPins {
            sp: self.input.sp && self.drive.sp,
            cnt: self.input.cnt && self.drive.cnt,
        }
    }

    pub const fn sample(&mut self) -> bool {
        self.shift = (self.shift << 1) | self.pins().sp as u8;
        self.bits += 1;
        if self.bits < 8 {
            return false;
        }
        self.complete(self.shift);
        true
    }

    pub const fn complete(&mut self, data: u8) {
        self.sdr = data;
        self.bits = 0;
    }

    pub const fn write(&mut self, data: u8, output: bool) {
        self.sdr = data;
        self.queued = output;
    }

    // One half clock per continuous Timer A underflow. The SDR can
    // hold the next byte while the current byte is on the wire.
    pub const fn transmit(&mut self) -> bool {
        if self.bits == 0 {
            if !self.queued {
                return false;
            }
            self.shift = self.sdr;
            self.queued = false;
            self.bits = 8;
        }
        self.drive.cnt = !self.drive.cnt;
        if self.drive.cnt {
            self.bits -= 1;
            return self.bits == 0;
        }
        self.drive.sp = self.shift & 0x80 != 0;
        self.shift <<= 1;
        false
    }
}
