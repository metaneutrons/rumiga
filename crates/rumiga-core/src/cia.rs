// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! CIA 8520 emulation.
//!
//! The Amiga contains two CIA 8520 chips providing timers, I/O ports,
//! a time-of-day counter, and serial shift registers.

use crate::{custom, digest::StateDigest};

/// 68000 clocks per CIA E-clock.
pub(crate) const E_CLOCK: u8 = 10;
/// Native CPU ticks per E-clock on the stock A1200.
pub(crate) const E_CLOCK_020: u8 = 2 * E_CLOCK;
// FS-UAE 3.2.35 src/cia.cpp RethinkICRA/B and src/custom.cpp
// INT_PROCESSING_DELAY. INTREQ changes before the CPU sees IPL.
pub(crate) const PAULA_DELAY: u8 = 6;
const PAULA_TICKS: u8 = 2 * PAULA_DELAY;
const IRQ_DELAY: u8 = 2 * (E_CLOCK + 5) + PAULA_TICKS;

/// Register index: Peripheral Data Register A.
const REG_PRA: u8 = 0x0;
/// Register index: Peripheral Data Register B.
const REG_PRB: u8 = 0x1;
/// Register index: Data Direction Register A.
const REG_DDRA: u8 = 0x2;
/// Register index: Data Direction Register B.
const REG_DDRB: u8 = 0x3;
/// Register index: Timer A low byte.
const REG_TALO: u8 = 0x4;
/// Register index: Timer A high byte.
const REG_TAHI: u8 = 0x5;
/// Register index: Timer B low byte.
const REG_TBLO: u8 = 0x6;
/// Register index: Timer B high byte.
const REG_TBHI: u8 = 0x7;
/// Register index: TOD low byte.
const REG_TOD_LO: u8 = 0x8;
/// Register index: TOD mid byte.
const REG_TOD_MID: u8 = 0x9;
/// Register index: TOD high byte.
const REG_TOD_HI: u8 = 0xA;
/// Register index: Serial Data Register.
const REG_SDR: u8 = 0xC;
/// Register index: Interrupt Control Register.
const REG_ICR: u8 = 0xD;
/// Register index: Control Register A.
const REG_CRA: u8 = 0xE;
/// Register index: Control Register B.
const REG_CRB: u8 = 0xF;

/// CRA/CRB bit: timer start.
const CR_START: u8 = 1 << 0;
/// CRA/CRB bit: one-shot mode.
const CR_ONESHOT: u8 = 1 << 3;
/// CRA/CRB bit: force load.
const CR_LOAD: u8 = 1 << 4;

/// ICR bit: Timer A underflow.
const ICR_TA: u8 = 1 << 0;
/// ICR bit: Timer B underflow.
const ICR_TB: u8 = 1 << 1;
/// ICR bit: time-of-day alarm.
const ICR_ALARM: u8 = 1 << 2;
/// ICR bit: set/clear control.
const ICR_SET: u8 = 1 << 7;

/// Observable timer-control statistics for boot and scheduler evidence.
#[derive(Clone, Copy, Debug, Default)]
pub struct CiaTimerStats {
    /// Number of control writes that transitioned the timer from stopped to running.
    pub start_writes: u64,
    /// Number of control writes that transitioned the timer from running to stopped.
    pub stop_writes: u64,
    /// Number of control writes that used the force-load bit.
    pub force_load_writes: u64,
    /// Number of high-byte latch writes that auto-started a one-shot timer.
    pub auto_start_writes: u64,
    /// Number of timer underflows observed by the emulator.
    pub underflows: u64,
}

impl CiaTimerStats {
    const fn new() -> Self {
        Self {
            start_writes: 0,
            stop_writes: 0,
            force_load_writes: 0,
            auto_start_writes: 0,
            underflows: 0,
        }
    }
}

