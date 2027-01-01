//! MOS 8520 subset. The board supplies E transitions and the TOD input.
#![no_std]
#![forbid(unsafe_code)]
mod timer;
mod tod;

use rumiga_signals::Tick;
use timer::Timer;
use tod::Tod;

#[derive(Default, Clone, Copy)]
pub struct Cia {
    port: u8,
    direction: u8,
    prb: u8,
    ddrb: u8,
    grounded: u8,
    sdr: u8,
    received: u8,
    bits: u8,
    serial_irq: u8,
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

    /// The rising CNT edge clocks SP into the input shift register.
    /// SDR stays readable while the next byte is assembled.
    pub const fn cnt_rise(&mut self, high: bool) {
        if self.serial_output() {
            return;
        }
        self.received = (self.received << 1) | high as u8;
        self.bits += 1;
        if self.bits == 8 {
            self.receive_serial_byte(self.received, false);
        }
    }

    /// Complete a serial transfer. A byte supplied after the current E
    /// sync but before its data edge must skip that edge. See `WinUAE`
    /// 877cde8b cia.cpp `CIA_sync_interrupt` and `get_cia_sync_cycles`.
    pub const fn receive_serial_byte(&mut self, data: u8, skip_edge: bool) {
        self.sdr = data;
        self.bits = 0;
        if self.mask & 8 == 0 {
            self.icr |= 8;
        } else {
            self.serial_irq = 2 + skip_edge as u8;
        }
    }

    pub const fn flag(&mut self) {
        self.icr |= 16;
        self.resolve();
    }
    #[must_use]
    pub const fn irq(&self) -> bool {
        self.icr & 0x80 != 0
    }
    #[must_use]
    pub const fn terminal(&self) -> u8 {
        self.pending
    }
    const fn resolve(&mut self) {
        if self.icr & self.mask != 0 {
            self.icr |= 0x80;
        }
    }
    /// Clock the timing pipelines by one board tick. E gates both timers.
    pub const fn tick(&mut self, e: bool) {
        if e {
            if self.serial_irq != 0 {
                self.serial_irq -= 1;
                if self.serial_irq == 0 {
                    self.icr |= 8;
                }
            }
            self.icr |= self.pending;
            let [a, b] = &mut self.timers;
            let cascade = b.cascade();
            let ta = a.clock(false);
            let tb = b.clock(cascade);
            if ta && cascade {
                b.feed();
            }
            self.pending = ta as u8 | ((tb as u8) << 1);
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
            12 => self.sdr,
            13 => self.icr,
            14 | 15 => self.timers[r - 14].control,
            _ => return None,
        })
    }

    pub fn read(&mut self, reg: u8) -> Option<u8> {
        let value = self.peek(reg)?;
        match reg {
            8..=10 => self.tod.read(usize::from(reg - 8), self.alarm()),
            13 => self.icr = 0,
            _ => {}
        }
        Some(value)
    }

    /// Serial output mode drives the keyboard handshake. Timer-driven
    /// transmit is outside this input implementation.
    pub fn write(&mut self, reg: u8, value: u8) -> bool {
        let r = usize::from(reg);
        match r {
            0 => self.port = value,
            1 => self.prb = value,
            2 => self.direction = value,
            3 => self.ddrb = value,
            4..=7 => self.timers[(r - 4) / 2].write_byte(r % 2 == 1, value),
            8..=10 => self.tod.write(r - 8, value, self.alarm()),
            12 => self.sdr = value,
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
                    self.bits = 0;
                    self.received = 0;
                }
                self.timers[0].configure(value & 0x7f);
            }
            15 => self.timers[1].configure(value),
            _ => return false,
        }
        true
    }
}
