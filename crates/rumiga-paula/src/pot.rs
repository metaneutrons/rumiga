//! Digital POT lines, PAL. Model the discrete charge steps of `WinUAE`
//! 877cde8b inputdevice.cpp `cap_check`, `POTGO` and `POTGOR`.
use super::Paula;

#[derive(Clone, Copy, Default)]
enum Mode {
    #[default]
    Idle,
    Discharge,
    Count,
}

#[derive(Clone, Copy, Default)]
struct Line {
    level: u16,
    count: u8,
    mode: Mode,
}

#[derive(Clone, Copy, Default)]
pub struct Pots {
    lines: [Line; 4],
    control: u16,
}

impl Paula {
    pub fn potgo(&mut self, value: u16) {
        self.pots.control = value;
        if value & 1 != 0 {
            for line in &mut self.pots.lines {
                line.count = 0;
                line.mode = Mode::Discharge;
            }
        }
    }

    #[must_use]
    pub const fn potdat(&self, second: bool) -> u16 {
        let start = 2 * (second as usize);
        u16::from_le_bytes([
            self.pots.lines[start].count,
            self.pots.lines[start + 1].count,
        ])
    }

    /// An observation never charges a capacitor.
    #[must_use]
    pub fn potgor(&self) -> u16 {
        self.pots
            .lines
            .iter()
            .enumerate()
            .fold(0, |bits, (i, line)| {
                bits | (u16::from(line.level > 100) << (8 + 2 * i))
            })
    }

    /// P5 and P9 of each socket, low pair first. Only the line clock
    /// advances the measurement. Reads can also sample the digital pins.
    pub fn pot_sample(&mut self, ground: u8, pullup: u8, hsync: bool) {
        for (i, pin) in self.pots.lines.iter_mut().enumerate() {
            let drive = (self.pots.control >> (8 + 2 * i)) & 3;
            let pressed = ground & (1 << i) != 0;
            let biased = pullup & (1 << i) != 0;
            if drive & 2 != 0 {
                if drive & 1 != 0 {
                    pin.mode = Mode::Idle;
                }
                if pressed && hsync {
                    pin.count = pin.count.wrapping_add(1);
                }
            } else if hsync {
                match pin.mode {
                    Mode::Discharge => {
                        pin.count = pin.count.saturating_add(1);
                        if pin.count >= 8 {
                            pin.count = 0;
                            pin.mode = Mode::Count;
                        }
                    }
                    Mode::Count => {
                        pin.count = pin.count.wrapping_add(1);
                    }
                    Mode::Idle => {}
                }
            }
            if drive & 2 == 0
                && matches!(pin.mode, Mode::Count)
                && !pressed
                && biased
                && pin.level >= 10
            {
                pin.mode = Mode::Idle;
            }
            if drive & 2 == 0 && matches!(pin.mode, Mode::Discharge) && !hsync {
                continue;
            }
            if pressed || drive == 2 || (drive & 2 == 0 && matches!(pin.mode, Mode::Discharge)) {
                pin.level = pin.level.saturating_sub(160);
            } else if drive == 3 {
                pin.level = (pin.level + 160).min(511);
            } else if biased {
                pin.level = (pin.level + 1).min(511);
            }
        }
    }
}
