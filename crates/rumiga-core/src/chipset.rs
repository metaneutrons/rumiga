// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Custom chip state and register read/write dispatcher.
//!
//! Implements the OCS custom chip register file with DMACON, INTENA/INTREQ
//! logic, and beam position tracking.

use crate::custom;
use crate::video::VideoStandard;

/// Number of color palette entries (OCS).
const PALETTE_SIZE: usize = 32;

/// Maximum horizontal position (color clocks per line, 0-indexed).
pub(crate) const HPOS_MAX: u16 = crate::events::LINE_CLOCKS - 1;

crate::state::device_state! {
    ChipsetState;
    /// Custom chip register state.
    #[derive(Clone, Debug)]
    pub struct CustomChipState {
        /// DMA controls and, on a timed A1200 read, sampled blitter flags.
        pub dmacon: u16,
        /// Interrupt enable register (active value, without set/clear bit).
        pub intena: u16,
        /// Interrupt request register (active value, without set/clear bit).
        pub intreq: u16,
        /// The LOF latch adds one scanline to the current field.
        pub(crate) long_field: bool,
        /// VPOSR and VHPOSR held while waiting for external sync.
        pub(crate) sync_latch: Option<(u16, u16)>,
        /// Vertical beam position, including the optional long-field line.
        pub vpos: u16,
        /// Horizontal beam position (0–226 color clocks).
        pub hpos: u16,
        /// Color palette registers.
        pub color: [u16; PALETTE_SIZE],
        /// Video standard that fixes the beam geometry.
        video_standard: VideoStandard,
        /// AGA identification registers (Alice and Lisa).
        pub(crate) aga: bool,
        /// CPU tick of delivery and changed INTENA / INTREQ bits. Paula
        /// can have two CPU writes in flight during its three-slot delay.
        pub(crate) ipl_writes: [(u64,u16,u16); 2],
    }
}

const IPL_DELAY_TICKS: u64 = crate::cia::PAULA_DELAY as u64 * 2;

impl ChipsetState {
    pub(crate) fn valid_ipl(&self, now: u64, stock_020: bool) -> bool {
        let [latest, older] = self.ipl_writes;
        let valid = |(until, enable, request): (u64, u16, u16)| {
            (until, enable, request) == (0, 0, 0)
                || (stock_020
                    && self.aga
                    && until > now
                    && until - now <= IPL_DELAY_TICKS
                    && (enable == 0) != (request == 0)
                    && (enable | request) & 0x8000 == 0)
        };
        valid(latest) && valid(older) && (older.0 == 0 || older.0 < latest.0)
    }
}

impl Default for CustomChipState {
    fn default() -> Self {
        Self::new(VideoStandard::Pal)
    }
}

impl CustomChipState {
    /// Create a new chip state with all registers zeroed.
    ///
    /// The video standard fixes where the beam wraps and what `VPOSR` and
    /// `BEAMCON0` report, so it belongs to the chip state rather than to the
    /// caller of each read.
    #[must_use]
    pub const fn new(video_standard: VideoStandard) -> Self {
        Self {
            dmacon: 0,
            intena: 0,
            intreq: 0,
            long_field: false,
            sync_latch: None,
            vpos: 0,
            hpos: 0,
            color: [0; PALETTE_SIZE],
            video_standard,
            aga: false,
            ipl_writes: [(0, 0, 0); 2],
        }
    }

    /// Video standard that fixes the beam geometry.
    #[must_use]
    pub const fn video_standard(&self) -> VideoStandard {
        self.video_standard
    }

    /// Value the chipset reports in `VPOSR`.
    ///
    /// Bit 15 is `LOF`, bits 14–8 carry the Agnus identification, of which bit 12
    /// reports NTSC, and the low bits carry the high bits of the beam position.
    /// On OCS Agnus only bit 0 of the beam high bits is visible, and the Agnus
    /// revision itself is not yet modelled.
    ///
    /// One implementation serves both the register shadow the guest reads and the
    /// direct register read, so the two cannot disagree.
    #[must_use]
    pub const fn vposr(&self) -> u16 {
        if let Some((high, _)) = self.sync_latch {
            return high;
        }
        ((self.long_field as u16) << 15)
            // FS-UAE 3.2.35 custom.cpp VPOSR, AGA Alice.
            | (if self.aga { 0x2300 } else { 0 })
            | self.video_standard.vposr_standard_bits()
            | ((self.vpos >> 8) & 1)
    }

    // FS-UAE custom.cpp, BPLCON0 and issyncstopped. Without a genlock
    // input ERSY holds CPU readback from its rising edge. The internal
    // raster and E-clock continue, but CIA-A loses its TOD pulse.
    pub(crate) fn external_sync(&mut self, value: u16, colour_clocks: u64) {
        if value & 2 == 0 {
            self.sync_latch = None;
        } else if self.sync_latch.is_none() {
            self.sync_latch = Some((
                self.beam_sample(custom::VPOSR, colour_clocks),
                self.beam_sample(custom::VHPOSR, colour_clocks),
            ));
        }
    }