/// State of a single CIA 8520 chip.
#[derive(Clone, Debug)]
pub struct CiaState {
    /// Peripheral Data Register A.
    pub pra: u8,
    /// Peripheral Data Register B.
    pub prb: u8,
    /// Data Direction Register A.
    pub ddra: u8,
    /// Data Direction Register B.
    pub ddrb: u8,
    /// Timer A counter.
    pub timer_a: u16,
    /// Timer A latch (reload value).
    pub timer_a_latch: u16,
    /// Timer A control/write evidence counters.
    pub timer_a_stats: CiaTimerStats,
    /// Timer B counter.
    pub timer_b: u16,
    /// Timer B latch (reload value).
    pub timer_b_latch: u16,
    /// Timer B control/write evidence counters.
    pub timer_b_stats: CiaTimerStats,
    /// E-clock edges remaining before timers A and B start counting.
    pub start_delay: [u8; 2],
    /// Half base clocks until IPL. INTREQ precedes it by six base clocks.
    pub irq_delay: u8,
    /// Control Register A.
    pub cra: u8,
    /// Control Register B.
    pub crb: u8,
    /// Interrupt control data (pending flags).
    pub icr_data: u8,
    /// Interrupt control mask (enabled interrupts).
    pub icr_mask: u8,
    /// Whether the interrupt line is currently asserted (IR flag, bit 7).
    pub icr_ir: bool,
    /// Time-of-day counter (low, mid, high).
    pub tod: [u8; 3],
    /// TOD alarm value.
    pub tod_alarm: [u8; 3],
    /// Counting starts on a low-byte write and stops on a high-byte write.
    pub tod_running: bool,
    /// Whether TOD output is latched.
    pub tod_latched: bool,
    /// Latched TOD value for reading.
    pub tod_latch: [u8; 3],
    /// Serial Data Register.
    pub sdr: u8,
    /// Number of guest writes observed per CIA register index.
    pub register_write_counts: [u64; 16],
    /// Last guest-written value per CIA register index.
    pub last_register_writes: [u8; 16],
}

impl CiaState {
    /// Fold this CIA's guest-visible state into `digest`.
    ///
    /// The CIA carries keyboard serial data and the timers, so it is machine state.
    /// It sat outside the state digest until M1-009, which meant a keystroke that had
    /// already reached `sdr` was invisible to a state comparison.
    ///
    /// The write-evidence counters are included because they are part of what a
    /// recorded run reports, so a replay that produced them differently should not
    /// compare equal.
    pub fn write_digest(&self, digest: &mut StateDigest) {
        digest.write_u16(u16::from(self.pra));
        digest.write_u16(u16::from(self.prb));
        digest.write_u16(u16::from(self.ddra));
        digest.write_u16(u16::from(self.ddrb));
        digest.write_u16(self.timer_a);
        digest.write_u16(self.timer_a_latch);
        digest.write_u16(self.timer_b);
        digest.write_u16(self.timer_b_latch);
        digest.write_bytes(&self.start_delay);
        digest.write_u16(u16::from(self.irq_delay));
        digest.write_u16(u16::from(self.cra));
        digest.write_u16(u16::from(self.crb));
        digest.write_u16(u16::from(self.icr_data));
        digest.write_u16(u16::from(self.icr_mask));
        digest.write_u16(u16::from(self.icr_ir));
        digest.write_u16(u16::from(self.sdr));
        digest.write_bytes(&self.tod);
        digest.write_bytes(&self.tod_alarm);
        digest.write_u16(u16::from(self.tod_running));
        digest.write_u16(u16::from(self.tod_latched));
        digest.write_bytes(&self.tod_latch);
        for count in self.register_write_counts {
            digest.write_u64(count);
        }
        digest.write_bytes(&self.last_register_writes);
    }
}

