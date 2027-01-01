//! `JOYxDAT` phase counters. See `WinUAE` 877cde8b inputdevice.cpp
//! `joymousecounter` and `JOYTEST`. Each axis wraps independently.
use super::Denise;

#[derive(Clone, Copy, Default)]
pub struct Counters([u8; 2]);

impl Counters {
    pub(super) const fn preset(&mut self, value: u16) {
        self.0 = (value & 0xfcfc | self.value() & 0x0303).to_le_bytes();
    }

    const fn value(self) -> u16 {
        u16::from_le_bytes(self.0)
    }
}

impl Denise {
    #[must_use]
    pub const fn joydat(&self, second: bool) -> u16 {
        self.joy[second as usize].value()
    }

    /// Signed numbers of completed quadrature transitions.
    pub const fn motion(&mut self, second: bool, dx: i16, dy: i16) {
        let [x, y] = &mut self.joy[second as usize].0;
        *x = x.wrapping_add(dx.to_le_bytes()[0]);
        *y = y.wrapping_add(dy.to_le_bytes()[0]);
    }

    /// Sample the two controller line pairs in connector pin order.
    pub fn directions(&mut self, second: bool, lines: [bool; 4]) {
        let [up, down, left, right] = lines;
        for (counter, (a, b)) in self.joy[usize::from(second)]
            .0
            .iter_mut()
            .zip([(right, down), (left, up)])
        {
            let phase = (u8::from(a) << 1) | u8::from(a ^ b);
            let base = match (*counter & 3, phase) {
                (0, 3) => counter.wrapping_sub(4),
                (3, 0) => counter.wrapping_add(4),
                _ => *counter,
            };
            *counter = (base & 0xfc) | phase;
        }
    }
}
