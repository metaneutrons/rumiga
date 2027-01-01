//! MOS 8520 subset. The board supplies E transitions and the TOD input.
#![no_std]
#![forbid(unsafe_code)]
mod serial;
mod timer;
mod tod;

use rumiga_signals::{EPhase, Tick};
use serial::Serial;
pub use serial::SerialPins;
use timer::Timer;
use tod::Tod;

#[derive(Default, Clone, Copy)]
pub struct Cia {
    port: u8,
    direction: u8,
    prb: u8,
    ddrb: u8,
    grounded: u8,
    serial: Serial,
    awaiting_sync: bool,
    synced: bool,
    irq: bool,
    timers: [Timer; 2],
    tod: Tod,
    pending: u8,
    icr: u8,
    mask: u8,
}
impl Cia {
    /// Port A with undriven inputs pulled high on the bare bench.
    #[must_use]
    pub const fn port_a(&self) -> u8 {
        (self.port | !self.direction) & !self.grounded
    }
    pub const fn input_a(&mut self, lines: u8) {
        self.grounded = !lines;
    }
    #[must_use]
    pub const fn port_b(&self) -> u8 {
        self.prb | !self.ddrb
    }
    #[must_use]
    pub const fn serial_output(&self) -> bool {
        self.timers[0].control & 0x40 != 0
    }

    #[must_use]
    pub const fn serial_pins(&self) -> SerialPins {
        self.serial.pins()
    }

    /// The host contribution to KDAT, independent of the keyboard driver.
    #[must_use]
    pub const fn drives_sp_low(&self) -> bool {
        !self.serial.drive.sp
    }

    /// Apply both external levels before this tick's E phase.
    pub const fn serial_input(&mut self, pins: SerialPins) {
        let before = self.serial.pins();
        self.serial.input = pins;
        if before.cnt || !self.serial.pins().cnt || self.serial_output() {
            return;
        }
        let [a, b] = &mut self.timers;
        let ta = a.cnt_rise(false);
        let tb = b.cnt_rise(b.cascade());
        self.terminal_events(ta, tb);
        if self.serial.sample() {
            self.serial_event();
        }
    }

    /// UAE poll control injects a completed SDR byte without CNT pulses.
    pub const fn receive_serial_byte(&mut self, data: u8) {
        self.serial.complete(data);
        self.serial_event();
    }

    // WinUAE 877cde8b cia.cpp CIA_sync_interrupt. Masked events set
    // the cause immediately. Enabled events cross the E synchronizer.
    const fn serial_event(&mut self) {
        if self.mask & 8 == 0 {
            self.icr |= 8;
        } else {
            self.awaiting_sync = true;
        }
    }

    const fn terminal_events(&mut self, ta: bool, tb: bool) {
        self.pending |= ta as u8 | ((tb as u8) << 1);
        if ta {
            self.timers[1].feed(self.serial.pins().cnt);
            if self.timers[0].control & 0x68 == 0x40 {
                let low = !self.serial.pins().cnt;
                if self.serial.transmit() {
                    self.serial_event();
                }
                let b = &mut self.timers[1];
                if low && self.serial.pins().cnt && b.cnt_rise(b.cascade()) {
                    self.pending |= 2;
                }
            }
        }
    }

    pub const fn flag(&mut self) {
        self.icr |= 16;
        self.resolve();
    }
    #[must_use]
    pub const fn irq(&self) -> bool {
        self.irq
    }
    #[must_use]
    pub const fn icr(&self) -> u8 {
        self.icr | ((self.irq as u8) << 7)
    }
    #[must_use]
    pub const fn sdr(&self) -> u8 {
        self.serial.sdr
    }
    #[must_use]
    pub const fn terminal(&self) -> u8 {
        self.pending & 3
    }
    const fn resolve(&mut self) {
        if self.icr & self.mask != 0 {
            self.irq = true;
        }
    }
    /// Clock the timing pipelines by one board tick. E gates both timers.
    pub const fn tick(&mut self, phase: EPhase) {
        match phase {
            EPhase::Sync => {
                self.synced = self.awaiting_sync;
                self.awaiting_sync = false;
            }
            EPhase::Data => {
                self.icr |= self.pending;
                self.pending = 0;
                if self.synced {
                    self.pending |= 8;
                    self.synced = false;
                }
                let [a, b] = &mut self.timers;
                let ta = a.clock(false);
                let tb = b.clock(b.cascade());
                self.terminal_events(ta, tb);
            }
            EPhase::Between => {}
        }
        if self.tod.tick(self.mask & 4 != 0) {
            self.icr |= 4;
        }
        self.resolve();
    }

    /// Reject a second pulse before the previous transfer has completed.
    pub fn tod_pulse(&mut self, at: Tick) -> bool {
        self.tod.pulse(at)
    }
    const fn alarm(&self) -> bool {
        self.timers[1].control & 0x80 != 0
    }

    /// Side-effect-free register view. Missing devices return no value.
    #[must_use]
    pub fn peek(&self, reg: u8) -> Option<u8> {
        let r = usize::from(reg);
        Some(match r {
            0 => self.port_a(),
            1 => self.port_b(),
            2 => self.direction,
            3 => self.ddrb,
            4..=7 => self.timers[(r - 4) / 2].count.to_le_bytes()[r % 2],
            8..=10 => self.tod.peek(r - 8),
            12 => self.sdr(),
            13 => self.icr(),
            14 | 15 => self.timers[r - 14].control,
            _ => return None,
        })
    }

    pub fn read(&mut self, reg: u8) -> Option<u8> {
        let value = self.peek(reg)?;
        match reg {
            8..=10 => self.tod.read(usize::from(reg - 8), self.alarm()),
            13 => {
                self.icr = 0;
                self.irq = false;
            }
            _ => {}
        }
        Some(value)
    }

    pub fn write(&mut self, reg: u8, value: u8) -> bool {
        let r = usize::from(reg);
        match r {
            0 => self.port = value,
            1 => self.prb = value,
            2 => self.direction = value,
            3 => self.ddrb = value,
            4..=7 => self.timers[(r - 4) / 2].write_byte(r % 2 == 1, value),
            8..=10 => self.tod.write(r - 8, value, self.alarm()),
            12 => self.serial.write(value, self.serial_output()),
            13 => {
                if value & 0x80 == 0 {
                    self.mask &= !value;
                } else {
                    self.mask |= value & 0x1f;
                }
                self.resolve();
            }
            14 => {
                if (value & 0x40 != 0) != self.serial_output() {
                    self.serial.direction(value & 0x40 != 0);
                }
                self.timers[0].configure(value & 0x7f);
            }
            15 => self.timers[1].configure(value),
            _ => return false,
        }
        true
    }
}