impl CiaState {
    /// Create a new CIA in its reset state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pra: 0,
            prb: 0xFF, // All outputs high after reset (active-low signals deasserted)
            ddra: 0,
            ddrb: 0,
            timer_a: 0xFFFF,
            timer_a_latch: 0xFFFF,
            timer_a_stats: CiaTimerStats::new(),
            timer_b: 0xFFFF,
            timer_b_latch: 0xFFFF,
            timer_b_stats: CiaTimerStats::new(),
            start_delay: [0; 2],
            irq_delay: 0,
            // FS-UAE CIA_reset selects toggle output on both timers.
            cra: 4,
            crb: 4,
            icr_data: 0,
            icr_mask: 0,
            icr_ir: false,
            tod: [0; 3],
            tod_alarm: [0; 3],
            tod_running: false,
            tod_latched: false,
            tod_latch: [0; 3],
            sdr: 0,
            register_write_counts: [0; 16],
            last_register_writes: [0; 16],
        }
    }

    /// Read a CIA register by index (0x0–0xF).
    #[must_use]
    pub fn read(&mut self, reg: u8) -> u8 {
        match reg {
            REG_PRA => self.pra,
            REG_PRB => self.prb,
            REG_DDRA => self.ddra,
            REG_DDRB => self.ddrb,
            REG_TALO => (self.timer_a & 0xFF) as u8,
            REG_TAHI => (self.timer_a >> 8) as u8,
            REG_TBLO => (self.timer_b & 0xFF) as u8,
            REG_TBHI => (self.timer_b >> 8) as u8,
            REG_TOD_LO => {
                let val = if self.tod_latched {
                    self.tod_latch[0]
                } else {
                    self.tod[0]
                };
                self.tod_latched = false;
                val
            }
            REG_TOD_MID => {
                if self.tod_latched {
                    self.tod_latch[1]
                } else {
                    self.tod[1]
                }
            }
            REG_TOD_HI => {
                self.tod_latched = true;
                self.tod_latch = self.tod;
                self.tod_latch[2]
            }
            REG_SDR => self.sdr,
            REG_ICR => {
                let mut val = self.icr_data;
                if self.icr_ir {
                    val |= 0x80;
                }
                self.icr_data = 0;
                self.icr_ir = false;
                val
            }
            REG_CRA => self.cra,
            REG_CRB => self.crb,
            _ => 0,
        }
    }

    /// Write a CIA register by index (0x0–0xF).
    pub fn write(&mut self, reg: u8, value: u8) {
        let reg_index = usize::from(reg & 0x0F);
        self.register_write_counts[reg_index] += 1;
        self.last_register_writes[reg_index] = value;

        match reg {
            REG_PRA => self.pra = value,
            REG_PRB => self.prb = value,
            REG_DDRA => self.ddra = value,
            REG_DDRB => self.ddrb = value,
            REG_TALO => self.timer_a_latch = (self.timer_a_latch & 0xFF00) | u16::from(value),
            REG_TAHI => {
                self.timer_a_latch = (self.timer_a_latch & 0x00FF) | (u16::from(value) << 8);
                // Writing high byte loads counter if timer stopped. In one-shot
                // mode, the high-byte write also starts the timer.
                if self.cra & (CR_START | CR_ONESHOT) != CR_START {
                    self.timer_a = self.timer_a_latch;
                }
                if self.cra & CR_ONESHOT != 0 {
                    if self.cra & CR_START == 0 {
                        self.timer_a_stats.auto_start_writes += 1;
                    }
                    self.start_delay[0] = 3;
                    self.cra |= CR_START;
                }
            }
            REG_TBLO => self.timer_b_latch = (self.timer_b_latch & 0xFF00) | u16::from(value),
            REG_TBHI => {
                self.timer_b_latch = (self.timer_b_latch & 0x00FF) | (u16::from(value) << 8);
                if self.crb & (CR_START | CR_ONESHOT) != CR_START {
                    self.timer_b = self.timer_b_latch;
                }
                if self.crb & CR_ONESHOT != 0 {
                    if self.crb & CR_START == 0 {
                        self.timer_b_stats.auto_start_writes += 1;
                    }
                    self.start_delay[1] = if self.crb & 0x40 == 0 { 3 } else { 0 };
                    self.crb |= CR_START;
                }
            }
            REG_TOD_LO => {
                if self.crb & 0x80 != 0 {
                    self.tod_alarm[0] = value;
                } else {
                    self.tod[0] = value;
                    self.tod_running = true;
                    self.check_alarm(self.tod);
                }
            }
            REG_TOD_MID => {
                if self.crb & 0x80 != 0 {
                    self.tod_alarm[1] = value;
                } else {
                    self.tod[1] = value;
                }
            }
            REG_TOD_HI => {
                if self.crb & 0x80 != 0 {
                    self.tod_alarm[2] = value;
                } else {
                    self.tod[2] = value;
                    self.tod_running = false;
                }
            }
            REG_SDR => self.sdr = value,
            REG_ICR => {
                if value & ICR_SET != 0 {
                    self.icr_mask |= value & 0x1F;
                } else {
                    self.icr_mask &= !(value & 0x1F);
                }
                self.rethink_irq();
            }
            REG_CRA => {
                update_timer_control(
                    &mut self.timer_a_stats,
                    self.cra,
                    value,
                    &mut self.start_delay[0],
                );
                self.cra = value & !CR_LOAD;
                if value & CR_LOAD != 0 {
                    self.timer_a = self.timer_a_latch;
                }
            }
            REG_CRB => {
                update_timer_control(
                    &mut self.timer_b_stats,
                    self.crb,
                    value,
                    &mut self.start_delay[1],
                );
                if value & 0x40 != 0 {
                    self.start_delay[1] = 0;
                }
                self.crb = value & !CR_LOAD;
                if value & CR_LOAD != 0 {
                    self.timer_b = self.timer_b_latch;
                }
            }
            _ => {}
        }
    }
}

