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
        /// The current line has 228 colour clocks. NTSC toggles this at HSYNC.
        pub(crate) long_line: bool,
        /// LOL as VPOSR reports it. VPOSW changes it during a line.
        pub(crate) lol: bool,
        /// The previous line had 228 colour clocks. Its right edge is still open.
        pub(crate) previous_long: bool,
        /// VPOSR and VHPOSR held while waiting for external sync.
        pub(crate) sync_latch: Option<(u16, u16)>,
        /// Vertical beam position, including the optional long-field line.
        pub vpos: u16,
        /// Horizontal beam position (0–226 color clocks).
        pub hpos: u16,
        /// Color palette registers.
        pub color: [u16; PALETTE_SIZE],
        /// Video standard of the machine: its crystal and Agnus revision.
        video_standard: VideoStandard,
        /// Beam geometry in use. Alice can select it with BEAMCON0.
        raster: VideoStandard,
        /// Last BEAMCON0 value. PAL applies from the next vertical sync.
        beamcon0: u16,
        /// AGA identification registers (Alice and Lisa).
        pub(crate) aga: bool,
        /// CPU tick of delivery and changed INTENA / INTREQ bits. Paula
        /// can have two CPU writes in flight during its three-slot delay.
        pub(crate) ipl_writes: [(u64,u16,u16); 2],
    }
}

const IPL_DELAY_TICKS: u64 = crate::cia::PAULA_DELAY as u64 * 2;

impl ChipsetState {
    // Only Alice has a BEAMCON0 register.
    pub(crate) fn valid_raster(&self) -> bool {
        self.aga
            || (self.raster == self.video_standard
                && self.beamcon0 == self.video_standard.beamcon0())
    }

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
    /// The video standard fixes what `VPOSR` reports and where the beam wraps
    /// until software selects another raster with `BEAMCON0`.
    #[must_use]
    pub const fn new(video_standard: VideoStandard) -> Self {
        Self {
            dmacon: 0,
            intena: 0,
            intreq: 0,
            long_field: false,
            long_line: false,
            lol: false,
            previous_long: false,
            sync_latch: None,
            vpos: 0,
            hpos: 0,
            color: [0; PALETTE_SIZE],
            video_standard,
            raster: video_standard,
            beamcon0: video_standard.beamcon0(),
            aga: false,
            ipl_writes: [(0, 0, 0); 2],
        }
    }

    /// Video standard of the machine: its crystal and Agnus revision.
    #[must_use]
    pub const fn video_standard(&self) -> VideoStandard {
        self.video_standard
    }

    /// Beam geometry in use.
    #[must_use]
    pub const fn raster(&self) -> VideoStandard {
        self.raster
    }

    // Keep the historical digest for short lines and the reset raster.
    pub(crate) fn write_raster_digest(&self, digest: &mut crate::digest::StateDigest) {
        let line = [self.long_line, self.lol, self.previous_long].map(u16::from);
        if line != [0; 3] {
            digest.write_u16(2);
            digest.write_u16_slice(&line);
        }
        if self.raster != self.video_standard || self.beamcon0 != self.video_standard.beamcon0() {
            digest.write_u16(3);
            digest.write_u16(self.raster.digest_tag());
            digest.write_u16(self.beamcon0);
        }
    }