    // FS-UAE custom.cpp, HPOS_SHIFT and VPOS_INC_DELAY. The CPU sees
    // horizontal position one colour clock ahead of the shifted beam.
    // The vertical counter advances when the shifted position reaches 1.
    pub(crate) fn beam_sample(&self, offset: u16, colour_clocks: u64) -> u16 {
        if let Some((high, low)) = self.sync_latch {
            return if offset == custom::VPOSR { high } else { low };
        }
        let line = u64::from(crate::events::LINE_CLOCKS);
        let shifted = colour_clocks + 3;
        let lines = u64::from(self.video_standard.field_last_line(self.long_field)) + 1;
        let v = (u64::from(self.vpos) + (shifted - 1) / line) % lines;
        let v = u16::try_from(v).expect("field fits in u16");
        if offset == custom::VPOSR {
            (self.vposr() & !1) | ((v >> 8) & 1)
        } else {
            let h = u16::try_from((shifted + 1) % line).expect("line fits in u16");
            (v << 8) | h
        }
    }

    /// Check if a DMA channel is enabled (master enable + channel bit).
    #[must_use]
    pub const fn dmaen(&self, channel_mask: u16) -> bool {
        (self.dmacon & channel_mask) != 0 && (self.dmacon & custom::DMA_MASTER) != 0
    }

    /// Compute the highest pending interrupt level (1–6), or 0 if none.
    ///
    /// Amiga interrupt priority mapping:
    /// - Level 1: TBE, DSKBLK, SOFT
    /// - Level 2: PORTS (CIA-A)
    /// - Level 3: COPER, VERTB, BLIT
    /// - Level 4: AUD0, AUD1, AUD2, AUD3
    /// - Level 5: RBF, DSKSYN
    /// - Level 6: EXTER (CIA-B)
    #[must_use]
    pub const fn interrupt_level(&self) -> u8 {
        Self::level_for(self.intreq & self.intena)
    }

    // A transfer can cross the field boundary before vpos advances.
    pub(crate) fn vertb_clock(&self) -> u32 {
        // A high-priority blit can keep the CPU waiting from any
        // scanline through VSYNC. The edge is one slot into line zero.
        let lines = if self.vpos == 0 {
            0
        } else {
            self.video_standard
                .field_last_line(self.long_field)
                .saturating_sub(self.vpos)
                + 1
        };
        u32::from(lines) * u32::from(crate::events::LINE_CLOCKS) * 2 + 2
    }

    // FS-UAE custom.cpp INTENA and INTREQ_0. Readback changes
    // immediately but the interrupt pins follow three colour clocks
    // later. Remember only bits affected by the CPU, leaving unrelated
    // requests from DMA and the CIAs visible on their own schedules.
    pub(crate) fn delay_ipl_write(&mut self, strobe: u64, old_enable: u16, old_request: u16) {
        let enable = self.intena ^ old_enable;
        let request = self.intreq ^ old_request;
        if enable | request != 0 {
            self.ipl_writes.rotate_right(1);
            self.ipl_writes[0] = (strobe + IPL_DELAY_TICKS, enable, request);
        }
    }

    pub(crate) fn advance_ipl(&mut self, now: u64) {
        for entry in &mut self.ipl_writes {
            if entry.0 <= now {
                *entry = (0, 0, 0);
            }
        }
    }

    // Paula latches VERTB one colour clock into line zero. IPL follows
    // three colour clocks later, independently of the CIA outputs.
    pub(crate) fn cpu_level(&self, requests: u16, mut delayed: u16, line_clock: u64) -> u8 {
        let mut enabled = self.intena;
        let mut pending = self.intreq | requests;
        for (_, enable, request) in self.ipl_writes {
            enabled ^= enable;
            pending ^= request;
        }
        if enabled & custom::INT_MASTER == 0 {
            return 0;
        }
        let edge = u64::from(self.vertb_clock());
        if (edge..edge + u64::from(crate::cia::PAULA_DELAY)).contains(&line_clock) {
            delayed |= custom::INT_VERTB;
        }
        Self::level_for(pending & enabled & 0x3fff & !delayed)
    }

    const fn level_for(pending: u16) -> u8 {
        if pending == 0 {
            return 0;
        }
        if pending & custom::INT_EXTER != 0 {
            6
        } else if pending & (custom::INT_RBF | custom::INT_DSKSYN) != 0 {
            5
        } else if pending
            & (custom::INT_AUD0 | custom::INT_AUD1 | custom::INT_AUD2 | custom::INT_AUD3)
            != 0
        {
            4
        } else if pending & (custom::INT_COPER | custom::INT_VERTB | custom::INT_BLIT) != 0 {
            3
        } else if pending & custom::INT_PORTS != 0 {
            2
        } else {
            1
        }
    }

    /// Advance beam position by one color clock. Returns true on vertical wrap.
    pub fn advance_beam(&mut self) -> bool {
        if self.hpos >= HPOS_MAX {
            return self.advance_scanline();
        }
        self.hpos += 1;
        false
    }