impl CiaState {
    /// Advance one E-clock. Returns true on a rising CIA interrupt latch.
    pub fn tick(&mut self) -> bool {
        self.advance_irq(E_CLOCK_020);
        self.clock_timers();
        self.rethink_irq()
    }

    // FS-UAE 3.2.35 cia.cpp, CIA_update_check. Timer B in cascade mode
    // receives timer A underflows instead of independent E-clock edges.
    fn clock_timers(&mut self) -> bool {
        let a = self.cra & 0x21 == CR_START
            && clock_timer(
                &mut self.timer_a,
                self.timer_a_latch,
                &mut self.cra,
                &mut self.start_delay[0],
                &mut self.timer_a_stats,
            );
        let b_clock = match self.crb & 0x61 {
            CR_START => true,
            0x41 | 0x61 => a,
            _ => false,
        };
        let b = b_clock
            && clock_timer(
                &mut self.timer_b,
                self.timer_b_latch,
                &mut self.crb,
                &mut self.start_delay[1],
                &mut self.timer_b_stats,
            );
        if a {
            self.icr_data |= ICR_TA;
        }
        if b {
            self.icr_data |= ICR_TB;
        }
        a || b
    }

    pub(crate) fn rethink_irq(&mut self) -> bool {
        let pending = self.icr_data & self.icr_mask & 0x1f;
        if pending == 0 || self.icr_ir {
            return false;
        }
        self.icr_ir = true;
        // FS-UAE RethinkICRA/B: one E-clock plus five CPU clocks.
        if self.irq_delay == 0 {
            self.irq_delay = IRQ_DELAY;
        }
        true
    }

    pub(crate) fn advance_irq(&mut self, ticks: u8) -> bool {
        let in_flight = self.irq_delay > PAULA_TICKS;
        self.irq_delay = self.irq_delay.saturating_sub(ticks);
        self.irq_delay <= PAULA_TICKS && (in_flight || self.icr_ir)
    }

    fn awaiting_ipl(&self) -> bool {
        (1..=PAULA_TICKS).contains(&self.irq_delay)
    }

