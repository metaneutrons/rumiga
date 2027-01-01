//! PAL 8520 transfer hypothesis from the vAmigaTS todtim observations.
//! A pulse is the positive edge of a sync wire before its pin delay.
use rumiga_signals::{CCK, E_PERIOD, Tick};

const GROUP: u64 = 4 * E_PERIOD;
const SAMPLE_PHASE: u64 = 3 * CCK;
const ALARM_DELAY: u64 = GROUP + E_PERIOD + SAMPLE_PHASE;
#[derive(Clone, Copy, Default)]
pub struct Tod {
    count: u32,
    alarm: u32,
    running: bool,
    held: Option<u32>,
    count_in: u16,
    alarm_in: u64,
}
impl Tod {
    pub fn pulse(&mut self, at: Tick) -> bool {
        if self.count_in != 0 {
            return false;
        }
        // Sample strictly after the delayed pin. A500 phase trim is two CCK.
        let phase = (at.0 % GROUP + CCK + SAMPLE_PHASE) % GROUP;
        let wait = CCK + (GROUP - phase) + 2 * GROUP - 2 * CCK;
        self.count_in = u16::try_from(wait).expect("three groups fit");
        true
    }

    pub const fn tick(&mut self, enabled: bool) -> bool {
        let mut flag = self.alarm_in == 1;
        self.alarm_in = self.alarm_in.saturating_sub(1);
        if self.count_in == 1 && self.running {
            let ripple = self.count & 0xfff == 0xfff && self.alarm == self.count & !0xfff;
            self.count = (self.count + 1) & 0xff_ffff;
            if ripple || self.count == self.alarm {
                if enabled {
                    // One further group, then the input synchronizer.
                    self.alarm_in = ALARM_DELAY;
                } else {
                    flag = true;
                }
            }
        }
        self.count_in = self.count_in.saturating_sub(1);
        flag
    }
    pub fn peek(&self, index: usize) -> u8 {
        self.held.unwrap_or(self.count).to_le_bytes()[index]
    }
    pub const fn read(&mut self, index: usize, alarm: bool) {
        if index == 2 && !alarm && self.held.is_none() {
            self.held = Some(self.count);
        }
        if index == 0 {
            self.held = None;
        }
    }
    /// Only a counter low-byte write restarts TOD and compares the live
    /// value. See `WinUAE` 98487502, `cia.cpp`, `WriteCIAReg` cases 8–10.
    pub const fn write(&mut self, index: usize, value: u8, alarm: bool) -> bool {
        let dst = if alarm {
            &mut self.alarm
        } else {
            if index != 1 {
                self.running = index == 0;
            }
            &mut self.count
        };
        let mut bytes = dst.to_le_bytes();
        bytes[index] = value;
        *dst = u32::from_le_bytes(bytes);
        !alarm && index == 0 && self.count == self.alarm
    }
}
