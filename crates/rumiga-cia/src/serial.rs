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
    received: Option<u8>,
}

impl Serial {
    pub const fn direction(&mut self, output: bool) {
        self.bits = 0;
        self.shift = 0;
        self.queued = false;
        // vAmigaTS ser6, A500 ECS photograph. Turning the port around after
        // the eighth clock keeps the old SDR. Its interrupt still arrives.
        self.received = None;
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

    const fn complete(&mut self, data: u8) {
        self.received = Some(data);
        self.bits = 0;
    }

    pub const fn load(&mut self, data: u8) {
        self.sdr = data;
        self.bits = 0;
    }

    /// Transfer a received byte together with its interrupt cause.
    pub const fn deliver(&mut self) {
        if let Some(data) = self.received.take() {
            self.sdr = data;
        }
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