    /// Advance the TOD counter by one tick.
    pub fn tick_tod(&mut self) {
        if !self.tod_running {
            return;
        }
        self.tod[0] = self.tod[0].wrapping_add(1);
        if self.tod[0] == 0 {
            // FS-UAE 3.2.35 checkalarm models the 8520 TODMED
            // ripple carry. The low nibble clears before the high
            // nibble increments, briefly exposing a second match.
            if self.tod[1] & 0x0f == 0x0f {
                self.check_alarm([0, self.tod[1] & 0xf0, self.tod[2]]);
            }
            self.tod[1] = self.tod[1].wrapping_add(1);
            if self.tod[1] == 0 {
                self.tod[2] = self.tod[2].wrapping_add(1);
            }
        }
        self.check_alarm(self.tod);
    }

    fn check_alarm(&mut self, value: [u8; 3]) {
        if value == self.tod_alarm {
            self.icr_data |= ICR_ALARM;
            self.rethink_irq();
        }
    }

    /// Check if the interrupt line is asserted.
    #[must_use]
    pub const fn irq_pending(&self) -> bool {
        self.icr_ir
    }

    /// Trigger the /FLAG interrupt (bit 4, 0x10).
    /// Returns true on a rising CIA interrupt latch, before propagation to Paula.
    pub fn set_flag(&mut self) -> bool {
        self.icr_data |= 0x10; // ICR_FLG (bit 4)
        self.rethink_irq()
    }
}

fn clock_timer(
    counter: &mut u16,
    latch: u16,
    control: &mut u8,
    delay: &mut u8,
    stats: &mut CiaTimerStats,
) -> bool {
    if *delay != 0 {
        *delay -= 1;
        return false;
    }
    if *counter != 0 {
        *counter -= 1;
        return false;
    }
    stats.underflows += 1;
    *counter = latch;
    if *control & CR_ONESHOT != 0 {
        *control &= !CR_START;
    }
    true
}

fn update_timer_control(stats: &mut CiaTimerStats, previous: u8, next: u8, delay: &mut u8) {
    if previous & CR_START == 0 && next & CR_START != 0 {
        *delay = 2;
        stats.start_writes += 1;
    }
    if previous & CR_START != 0 && next & CR_START == 0 {
        *delay = 0;
        stats.stop_writes += 1;
    }
    if next & CR_LOAD != 0 {
        stats.force_load_writes += 1;
    }
}

impl Default for CiaState {
    fn default() -> Self {
        Self::new()
    }
}

/// A pair of CIA chips (CIA-A and CIA-B) as found in the Amiga.
#[derive(Clone, Debug)]
pub struct CiaPair {
    /// Last CIA bus reference in native CPU ticks modulo one E-clock.
    pub bus_phase: u8,
    /// Free-running timer origin in 020 CPU ticks, zero on the 68000.
    pub timer_phase: u8,
    /// Number of keyboard startup bytes already sent, including resync.
    pub keyboard_startup: u8,
    /// Fields left until retransmission, zero after the CRA handshake.
    pub keyboard_retry: u8,
    /// Keep a copy independent of the guest-writable SDR.
    pub keyboard_byte: u8,
    /// CIA-A (directly drives keyboard, gameports, disk, LED).
    pub cia_a: CiaState,
    /// CIA-B (directly drives parallel port, disk control).
    pub cia_b: CiaState,
}

impl CiaPair {
    // Time is measured from the start of the reset prefetch, so the E-clock
    // continues across instructions, scanlines, STOP and suspend/resume.
    fn phase(clock: u64, period: u8) -> u8 {
        u8::try_from(clock % u64::from(period)).expect("phase fits in a byte")
    }

    pub(crate) fn sync_bus(&mut self, clock: u64, period: u8) {
        self.bus_phase = Self::phase(clock, period);
    }

    pub(crate) fn vsync(&mut self) {
        if self.keyboard_retry != 0 {
            self.keyboard_retry -= 1;
            if self.keyboard_retry == 0 {
                self.send_keyboard_byte(self.keyboard_byte);
            }
        }
    }