    pub(crate) fn last_field_line(&self) -> bool {
        self.vpos >= self.video_standard.field_last_line(self.long_field)
    }

    pub(crate) fn advance_scanline(&mut self) -> bool {
        self.hpos = 0;
        if self.last_field_line() {
            self.vpos = 0;
            return true;
        }
        self.vpos += 1;
        false
    }

    /// Read a custom chip register by offset (0x000–0x1FE).
    #[must_use]
    pub fn read_register(&self, offset: u16) -> u16 {
        match offset {
            custom::DMACONR => self.dmacon,
            // FS-UAE 3.2.35 custom.cpp DENISEID with A1200 IDE.
            custom::DENISEID => {
                if self.aga {
                    0x00f8
                } else {
                    0xffff
                }
            }
            custom::VPOSR => self.vposr(),
            custom::VHPOSR => self
                .sync_latch
                .map_or((self.vpos << 8) | (self.hpos & 0xff), |(_, low)| low),
            custom::BEAMCON0 => self.video_standard.beamcon0(),
            custom::INTENAR => self.intena,
            custom::INTREQR => self.intreq,
            o if (custom::COLOR00..=custom::COLOR31).contains(&o) => {
                let idx = ((o - custom::COLOR00) / 2) as usize;
                self.color[idx]
            }
            _ => 0,
        }
    }

    /// Write a custom chip register by offset (0x000–0x1FE).
    pub fn write_register(&mut self, offset: u16, value: u16) {
        match offset {
            custom::VPOSW => self.long_field = value & 0x8000 != 0,
            custom::DMACON => {
                apply_set_clear(&mut self.dmacon, value);
                self.dmacon &= custom::DMA_CONTROL_MASK;
            }
            custom::INTENA => apply_set_clear(&mut self.intena, value),
            custom::INTREQ => apply_set_clear(&mut self.intreq, value),
            o if (custom::COLOR00..=custom::COLOR31).contains(&o) => {
                let idx = ((o - custom::COLOR00) / 2) as usize;
                self.color[idx] = value & 0x0FFF;
            }
            _ => {}
        }
    }
}

/// Apply set/clear logic: bit 15 = set (OR), bit 15 clear = clear (AND NOT).
fn apply_set_clear(reg: &mut u16, value: u16) {
    let bits = value & 0x7FFF;
    if value & 0x8000 != 0 {
        *reg |= bits;
    } else {
        *reg &= !bits;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom;

    #[test]
    fn dmacon_enable_disable() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        // Set master + bitplane DMA
        state.write_register(
            custom::DMACON,
            0x8000 | custom::DMA_MASTER | custom::DMA_BITPLANE,
        );
        assert!(state.dmaen(custom::DMA_BITPLANE));
        assert!(!state.dmaen(custom::DMA_COPPER));

        // Clear master
        state.write_register(custom::DMACON, custom::DMA_MASTER);
        assert!(!state.dmaen(custom::DMA_BITPLANE));
    }

    #[test]
    fn intreq_intena_interrupt_level() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        // Enable VERTB interrupt
        state.write_register(custom::INTENA, 0x8000 | custom::INT_VERTB);
        // Request VERTB
        state.write_register(custom::INTREQ, 0x8000 | custom::INT_VERTB);
        assert_eq!(state.interrupt_level(), 3);

        // Also request EXTER
        state.write_register(custom::INTENA, 0x8000 | custom::INT_EXTER);
        state.write_register(custom::INTREQ, 0x8000 | custom::INT_EXTER);
        assert_eq!(state.interrupt_level(), 6);

        // Clear EXTER request
        state.write_register(custom::INTREQ, custom::INT_EXTER);
        assert_eq!(state.interrupt_level(), 3);
    }

    #[test]
    fn no_pending_interrupts_returns_zero() {
        let state = CustomChipState::new(VideoStandard::Pal);
        assert_eq!(state.interrupt_level(), 0);
    }

    #[test]
    fn beam_position_wraps() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        state.hpos = HPOS_MAX;
        state.vpos = 100;
        let vblank = state.advance_beam();
        assert!(!vblank);
        assert_eq!(state.hpos, 0);
        assert_eq!(state.vpos, 101);
    }

    #[test]
    fn beam_position_vertical_wrap() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        state.hpos = HPOS_MAX;
        state.vpos = VideoStandard::Pal.last_line();
        let vblank = state.advance_beam();
        assert!(vblank);
        assert_eq!(state.hpos, 0);
        assert_eq!(state.vpos, 0);
    }

    #[test]
    fn color_register_write_read() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        state.write_register(custom::COLOR00, 0x0F00);
        assert_eq!(state.read_register(custom::COLOR00), 0x0F00);
        state.write_register(custom::COLOR31, 0x0ABC);
        assert_eq!(state.read_register(custom::COLOR31), 0x0ABC);
    }

    #[test]
    fn beamcon0_reports_pal_timing() {
        let state = CustomChipState::new(VideoStandard::Pal);
        assert_eq!(state.read_register(custom::BEAMCON0), custom::BEAMCON0_PAL);
    }
}