    // FS-UAE 3.2.35 custom.cpp, vsync_handler_post and init_hz. The line
    // counter and LOL have already advanced into line zero.
    pub(crate) fn latch_raster(&mut self) {
        let previous = self.raster;
        if self.aga {
            self.raster = VideoStandard::from_beamcon0(self.beamcon0);
        }
        // The switch restarts line zero, always as a short line.
        self.long_line &= self.raster == previous;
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
            // Only an ECS or later Agnus reports LOL.
            | (if self.aga && self.lol { 0x80 } else { 0 })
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
                self.beam_sample(custom::VPOSR, colour_clocks, value & 4 != 0),
                self.beam_sample(custom::VHPOSR, colour_clocks, value & 4 != 0),
            ));
        }
    }

    // FS-UAE custom.cpp, HPOS_SHIFT and VPOS_INC_DELAY. The CPU sees
    // horizontal position one colour clock ahead of the shifted beam.
    // The vertical counter advances when the shifted position reaches 1.
    pub(crate) fn beam_sample(&self, offset: u16, colour_clocks: u64, lace: bool) -> u16 {
        if let Some((high, low)) = self.sync_latch {
            return if offset == custom::VPOSR { high } else { low };
        }
        let shifted = colour_clocks + 3;
        let lines = u64::from(self.raster.field_last_line(self.long_field)) + 1;
        let advanced = self.locate(shifted - 1).0;
        let v = (u64::from(self.vpos) + advanced) % lines;
        let v = u16::try_from(v).expect("field fits in u16");
        if offset == custom::VPOSR {
            // LOF toggles with the vertical counter, LOL at HSYNC.
            let lol = self.lol != self.lol_after(self.locate(colour_clocks).0);
            let lof = lace && advanced >= u64::from(self.lines_to_vsync());
            (self.vposr() & !1) ^ (u16::from(self.aga && lol) << 7 | u16::from(lof) << 15)
                | ((v >> 8) & 1)
        } else {
            (v << 8) | self.locate(shifted + 1).1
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
            self.raster
                .field_last_line(self.long_field)
                .saturating_sub(self.vpos)
                + 1
        };
        self.span(lines) * 2 + 2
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
        if self.hpos + 1 >= self.line_slots(0) {
            return self.advance_scanline();
        }
        self.hpos += 1;
        false
    }

    // FS-UAE 3.2.35 and WinUAE 07491870 custom.cpp, islinetoggle. An NTSC
    // Agnus adds one colour clock to every second line (LOL), across fields.
    // LOLDIS keeps all lines short.
    const fn toggles_lines(&self) -> bool {
        matches!(self.raster, VideoStandard::Ntsc) && self.beamcon0 & custom::BEAMCON0_LOLDIS == 0
    }

    /// LOL in the line that starts `ahead` lines after the current one.
    const fn lol_after(&self, ahead: u64) -> bool {
        if self.toggles_lines() {
            self.lol ^ (ahead % 2 == 1)
        } else {
            self.lol && ahead == 0
        }
    }

    /// Colour clocks in the line that starts `ahead` lines after the current one.
    pub(crate) const fn line_slots(&self, ahead: u64) -> u16 {
        let long = if ahead == 0 {
            self.long_line
        } else {
            self.lol_after(ahead)
        };
        crate::events::LINE_CLOCKS + long as u16
    }

    /// Colour clocks in `lines` consecutive lines, starting with the current one.
    pub(crate) fn span(&self, lines: u16) -> u32 {
        let Some(rest) = lines.checked_sub(1).map(u32::from) else {
            return 0;
        };
        let long = if self.toggles_lines() {
            rest.midpoint(u32::from(self.lol_after(1)))
        } else {
            0
        };
        u32::from(self.line_slots(0)) + rest * u32::from(crate::events::LINE_CLOCKS) + long
    }

    /// Split colour clocks since the start of the current line into the
    /// number of completed lines and the position in the line reached.
    pub(crate) fn locate(&self, slots: u64) -> (u64, u16) {
        let current = u64::from(self.line_slots(0));
        let (lines, h) = if slots < current {
            (0, slots)
        } else {
            let first = u64::from(self.line_slots(1));
            let pair = first + u64::from(self.line_slots(2));
            let (pairs, rest) = ((slots - current) / pair, (slots - current) % pair);
            if rest < first {
                (pairs * 2 + 1, rest)
            } else {
                (pairs * 2 + 2, rest - first)
            }
        };
        (lines, u16::try_from(h).expect("line fits in u16"))
    }

    /// Lines from the start of the current one to the next vertical sync.
    pub(crate) fn lines_to_vsync(&self) -> u16 {
        self.raster
            .field_last_line(self.long_field)
            .saturating_sub(self.vpos)
            + 1
    }

    pub(crate) fn last_field_line(&self) -> bool {
        self.vpos >= self.raster.field_last_line(self.long_field)
    }

    pub(crate) fn advance_scanline(&mut self) -> bool {
        self.hpos = 0;
        self.previous_long = self.long_line;
        self.lol = self.lol_after(1);
        self.long_line = self.lol;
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
            custom::BEAMCON0 => self.beamcon0,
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
            custom::VPOSW => {
                self.long_field = value & 0x8000 != 0;
                // FS-UAE 3.2.35 VPOSW, CSMASK_ECS_AGNUS. The line in
                // progress keeps its length until set_hpos.
                if self.aga {
                    self.lol = self.toggles_lines() && value & 0x80 != 0;
                }
            }
            custom::BEAMCON0 if self.aga => self.beamcon0 = value,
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

    // FS-UAE 3.2.35 set_hpos, maxhpos = maxhpos_short + lol. The Agnus
    // counts to 227 on every second NTSC line and never on a PAL line.
    #[test]
    fn ntsc_lines_alternate_between_227_and_228_colour_clocks() {
        for (standard, lengths) in [
            (VideoStandard::Pal, [227, 227, 227]),
            (VideoStandard::Ntsc, [227, 228, 227]),
        ] {
            let mut state = CustomChipState::new(standard);
            for (line, length) in (0..).zip(lengths) {
                assert_eq!(state.line_slots(0), length);
                assert_eq!(state.vpos, line);
                for _ in 0..length {
                    state.advance_beam();
                }
            }
            assert_eq!((state.vpos, state.hpos), (3, 0));
        }
    }

    // FS-UAE 3.2.35 hsync_handler_pre toggles LOL on every line, so an odd
    // field length inverts the order in the next field.
    #[test]
    fn long_lines_continue_across_fields() {
        let mut state = CustomChipState::new(VideoStandard::Ntsc);
        state.long_field = true;
        while !state.advance_scanline() {}
        assert!(state.long_line);
        state.long_field = false;
        while !state.advance_scanline() {}
        assert!(state.long_line);
    }

    // FS-UAE 3.2.35 init_hz and WinUAE 07491870 islinetoggle.
    #[test]
    fn beamcon0_selects_the_raster_at_the_next_vertical_sync() {
        let mut state = CustomChipState::new(VideoStandard::Ntsc);
        state.aga = true;
        while !state.advance_scanline() {}
        assert_eq!(state.vpos, 0);
        let vposr = state.vposr() & !0x80;
        state.write_register(custom::BEAMCON0, custom::BEAMCON0_PAL);
        assert_eq!(state.raster(), VideoStandard::Ntsc);
        let mut lines = 1;
        while !state.advance_scanline() {
            lines += 1;
        }
        assert_eq!(lines, 262);
        state.long_line = true;
        state.latch_raster();
        assert_eq!(state.raster(), VideoStandard::Pal);
        assert_eq!(state.line_slots(0), 227, "the switch restarts the line");
        assert_eq!(state.span(312), 312 * 227);
        // The identification bits belong to the chip.
        state.advance_scanline();
        assert_eq!(state.vposr(), vposr);

        state.write_register(custom::BEAMCON0, custom::BEAMCON0_LOLDIS);
        state.latch_raster();
        assert_eq!(state.raster(), VideoStandard::Ntsc);
        assert_eq!(state.span(262), 262 * 227, "LOLDIS");
    }

    #[test]
    fn an_ocs_agnus_has_no_beamcon0() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        state.write_register(custom::BEAMCON0, 0);
        state.latch_raster();
        assert_eq!(state.raster(), VideoStandard::Pal);
        assert_eq!(state.read_register(custom::BEAMCON0), custom::BEAMCON0_PAL);
    }

    // FS-UAE 3.2.35 VPOSR. LOF toggles two slots before the end of the field,
    // together with the vertical counter.
    #[test]
    fn a_read_at_the_end_of_an_interlaced_field_has_the_next_lof() {
        let mut state = CustomChipState::new(VideoStandard::Pal);
        state.vpos = 311;
        for (clock, lace, value) in [
            (224, true, 0x0001),
            (225, true, 0x8000),
            (227, true, 0x8000),
            (225, false, 0x0000),
        ] {
            let vposr = state.beam_sample(custom::VPOSR, clock, lace);
            assert_eq!(vposr, value, "{clock} {lace}");
        }
    }

    // FS-UAE 3.2.35 VHPOSR reads three slots ahead and wraps at maxhpos.
    #[test]
    fn beam_readback_reaches_227_on_a_long_line() {
        let mut state = CustomChipState::new(VideoStandard::Ntsc);
        state.vpos = 100;
        for (long, h, expected) in [
            (false, 222, 0x64e2),
            (false, 223, 0x6400),
            (true, 223, 0x64e3),
            (true, 224, 0x6400),
            (true, 225, 0x6401),
            (true, 226, 0x6502),
        ] {
            (state.long_line, state.lol) = (long, long);
            assert_eq!(
                state.beam_sample(custom::VHPOSR, h, false),
                expected,
                "{long} {h}"
            );
        }
    }

    // FS-UAE 3.2.35 VPOSR, CSMASK_ECS_AGNUS.
    #[test]
    fn only_alice_reports_the_long_line() {
        let mut state = CustomChipState::new(VideoStandard::Ntsc);
        state.lol = true;
        assert_eq!(state.vposr(), 0x1000);
        state.aga = true;
        assert_eq!(state.vposr(), 0x3380);
    }

    // FS-UAE 3.2.35 VPOSR and hsync_handler_pre. MOVE.L VPOSR,D0 at the end
    // of a line in the A1200 Kickstart 3.1 NTSC boot reads the next one.
    #[test]
    fn a_read_after_hsync_sees_the_toggled_lol() {
        let mut state = CustomChipState::new(VideoStandard::Ntsc);
        state.aga = true;
        assert_eq!(state.beam_sample(custom::VPOSR, 226, false), 0x3300);
        assert_eq!(state.beam_sample(custom::VPOSR, 227, false), 0x3380);
        assert_eq!(state.beam_sample(custom::VPOSR, 227 + 228, false), 0x3300);
    }

    // FS-UAE 3.2.35 VPOSW and set_hpos. graphics.library clears LOL in
    // every vertical blank. The line in progress keeps its length.
    #[test]
    fn vposw_sets_lol_from_the_next_line_on() {
        for (aga, standard, next) in [
            (true, VideoStandard::Ntsc, [228, 228, 227]),
            (false, VideoStandard::Ntsc, [228, 227, 228]),
            (true, VideoStandard::Pal, [227, 227, 227]),
        ] {
            let mut state = CustomChipState::new(standard);
            state.aga = aga;
            state.advance_scanline();
            state.write_register(custom::VPOSW, 0);
            for (ahead, length) in (0..).zip(next) {
                assert_eq!(state.line_slots(ahead), length, "{aga} {ahead}");
            }
            let sum = u32::from(next.iter().sum::<u16>());
            assert_eq!(state.span(3), sum);
            assert_eq!(state.locate(u64::from(sum)), (3, 0));
            state.advance_scanline();
            assert_eq!(state.line_slots(0), next[1]);
            state.write_register(custom::VPOSW, 0x80);
            assert_eq!(state.vposr() & 0x80 != 0, aga && next[0] == 228);
        }
    }

    #[test]
    fn a_stall_over_several_ntsc_lines_splits_at_each_line_length() {
        let mut state = CustomChipState::new(VideoStandard::Ntsc);
        for long in [false, true] {
            (state.long_line, state.lol) = (long, long);
            let mut start = 0;
            for line in 0..6_u16 {
                assert_eq!(state.span(line), start);
                let length = state.line_slots(u64::from(line));
                let line = u64::from(line);
                assert_eq!(state.locate(u64::from(start)), (line, 0));
                start += u32::from(length);
                assert_eq!(state.locate(u64::from(start) - 1), (line, length - 1));
            }
        }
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