    pub(crate) fn write_a(&mut self, reg: u8, value: u8) {
        // FS-UAE WriteCIAA: switching SP from output to input acknowledges a byte.
        if reg == REG_CRA && self.cia_a.cra & 0x40 != 0 && value & 0x40 == 0 {
            self.keyboard_retry = 0;
        }
        self.cia_a.write(reg, value);
    }

    pub(crate) fn send_keyboard_byte(&mut self, byte: u8) {
        self.keyboard_byte = byte;
        self.keyboard_retry = 64;
        self.cia_a.sdr = byte;
        self.cia_a.icr_data |= 0x08;
        self.cia_a.rethink_irq();
    }

    pub(crate) fn delayed_interrupts(&self) -> u16 {
        let mut delayed = 0;
        if self.cia_a.awaiting_ipl() {
            delayed |= custom::INT_PORTS;
        }
        if self.cia_b.awaiting_ipl() {
            delayed |= custom::INT_EXTER;
        }
        delayed
    }

    pub(crate) fn valid_timing(&self, period: u8) -> bool {
        self.bus_phase < period
            && (self.timer_phase == 0 || period == E_CLOCK_020 && self.timer_phase < period)
            && self.keyboard_startup <= 3
            && self.keyboard_retry <= 64
            && [&self.cia_a, &self.cia_b].iter().all(|c| {
                c.start_delay.iter().all(|delay| *delay <= 3)
                    && c.irq_delay <= IRQ_DELAY
                    && (period == E_CLOCK_020 || c.irq_delay.is_multiple_of(2))
            })
    }

    // FS-UAE cia_wait_pre/post. Start on the next E-edge relative to the
    // last CIA_calctimers call, transfer at 4/10, release at 10/10.
    pub(crate) fn wait(&self, clock: u64, period: u8) -> u8 {
        (self.bus_phase + period - Self::phase(clock, period)) % period
    }

    pub(crate) fn reschedule(&mut self, reg: u8, data_clock: u64, period: u8) {
        if matches!(reg, REG_TALO..=REG_TBHI | REG_SDR | REG_CRA | REG_CRB) {
            self.sync_bus(data_clock, period);
        }
    }

    // Timers and HSYNC-driven serial requests can start on opposite
    // halves of a base clock. Keep each IRQ delay relative to its source.
    pub(crate) fn advance_ticks(&mut self, mut from: u64, to: u64) -> u16 {
        let mut requests = 0;
        // FS-UAE div10 retains the remainder at each CIA_update.
        // Latch writes and VSYNC change the access reference only.
        while from < to {
            let phase = Self::phase(from, E_CLOCK_020);
            let edge = E_CLOCK_020 - (phase + E_CLOCK_020 - self.timer_phase) % E_CLOCK_020;
            let ticks = edge.min(u8::try_from(to - from).unwrap_or(u8::MAX));
            if self.cia_a.advance_irq(ticks) {
                requests |= custom::INT_PORTS;
            }
            if self.cia_b.advance_irq(ticks) {
                requests |= custom::INT_EXTER;
            }
            if ticks == edge {
                let a = self.cia_a.clock_timers();
                let b = self.cia_b.clock_timers();
                if a || b {
                    self.bus_phase = self.timer_phase;
                    self.cia_a.rethink_irq();
                    self.cia_b.rethink_irq();
                }
            }
            from += u64::from(ticks);
        }
        requests
    }

    /// Create a new CIA pair in reset state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bus_phase: 0,
            timer_phase: 0,
            keyboard_startup: 0,
            keyboard_retry: 0,
            keyboard_byte: 0,
            cia_a: CiaState::new(),
            cia_b: CiaState::new(),
        }
    }
}

impl Default for CiaPair {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_b_cascade_counts_the_first_a_underflow() {
        // FS-UAE CIA_update_check clocks a cascaded timer B directly on
        // timer A underflow, without independent E-clock decrements.
        let mut cia = CiaState::new();
        cia.write(REG_TALO, 1);
        cia.write(REG_TAHI, 0);
        cia.write(REG_TBLO, 1);
        cia.write(REG_TBHI, 0);
        cia.write(REG_CRB, 0x41);
        cia.write(REG_CRA, 1);
        for _ in 0..3 {
            cia.tick();
            assert_eq!(cia.timer_b, 1);
        }
        cia.tick();
        assert_eq!(cia.timer_b, 0);
        cia.tick();
        cia.tick();
        assert_eq!(cia.timer_b_stats.underflows, 1);
    }

    #[test]
    fn a1200_serial_irq_keeps_the_hsync_phase_across_odd_timer_edges() {
        let mut cia = CiaPair::new();
        cia.timer_phase = 7;
        cia.cia_a.icr_mask = 8;
        cia.send_keyboard_byte(0);
        assert_eq!(cia.advance_ticks(0, 29), 0);
        assert_eq!(cia.advance_ticks(29, 30), custom::INT_PORTS);
        cia.advance_ticks(30, 41);
        assert_eq!(cia.delayed_interrupts(), custom::INT_PORTS);
        cia.advance_ticks(41, 42);
        assert_eq!(cia.delayed_interrupts(), 0);
    }

    #[test]
    fn cia_b_irq_latch_precedes_level_six_and_keeps_its_request() {
        let mut cia = CiaPair::new();
        cia.cia_b.write(REG_ICR, ICR_SET | 0x10);
        assert!(cia.cia_b.set_flag());
        assert_eq!(cia.advance_ticks(0, 28), 0);
        assert_eq!(cia.advance_ticks(28, 30), custom::INT_EXTER);
        assert_eq!(cia.delayed_interrupts(), custom::INT_EXTER);
        assert_eq!(cia.advance_ticks(30, 42), custom::INT_EXTER);
        assert_eq!(cia.delayed_interrupts(), 0);
        assert_eq!(cia.cia_b.read(REG_ICR), 0x90);
        assert_eq!(cia.advance_ticks(42, 44), 0);
    }

    #[test]
    fn timer_a_countdown_and_underflow() {
        let mut cia = CiaState::new();
        cia.write(REG_TALO, 3);
        cia.write(REG_TAHI, 0);
        // Enable timer A interrupt
        cia.write(REG_ICR, ICR_SET | ICR_TA);
        // Start timer
        cia.write(REG_CRA, CR_START);

        for _ in 0..2 {
            assert!(!cia.tick());
            assert_eq!(cia.timer_a, 3);
        }
        assert!(!cia.tick()); // 3 -> 2
        assert!(!cia.tick()); // 2 -> 1
        assert!(!cia.tick()); // 1 -> 0
        assert!(cia.tick()); // 0 -> underflow, reload
        assert_eq!(cia.timer_a, 3);
    }

    #[test]
    fn one_shot_stops_after_underflow() {
        let mut cia = CiaState::new();
        cia.write(REG_TALO, 1);
        cia.write(REG_TAHI, 0);
        cia.write(REG_CRA, CR_START | CR_ONESHOT);

        for _ in 0..2 {
            assert!(!cia.tick());
            assert_eq!(cia.timer_a, 1);
        }
        cia.tick(); // 1 -> 0
        cia.tick(); // 0 -> underflow, stop
        assert_eq!(cia.cra & CR_START, 0);
        // Timer should not decrement further
        let val = cia.timer_a;
        cia.tick();
        assert_eq!(cia.timer_a, val);
    }

    #[test]
    fn one_shot_timer_a_high_byte_write_starts_timer() {
        let mut cia = CiaState::new();
        cia.write(REG_CRA, CR_ONESHOT);
        cia.write(REG_TALO, 3);
        cia.write(REG_TAHI, 0);

        assert_eq!(cia.timer_a, 3);
        assert_eq!(cia.cra & CR_START, CR_START);
        assert_eq!(cia.timer_a_stats.start_writes, 0);
        assert_eq!(cia.timer_a_stats.auto_start_writes, 1);
        for _ in 0..3 {
            cia.tick();
            assert_eq!(cia.timer_a, 3);
        }
        cia.tick();
        assert_eq!(cia.timer_a, 2);
    }

    #[test]
    fn timer_control_write_stats_track_start_stop_and_load() {
        let mut cia = CiaState::new();

        cia.write(REG_CRA, CR_LOAD);
        cia.write(REG_CRA, CR_START | CR_LOAD);
        cia.write(REG_CRA, CR_START);
        cia.write(REG_CRA, 0);

        assert_eq!(cia.timer_a_stats.force_load_writes, 2);
        assert_eq!(cia.timer_a_stats.start_writes, 1);
        assert_eq!(cia.timer_a_stats.stop_writes, 1);
    }

    #[test]
    fn register_write_evidence_tracks_counts_and_last_values() {
        let mut cia = CiaState::new();

        cia.write(REG_TALO, 0x34);
        cia.write(REG_TALO, 0x56);
        cia.write(REG_CRA, CR_START);

        assert_eq!(cia.register_write_counts[usize::from(REG_TALO)], 2);
        assert_eq!(cia.last_register_writes[usize::from(REG_TALO)], 0x56);
        assert_eq!(cia.register_write_counts[usize::from(REG_CRA)], 1);
        assert_eq!(cia.last_register_writes[usize::from(REG_CRA)], CR_START);
    }

    #[test]
    fn icr_mask_enable_disable() {
        let mut cia = CiaState::new();
        // Enable TA interrupt
        cia.write(REG_ICR, ICR_SET | ICR_TA);
        assert_eq!(cia.icr_mask & ICR_TA, ICR_TA);
        // Disable TA interrupt
        cia.write(REG_ICR, ICR_TA);
        assert_eq!(cia.icr_mask & ICR_TA, 0);
    }

    #[test]
    fn icr_read_clears_pending() {
        let mut cia = CiaState::new();
        cia.icr_data = ICR_TA | ICR_TB;
        let val = cia.read(REG_ICR);
        assert_eq!(val, ICR_TA | ICR_TB);
        assert_eq!(cia.icr_data, 0);
    }

    // FS-UAE 3.2.35 checkalarm: the low twelve bits briefly clear
    // before the carry reaches the upper twelve bits. Only ticks do this.
    #[test]
    fn tod_alarm_compares_the_transient_carry_value() {
        let mut cia = CiaState::new();
        cia.tod_alarm = [0, 0x20, 1];
        cia.tod = [0xff, 0x2f, 1];
        cia.write(REG_TOD_LO, 0xff);
        assert_eq!(cia.read(REG_ICR), 0);
        cia.tick_tod();
        assert_eq!(cia.tod, [0, 0x30, 1]);
        assert_eq!(cia.read(REG_ICR), ICR_ALARM);
        cia.tod = [0xff, 0x2e, 1];
        cia.tick_tod();
        assert_eq!(cia.read(REG_ICR), 0);
    }

    #[test]
    fn tod_counter_increments() {
        let mut cia = CiaState::new();
        cia.write(REG_TOD_LO, 0);
        for _ in 0..256 {
            cia.tick_tod();
        }
        assert_eq!(cia.tod[0], 0);
        assert_eq!(cia.tod[1], 1);
    }

    #[test]
    fn register_read_write_roundtrip() {
        let mut cia = CiaState::new();
        cia.write(REG_PRA, 0xAB);
        assert_eq!(cia.read(REG_PRA), 0xAB);
        cia.write(REG_DDRA, 0xCD);
        assert_eq!(cia.read(REG_DDRA), 0xCD);
        cia.write(REG_SDR, 0x42);
        assert_eq!(cia.read(REG_SDR), 0x42);
    }
}
