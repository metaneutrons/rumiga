// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Blitter DMA engine emulation.
//!
//! The blitter performs bulk memory operations (copy, fill, line draw) using
//! up to four DMA channels (A, B, C, D) and a configurable minterm logic
//! function. The machine advances area words or line pixels on the DMA clock.

#[cfg(test)]
use alloc::vec;
use alloc::vec::Vec;

/// Channel enable bit for source A.
const USE_A: u16 = 1 << 11;
/// Channel enable bit for source B.
const USE_B: u16 = 1 << 10;
/// Channel enable bit for source C.
const USE_C: u16 = 1 << 9;
/// Channel enable bit for destination D.
const USE_D: u16 = 1 << 8;

// FS-UAE blitter_interrupt schedules INTREQ four colour clocks from
// the start of the last main slot. We finish that slot two clocks later.
const IRQ_DELAY: u8 = 6 + crate::cia::PAULA_DELAY;

/// Maximum width value (width field of 0 means 64 words).
const MAX_WIDTH: u16 = 64;

crate::state::device_state! {
    BlitterSnapshot;
    /// Blitter state holding all registers and status flags.
    #[derive(Clone, Debug)]
    pub struct BlitterState {
        /// Control register 0: ASH\[15:12\], use flags\[11:8\], minterm\[7:0\].
        pub bltcon0: u16,
        /// Control register 1: BSH\[15:12\], EFE/IFE/FCI/DESC/LINE.
        pub bltcon1: u16,
        /// First word mask for channel A.
        pub bltafwm: u16,
        /// Last word mask for channel A.
        pub bltalwm: u16,
        /// Channel A pointer.
        pub bltapt: u32,
        /// Channel B pointer.
        pub bltbpt: u32,
        /// Channel C pointer.
        pub bltcpt: u32,
        /// Channel D pointer.
        pub bltdpt: u32,
        /// Channel A modulo.
        pub bltamod: i16,
        /// Channel B modulo.
        pub bltbmod: i16,
        /// Channel C modulo.
        pub bltcmod: i16,
        /// Channel D modulo.
        pub bltdmod: i16,
        /// Size register (height\[15:6\], width\[5:0\] in words). Writing starts blit.
        pub bltsize: u16,
        /// Active blit height in rows after legacy or ECS/AGA size decoding.
        pub vblitsize: u32,
        /// Active blit width in words after legacy or ECS/AGA size decoding.
        pub hblitsize: u32,
        /// Channel A data register.
        pub bltadat: u16,
        /// Channel B data register.
        pub bltbdat: u16,
        /// Channel C data register.
        pub bltcdat: u16,
        /// Previous raw B word for the blitter shift pipeline.
        bltbold: u16,
        row: u32,
        column: u32,
        a_previous: u16,
        pending_d: Option<(u32, u16)>,
        /// Physical address, write clock and overwritten word for DMA
        /// transfers completed ahead of the display during a CPU stall.
        spill_writes: Vec<(u32, u64, u16)>,
        fill_carry: bool,
        line_dot: bool,
        word_clocks: u8,
        irq_delay: u8,
        zero: bool,
        /// Held/shifted B value used when channel B DMA is disabled.
        bltbhold: u16,
        /// Blitter busy flag.
        pub busy: bool,
        /// Blit complete flag (for interrupt generation).
        pub done: bool,
    }
}

impl BlitterSnapshot {
    pub(crate) fn valid_state(&self, ram_len: usize, line_start: u64, lead: u32) -> bool {
        // A multi-line wait retains the index until the CPU resumes.
        // Entries for earlier lines are harmless, future writes are not.
        let end = line_start.saturating_add(u64::from(lead));
        if !self.spill_writes.is_empty()
            && (lead == 0
                || !self
                    .spill_writes
                    .is_sorted_by(|&(a, t, _), &(b, u, _)| (a, t) < (b, u))
                || self.spill_writes.iter().any(|&(address, clock, _)| {
                    address as usize >= ram_len.saturating_sub(1) || clock >= end
                }))
        {
            return false;
        }

        self.irq_delay <= IRQ_DELAY + 1
            && self.word_clocks <= 12
            && self.hblitsize <= 2048
            && self.vblitsize <= 32768
            && if self.busy {
                !self.done
                    && self.word_clocks != 0
                    && self.row < self.vblitsize
                    && self.column < self.hblitsize
            } else if self.pending_d.is_some() {
                self.done
                    && self.hblitsize != 0
                    && self.vblitsize != 0
                    && self.row == self.vblitsize
                    && self.column == 0
                    && (1..=4).contains(&self.word_clocks)
            } else {
                self.word_clocks == 0
            }
    }
}

impl Default for BlitterState {
    fn default() -> Self {
        Self::new()
    }
}

impl BlitterState {
    /// Create a new blitter in its initial (idle) state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            bltcon0: 0,
            bltcon1: 0,
            bltafwm: 0xFFFF,
            bltalwm: 0xFFFF,
            bltapt: 0,
            bltbpt: 0,
            bltcpt: 0,
            bltdpt: 0,
            bltamod: 0,
            bltbmod: 0,
            bltcmod: 0,
            bltdmod: 0,
            bltsize: 0,
            vblitsize: 0,
            hblitsize: 0,
            bltadat: 0,
            bltbdat: 0,
            bltcdat: 0,
            bltbold: 0,
            row: 0,
            column: 0,
            a_previous: 0,
            pending_d: None,
            spill_writes: Vec::new(),
            fill_carry: false,
            line_dot: false,
            word_clocks: 0,
            irq_delay: 0,
            zero: false,
            bltbhold: 0,
            busy: false,
            done: false,
        }
    }

    pub(crate) fn write_digest(&self, digest: &mut crate::digest::StateDigest) {
        digest.write_u16_slice(&[
            self.bltcon0,
            self.bltcon1,
            self.bltafwm,
            self.bltalwm,
            self.bltadat,
            self.bltbdat,
            self.bltcdat,
            self.bltbold,
            self.bltbhold,
            self.a_previous,
        ]);
        for modulo in [self.bltamod, self.bltbmod, self.bltcmod, self.bltdmod] {
            digest.write_bytes(&modulo.to_be_bytes());
        }
        for word in [
            self.bltapt,
            self.bltbpt,
            self.bltcpt,
            self.bltdpt,
            self.vblitsize,
            self.hblitsize,
            self.row,
            self.column,
        ] {
            digest.write_u32(word);
        }
        digest.write_bytes(&[
            self.word_clocks,
            self.irq_delay,
            u8::from(self.busy),
            u8::from(self.done),
            u8::from(self.zero),
            u8::from(self.fill_carry),
            u8::from(self.line_dot),
            u8::from(self.pending_d.is_some()),
        ]);
        if let Some((addr, value)) = self.pending_d {
            digest.write_u32(addr);
            digest.write_u16(value);
        }
        for &(address, clock, old) in &self.spill_writes {
            digest.write_u32(address);
            digest.write_u64(clock);
            digest.write_u16(old);
        }
    }

    pub(crate) fn index_spill(&mut self) {
        self.spill_writes.sort_unstable();
    }

    pub(crate) fn finish_spill(&mut self) {
        self.spill_writes.clear();
    }

    // The first subsequent write holds the value seen by this fetch,
    // even if the blitter visited the same destination several times.
    pub(crate) fn word_before_write(&self, address: u32, clock: u64) -> Option<u16> {
        let i = self
            .spill_writes
            .partition_point(|&(a, t, _)| (a, t) < (address, clock));
        let &(a, _, old) = self.spill_writes.get(i)?;
        (a == address).then_some(old)
    }

    // Projected slots run before index_spill. Writes are appended in bus-time
    // order, so find the first later write to this address in that log.
    fn projected_word_before_write(&self, address: u32, clock: u64) -> Option<u16> {
        let i = self.spill_writes.partition_point(|&(_, t, _)| t < clock);
        self.spill_writes[i..]
            .iter()
            .find(|&&(a, _, _)| a == address)
            .map(|&(_, _, old)| old)
    }

    fn write_destination(&mut self, ram: &mut [u8], addr: u32, value: u16, spill: Option<u64>) {
        let index = addr as usize % ram.len();
        if let Some(word) = ram[index..].first_chunk_mut::<2>() {
            if let Some(clock) = spill {
                let physical = u32::try_from(index).expect("chip RAM address");
                self.spill_writes
                    .push((physical, clock, u16::from_be_bytes(*word)));
            }
            *word = value.to_be_bytes();
        }
    }

    /// Returns `true` if the blitter is currently executing a blit.
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.busy
    }

    /// Called when `BLTSIZE` is written; initiates a blit operation.
    pub fn start_blit(&mut self) {
        if self.vblitsize == 0 && self.hblitsize == 0 {
            self.decode_legacy_size();
        }
        self.bltbold = 0;
        self.row = 0;
        self.column = 0;
        self.a_previous = 0;
        self.pending_d = None;
        self.fill_carry = self.bltcon1 & 4 != 0;
        self.line_dot = false;
        self.zero = true;
        self.word_clocks = self.word_cost();
        self.busy = true;
        self.done = false;
    }

    /// Decode and start a legacy `BLTSIZE` write.
    pub fn start_legacy_size_blit(&mut self, value: u16) {
        self.bltsize = value;
        self.decode_legacy_size();
        self.start_blit();
    }

    /// Decode the ECS/AGA vertical size register.
    pub fn set_vertical_size(&mut self, value: u16) {
        self.vblitsize = u32::from(value & 0x7FFF);
        if self.vblitsize == 0 {
            self.vblitsize = 0x8000;
        }
    }

    /// Decode and start an ECS/AGA horizontal size register write.
    pub fn start_horizontal_size_blit(&mut self, value: u16) {
        self.hblitsize = u32::from(value & 0x07FF);
        if self.vblitsize == 0 {
            self.vblitsize = 0x8000;
        }
        if self.hblitsize == 0 {
            self.hblitsize = 0x0800;
        }
        self.start_blit();
    }

    fn decode_legacy_size(&mut self) {
        self.vblitsize = u32::from(self.bltsize >> 6);
        self.hblitsize = u32::from(self.bltsize & 0x3F);
        if self.vblitsize == 0 {
            self.vblitsize = 1024;
        }
        if self.hblitsize == 0 {
            self.hblitsize = u32::from(MAX_WIDTH);
        }
    }

    /// Load the B data register and update the held shifted B value.
    pub fn load_bdat(&mut self, value: u16) {
        self.bltbdat = value;
        let shift = (self.bltcon1 >> 12) & 0xF;
        let desc = (self.bltcon1 & 0x02) != 0;
        self.bltbhold = shift_dma_pair(value, self.bltbold, shift, desc);
        self.bltbold = value;
    }

    pub(crate) fn line_mode(&self) -> bool {
        self.bltcon1 & 1 != 0
    }

    // FS-UAE 3.2.35 blitter.cpp blit_cycle_diagram. B requires a
    // separate slot, as do C and D together. Fill can add an idle slot.
    fn word_cost(&self) -> u8 {
        if self.line_mode() {
            return 8;
        }
        let b = self.bltcon0 & USE_B != 0;
        let c = self.bltcon0 & USE_C != 0;
        let d = self.bltcon0 & USE_D != 0;
        2 * (2 + u8::from(b) + u8::from(d && c || self.fill_idle()))
    }

    pub(crate) fn arm_dma(&mut self) {
        // The startup slots count down only while DMA is enabled.
        self.word_clocks += 4;
    }

    fn draw_line_dot(&self) -> bool {
        self.bltcon1 & 0x02 == 0 || !self.line_dot
    }

    // Match the A, B, C and pipelined D positions of blit_cycle_diagram.
    // The initial D slot and any trailing fill slot are idle.
    pub(crate) fn wants_bus(&self) -> bool {
        if !self.busy {
            return self.pending_d.is_some() && self.word_clocks <= 2;
        }
        let cost = self.word_cost();
        if self.word_clocks > cost {
            return false;
        }
        let slot = (cost - self.word_clocks) / 2;
        if self.line_mode() {
            // FS-UAE decide_blitter_line: single-dot suppression leaves
            // the C read in place but releases the D write slot.
            return self.bltcon0 & USE_C != 0 && (slot == 1 || slot == 3 && self.draw_line_dot());
        }
        let b = self.bltcon0 & USE_B != 0;
        let c = self.bltcon0 & USE_C != 0;
        if slot == 0 {
            self.bltcon0 & USE_A != 0
        } else if b && slot == 1 || c && slot == 1 + u8::from(b) {
            true
        } else {
            self.pending_d.is_some() && slot == 1 + u8::from(b) + u8::from(c)
        }
    }

    // FS-UAE blit_cycle_diagram_fill. Only a D transfer without C
    // needs the extra fill phase, including in the final drain.
    fn fill_idle(&self) -> bool {
        self.bltcon1 & 0x18 != 0 && !self.line_mode() && self.bltcon0 & (USE_C | USE_D) == USE_D
    }

    // Idle phases in the main cycle diagram need a free DMA slot,
    // but do not prevent a CPU transfer. Only a non-fill drain
    // can retire its idle phase on a reserved slot (decide_blitter).
    pub(crate) fn needs_free_slot(&self) -> bool {
        self.busy || self.wants_bus() || self.pending_d.is_some() && self.fill_idle()
    }

    pub(crate) fn defer_slot(&mut self) {
        self.word_clocks += 2;
    }

    pub(crate) fn active(&self) -> bool {
        self.busy || self.pending_d.is_some() || self.irq_delay != 0
    }

    pub(crate) fn status(&self, control: u16) -> u16 {
        (control & crate::custom::DMA_CONTROL_MASK)
            | (u16::from(self.busy) << 14)
            | (u16::from(self.zero) << 13)
    }

    pub(crate) fn delayed_interrupt(&self) -> u16 {
        if (1..=crate::cia::PAULA_DELAY).contains(&self.irq_delay) {
            crate::custom::INT_BLIT
        } else {
            0
        }
    }

    pub(crate) fn advance_irq(&mut self, clocks: u32) -> u16 {
        let before = self.irq_delay;
        self.irq_delay = before.saturating_sub(u8::try_from(clocks).unwrap_or(u8::MAX));
        if before > crate::cia::PAULA_DELAY && self.irq_delay <= crate::cia::PAULA_DELAY {
            crate::custom::INT_BLIT
        } else {
            0
        }
    }

    /// Advance the active transfer. An interrupt already in flight is
    /// independent of the current DMA enable bits.
    pub(crate) fn advance(
        &mut self,
        ram: &mut [u8],
        enabled: bool,
        aga: bool,
        mut clocks: u32,
        spill: Option<u64>,
    ) -> u16 {
        let mut requests = self.advance_irq(clocks);
        if !enabled {
            return requests;
        }
        while self.busy && clocks >= u32::from(self.word_clocks) {
            clocks -= u32::from(self.word_clocks);
            self.step_word(ram, spill);
            if self.done {
                // FS-UAE blit_cycle_diagram_finald: BUSY drops before
                // the idle slot and the last destination write.
                if self.pending_d.is_some() {
                    self.word_clocks = 4;
                }
                // FS-UAE 3.2.35 blitter_interrupt runs on a CCK edge.
                // The stock AGA raster samples the end of the last DMA
                // slot one base clock earlier. Account for the edge before
                // consuming any clocks left over from this transfer.
                self.irq_delay = IRQ_DELAY + u8::from(aga);
                requests |= self.advance_irq(clocks);
                break;
            }
            self.word_clocks = self.word_cost();
        }
        if !self.busy && self.pending_d.is_some() && clocks >= u32::from(self.word_clocks) {
            self.flush_destination(ram, spill);
            self.word_clocks = 0;
        } else if self.busy || self.pending_d.is_some() {
            self.word_clocks -= u8::try_from(clocks).expect("partial word");
        }
        requests
    }

    /// Run an armed standalone device to completion without a machine clock.
    pub fn execute_blit(&mut self, chip_ram: &mut [u8]) {
        while self.busy {
            self.step_word(chip_ram, None);
        }
        self.flush_destination(chip_ram, None);
        self.word_clocks = 0;
    }

    fn step_word(&mut self, chip_ram: &mut [u8], spill: Option<u64>) {
        if self.line_mode() {
            self.line_pixel(chip_ram, spill);
            self.row += 1;
        } else {
            self.area_word(chip_ram, spill);
        }
        if self.row >= self.vblitsize {
            self.busy = false;
            self.done = true;
            self.word_clocks = 0;
        }
    }

    fn flush_destination(&mut self, ram: &mut [u8], spill: Option<u64>) {
        if let Some((addr, value)) = self.pending_d.take() {
            self.write_destination(ram, addr, value, spill);
        }
    }

    /// Execute a line-draw blit (BLTCON1 bit 0 = LINE).
    ///
    /// Implements the Amiga blitter Bresenham line algorithm using the
    /// hardware register conventions from the HRM.
    #[allow(
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        clippy::similar_names
    )]
    fn line_pixel(&mut self, chip_ram: &mut [u8], spill: Option<u64>) {
        let vblitsize = self.vblitsize;
        let hblitsize = self.hblitsize;
        if vblitsize == 0 || hblitsize < 2 {
            return;
        }
        let minterm = (self.bltcon0 & 0xFF) as u8;

        let draw_pixel = self.draw_line_dot();
        self.line_dot = true;
        let current_addr = self.bltcpt;
        let negative = (self.bltcon1 & 0x40) != 0;

        if self.bltcon0 & USE_A != 0 {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                let apt = self.bltapt as i16;
                let new_apt = if negative {
                    apt.wrapping_add(self.bltbmod)
                } else {
                    apt.wrapping_add(self.bltamod)
                };
                self.bltapt = u32::from(new_apt as u16);
            }
        }

        // In line mode the D channel enable bit is ignored; C must be enabled.
        if draw_pixel && (self.bltcon0 & USE_C) != 0 {
            let ashift = (self.bltcon0 >> 12) & 0xF;
            let a = (self.bltadat & self.bltafwm) >> ashift;
            let bshift = (self.bltcon1 >> 12) & 0xF;
            let blineb =
                (self.bltbdat >> bshift) | (self.bltbdat << (16u16.wrapping_sub(bshift) & 15));
            let b: u16 = if blineb & 1 != 0 { 0xFFFF } else { 0 };
            let c = if self.bltcon0 & USE_C != 0 {
                read_word(chip_ram, current_addr)
            } else {
                self.bltcdat
            };
            let result = apply_minterm(a, b, c, minterm);
            let dest_addr = if self.row == 0 {
                self.bltdpt
            } else {
                current_addr
            };
            self.zero &= result == 0;
            self.write_destination(chip_ram, dest_addr, result, spill);
        }

        let sud = (self.bltcon1 & 0x10) != 0;
        let sul = (self.bltcon1 & 0x08) != 0;
        let aul = (self.bltcon1 & 0x04) != 0;

        if !negative {
            if sud {
                if sul {
                    self.line_decy();
                } else {
                    self.line_incy();
                }
                self.line_dot = false;
            } else if sul {
                self.line_decx();
            } else {
                self.line_incx();
            }
        }

        if sud {
            if aul {
                self.line_decx();
            } else {
                self.line_incx();
            }
        } else {
            if aul {
                self.line_decy();
            } else {
                self.line_incy();
            }
            self.line_dot = false;
        }

        if (self.bltapt & 0x8000) != 0 {
            self.bltcon1 |= 0x40;
        } else {
            self.bltcon1 &= !0x40;
        }

        let mut bs = (self.bltcon1 >> 12) & 0xF;
        bs = bs.wrapping_sub(1) & 15;
        self.bltcon1 = (self.bltcon1 & 0x0FFF) | (bs << 12);

        self.bltdpt = self.bltcpt;
    }

    fn line_incx(&mut self) {
        let ashift = (self.bltcon0 >> 12) & 0xF;
        if ashift == 15 {
            self.bltcpt = self.bltcpt.wrapping_add(2);
        }
        let new_shift = (ashift + 1) & 15;
        self.bltcon0 = (self.bltcon0 & 0x0FFF) | (new_shift << 12);
    }

    fn line_decx(&mut self) {
        let ashift = (self.bltcon0 >> 12) & 0xF;
        if ashift == 0 {
            self.bltcpt = self.bltcpt.wrapping_sub(2);
        }
        let new_shift = ashift.wrapping_sub(1) & 15;
        self.bltcon0 = (self.bltcon0 & 0x0FFF) | (new_shift << 12);
    }

    fn line_incy(&mut self) {
        self.bltcpt = add_modulo(self.bltcpt, self.bltcmod);
    }

    fn line_decy(&mut self) {
        self.bltcpt = sub_modulo(self.bltcpt, self.bltcmod);
    }

    fn area_word(&mut self, chip_ram: &mut [u8], spill: Option<u64>) {
        let desc = self.bltcon1 & 2 != 0;
        let a = self.masked_a(chip_ram, self.column);
        let shifted = shift_dma_word(a, &mut self.a_previous, self.bltcon0 >> 12, desc);
        if self.bltcon0 & USE_B != 0 {
            self.bltbdat = read_word(chip_ram, self.bltbpt);
            self.bltbhold =
                shift_dma_word(self.bltbdat, &mut self.bltbold, self.bltcon1 >> 12, desc);
        }
        let c = self.area_c(chip_ram, desc);
        // This word's source reads precede the previous destination write.
        self.flush_destination(chip_ram, spill);
        let mut result = apply_minterm(shifted, self.bltbhold, c, self.bltcon0.to_le_bytes()[0]);
        if self.bltcon1 & 0x18 != 0 {
            result = fill_word(result, self.bltcon1 & 8 != 0, &mut self.fill_carry);
        }
        self.zero &= result == 0;
        if self.bltcon0 & USE_D != 0 {
            self.pending_d = Some((self.bltdpt, result));
        }
        self.step_channels(if desc { 2_u32.wrapping_neg() } else { 2 });
        self.column += 1;
        if self.column >= self.hblitsize {
            self.apply_row_modulos(desc);
            self.column = 0;
            self.row += 1;
            self.fill_carry = self.bltcon1 & 4 != 0;
        }
    }

    fn masked_a(&mut self, chip_ram: &[u8], col: u32) -> u16 {
        if self.bltcon0 & USE_A != 0 {
            self.bltadat = read_word(chip_ram, self.bltapt);
        }
        let mask = match (col == 0, col == self.hblitsize - 1) {
            (true, true) => self.bltafwm & self.bltalwm,
            (true, false) => self.bltafwm,
            (false, true) => self.bltalwm,
            (false, false) => 0xFFFF,
        };
        self.bltadat & mask
    }

    fn area_c(&mut self, chip_ram: &[u8], desc: bool) -> u16 {
        if self.bltcon0 & USE_C != 0 {
            self.bltcdat = read_word(chip_ram, self.bltcpt);
            if desc {
                self.bltbdat = self.bltcdat;
            }
        }
        self.bltcdat
    }

    fn step_channels(&mut self, step: u32) {
        if self.bltcon0 & USE_A != 0 {
            self.bltapt = self.bltapt.wrapping_add(step);
        }
        if self.bltcon0 & USE_B != 0 {
            self.bltbpt = self.bltbpt.wrapping_add(step);
        }
        if self.bltcon0 & USE_C != 0 {
            self.bltcpt = self.bltcpt.wrapping_add(step);
        }
        if self.bltcon0 & USE_D != 0 {
            self.bltdpt = self.bltdpt.wrapping_add(step);
        }
    }

    fn apply_row_modulos(&mut self, desc: bool) {
        if self.bltcon0 & USE_A != 0 {
            self.bltapt = apply_area_modulo(self.bltapt, self.bltamod, desc);
        }
        if self.bltcon0 & USE_B != 0 {
            self.bltbpt = apply_area_modulo(self.bltbpt, self.bltbmod, desc);
        }
        if self.bltcon0 & USE_C != 0 {
            self.bltcpt = apply_area_modulo(self.bltcpt, self.bltcmod, desc);
        }
        if self.bltcon0 & USE_D != 0 {
            self.bltdpt = apply_area_modulo(self.bltdpt, self.bltdmod, desc);
        }
    }
}

/// Time-aware read access to chip RAM while the raster catches up with a
/// blitter that already changed the shared byte slice.
pub(crate) struct ChipRamRead<'a> {
    ram: &'a [u8],
    blitter: &'a BlitterState,
    projected: bool,
}

impl<'a> ChipRamRead<'a> {
    pub(crate) const fn new(ram: &'a [u8], blitter: &'a BlitterState) -> Self {
        Self {
            ram,
            blitter,
            projected: false,
        }
    }

    /// Read view used while the bus arbiter predicts slots before sorting writes.
    pub(crate) const fn projected(ram: &'a [u8], blitter: &'a BlitterState) -> Self {
        Self {
            ram,
            blitter,
            projected: true,
        }
    }

    /// Return the historical word only when a later blitter write replaced it.
    pub(crate) fn word_before_write(&self, address: u32, clock: u64) -> Option<u16> {
        if self.blitter.spill_writes.is_empty() {
            return None;
        }
        if self.projected {
            self.blitter.projected_word_before_write(address, clock)
        } else {
            self.blitter.word_before_write(address, clock)
        }
    }

    /// Read the word the DMA device observed at this bus time.
    pub(crate) fn read_word(&self, address: u32, clock: u64) -> u16 {
        if self.ram.is_empty() {
            return 0;
        }
        let offset = address as usize % self.ram.len();
        let Some(word) = self.ram[offset..].first_chunk::<2>() else {
            return 0;
        };
        let physical = u32::try_from(offset).expect("wrapped address fits the DMA pointer");
        if let Some(previous) = self.word_before_write(physical, clock) {
            return previous;
        }
        u16::from_be_bytes(*word)
    }
}

/// Process edges from least significant bit to most significant bit.
/// Inclusive fill keeps both boundary pixels, even as the carry turns off.
fn fill_word(source: u16, inclusive: bool, carry: &mut bool) -> u16 {
    let mut filled = 0;
    for bit in 0..16 {
        let mask = 1 << bit;
        let edge = source & mask != 0;
        *carry ^= edge;
        if *carry || (inclusive && edge) {
            filled |= mask;
        }
    }
    filled
}

/// Compute the minterm logic function for all 256 possible minterms.
///
/// For each bit position, the minterm byte selects which combination of
/// A, B, C inputs produces a 1 in the output.
#[must_use]
pub const fn apply_minterm(a: u16, b: u16, c: u16, minterm: u8) -> u16 {
    let mut result: u16 = 0;
    if minterm & 0x01 != 0 {
        result |= !a & !b & !c;
    }
    if minterm & 0x02 != 0 {
        result |= !a & !b & c;
    }
    if minterm & 0x04 != 0 {
        result |= !a & b & !c;
    }
    if minterm & 0x08 != 0 {
        result |= !a & b & c;
    }
    if minterm & 0x10 != 0 {
        result |= a & !b & !c;
    }
    if minterm & 0x20 != 0 {
        result |= a & !b & c;
    }
    if minterm & 0x40 != 0 {
        result |= a & b & !c;
    }
    if minterm & 0x80 != 0 {
        result |= a & b & c;
    }
    result
}

/// Read a big-endian word from chip RAM at the given address.
const fn read_word(chip_ram: &[u8], addr: u32) -> u16 {
    let idx = (addr as usize) % chip_ram.len();
    if idx + 1 < chip_ram.len() {
        u16::from_be_bytes([chip_ram[idx], chip_ram[idx + 1]])
    } else {
        0
    }
}

/// Add a signed modulo to a pointer using wrapping arithmetic.
const fn add_modulo(ptr: u32, modulo: i16) -> u32 {
    if modulo >= 0 {
        ptr.wrapping_add(modulo.unsigned_abs() as u32)
    } else {
        ptr.wrapping_sub(modulo.unsigned_abs() as u32)
    }
}

/// Subtract a signed modulo from a pointer using wrapping arithmetic.
const fn sub_modulo(ptr: u32, modulo: i16) -> u32 {
    if modulo >= 0 {
        ptr.wrapping_sub(modulo.unsigned_abs() as u32)
    } else {
        ptr.wrapping_add(modulo.unsigned_abs() as u32)
    }
}

/// Apply an area-blit row modulo in the active pointer direction.
const fn apply_area_modulo(ptr: u32, modulo: i16, desc: bool) -> u32 {
    if desc {
        sub_modulo(ptr, modulo)
    } else {
        add_modulo(ptr, modulo)
    }
}

/// Shift a DMA source word through the blitter's 32-bit shift pipeline.
fn shift_dma_word(value: u16, previous: &mut u16, shift: u16, desc: bool) -> u16 {
    let shifted = shift_dma_pair(value, *previous, shift, desc);
    *previous = value;
    shifted
}

/// Shift a source word with an explicit previous pipeline word.
fn shift_dma_pair(value: u16, previous: u16, shift: u16, desc: bool) -> u16 {
    let shifted = if shift == 0 {
        u32::from(value)
    } else if desc {
        (((u32::from(value) << 16) | u32::from(previous)) >> (16 - shift)) & 0xFFFF
    } else {
        (((u32::from(previous) << 16) | u32::from(value)) >> shift) & 0xFFFF
    };
    u16::try_from(shifted).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spill_lookup_follows_repeated_and_wrapped_destinations() {
        let mut blit = BlitterState::new();
        let mut ram = [0; 8];
        blit.write_destination(&mut ram, 6, 1, Some(500));
        blit.write_destination(&mut ram, 2, 2, Some(600));
        blit.write_destination(&mut ram, 14, 3, Some(1000));
        // Projection sees writes in time order (6, 2, 6), catch-up in
        // address order (2, 6, 6). Both must see the same bus values.
        let check = |view: ChipRamRead<'_>| {
            assert_eq!(view.read_word(2, 480), 0);
            assert_eq!(view.read_word(2, 610), 2);
            assert_eq!(view.read_word(14, 480), 0);
            assert_eq!(view.read_word(14, 700), 1);
            assert_eq!(view.read_word(14, 1010), 3);
        };
        check(ChipRamRead::projected(&ram, &blit));
        blit.index_spill();
        check(ChipRamRead::new(&ram, &blit));
        assert_eq!(blit.word_before_write(6, 480), Some(0));
        assert_eq!(blit.word_before_write(6, 700), Some(1));
        assert_eq!(blit.word_before_write(6, 1010), None);
        assert_eq!(blit.word_before_write(2, 610), None);
        assert_eq!(blit.word_before_write(4, 480), None);
        assert_eq!(read_word(&ram, 6), 3);
    }

    #[test]
    fn minterm_f0_copies_a() {
        assert_eq!(apply_minterm(0xAAAA, 0x5555, 0xFF00, 0xF0), 0xAAAA);
        assert_eq!(apply_minterm(0x1234, 0x0000, 0xFFFF, 0xF0), 0x1234);
    }

    #[test]
    fn minterm_ca_cookie_cut() {
        // 0xCA = A ? B : C
        let a: u16 = 0xFF00;
        let b: u16 = 0x1234;
        let c: u16 = 0x5678;
        // Where A=1, take B; where A=0, take C
        let expected = (a & b) | (!a & c);
        assert_eq!(apply_minterm(a, b, c, 0xCA), expected);
    }

    // FS-UAE 3.2.35 decide_blitter and blit_cycle_diagram_fill.
    #[test]
    fn final_fill_idle_needs_a_free_slot_only_without_c() {
        for (channels, fill, blocked) in [
            (USE_D, 0, false),
            (USE_D, 0x08, true),
            (USE_D, 0x10, true),
            (USE_C | USE_D, 0x10, false),
        ] {
            let mut blit = BlitterState::new();
            blit.bltcon0 = channels;
            blit.bltcon1 = fill;
            blit.start_legacy_size_blit(0x41);
            blit.advance(&mut [0; 8], true, false, u32::from(blit.word_cost()), None);
            assert!(!blit.busy);
            assert!(blit.pending_d.is_some());
            assert!(!blit.wants_bus());
            assert_eq!(blit.needs_free_slot(), blocked);
        }
    }

    #[test]
    fn area_fill_carries_across_words_and_restarts_each_row() {
        // Regression values from Rumiga 28b4921, before the two area loops
        // were combined. The first row leaves carry set in both fill modes.
        for (control, expected) in [
            (0, [0x00, 0x10, 0, 0, 0, 0x12, 0, 0]),
            (0x08, [0xff, 0xf0, 0xff, 0xff, 0, 0x1e, 0, 0]),
            (0x10, [0xff, 0xf0, 0xff, 0xff, 0, 0x0e, 0, 0]),
            (0x14, [0x00, 0x0f, 0, 0, 0xff, 0xf1, 0xff, 0xff]),
        ] {
            let mut ram = [0; 32];
            ram[1] = 0x10;
            ram[5] = 0x12;
            let mut blit = BlitterState::new();
            blit.bltcon0 = USE_A | USE_D | 0xf0;
            blit.bltcon1 = control;
            blit.bltdpt = 16;
            blit.bltsize = (2 << 6) | 2;
            blit.start_blit();
            blit.execute_blit(&mut ram);
            assert_eq!(ram[16..24], expected, "BLTCON1 {control:#x}");
            assert_eq!((blit.bltapt, blit.bltdpt), (8, 24));
        }
    }

    #[test]
    fn simple_a_to_d_copy() {
        let mut chip_ram = vec![0u8; 256];
        // Source at offset 0: two words
        chip_ram[0] = 0xDE;
        chip_ram[1] = 0xAD;
        chip_ram[2] = 0xBE;
        chip_ram[3] = 0xEF;

        let mut blitter = BlitterState::new();
        blitter.bltcon0 = USE_A | USE_D | 0xF0; // A enabled, D enabled, minterm=copy A
        blitter.bltapt = 0;
        blitter.bltdpt = 128;
        // 1 row, 2 words wide
        blitter.bltsize = (1 << 6) | 2;
        blitter.start_blit();
        blitter.execute_blit(&mut chip_ram);

        assert_eq!(chip_ram[128], 0xDE);
        assert_eq!(chip_ram[129], 0xAD);
        assert_eq!(chip_ram[130], 0xBE);
        assert_eq!(chip_ram[131], 0xEF);
    }

    #[test]
    fn busy_done_flags_transition() {
        let mut chip_ram = vec![0u8; 64];
        let mut blitter = BlitterState::new();
        blitter.bltcon0 = USE_D | 0xF0;
        blitter.bltsize = (1 << 6) | 1;

        assert!(!blitter.is_busy());
        assert!(!blitter.done);

        blitter.start_blit();
        assert!(blitter.is_busy());
        assert!(!blitter.done);

        blitter.execute_blit(&mut chip_ram);
        assert!(!blitter.is_busy());
        assert!(blitter.done);
    }

    #[test]
    fn legacy_zero_bltsize_decodes_hardware_maxima() {
        let mut blitter = BlitterState::new();

        blitter.start_legacy_size_blit(0);

        assert_eq!(blitter.vblitsize, 1024);
        assert_eq!(blitter.hblitsize, u32::from(MAX_WIDTH));
    }

    #[test]
    fn ecs_aga_size_registers_decode_extended_maxima() {
        let mut blitter = BlitterState::new();

        blitter.set_vertical_size(0);
        blitter.start_horizontal_size_blit(0);

        assert_eq!(blitter.vblitsize, 0x8000);
        assert_eq!(blitter.hblitsize, 0x0800);
    }

    #[test]
    fn first_last_word_masks_applied() {
        let mut chip_ram = vec![0u8; 256];
        // Source: 3 words of 0xFFFF
        for byte in chip_ram.iter_mut().take(6) {
            *byte = 0xFF;
        }

        let mut blitter = BlitterState::new();
        blitter.bltcon0 = USE_A | USE_D | 0xF0;
        blitter.bltafwm = 0x0FFF; // mask out top nibble of first word
        blitter.bltalwm = 0xFFF0; // mask out bottom nibble of last word
        blitter.bltapt = 0;
        blitter.bltdpt = 128;
        // 1 row, 3 words wide
        blitter.bltsize = (1 << 6) | 3;
        blitter.start_blit();
        blitter.execute_blit(&mut chip_ram);

        // First word: 0xFFFF & 0x0FFF = 0x0FFF
        assert_eq!(chip_ram[128], 0x0F);
        assert_eq!(chip_ram[129], 0xFF);
        // Middle word: no mask = 0xFFFF
        assert_eq!(chip_ram[130], 0xFF);
        assert_eq!(chip_ram[131], 0xFF);
        // Last word: 0xFFFF & 0xFFF0 = 0xFFF0
        assert_eq!(chip_ram[132], 0xFF);
        assert_eq!(chip_ram[133], 0xF0);
    }

    #[test]
    fn area_shift_pipelines_bits_from_previous_word() {
        let mut chip_ram = vec![0u8; 256];
        chip_ram[0..2].copy_from_slice(&0x1234_u16.to_be_bytes());
        chip_ram[2..4].copy_from_slice(&0x5678_u16.to_be_bytes());

        let mut blitter = BlitterState::new();
        blitter.bltcon0 = (4 << 12) | USE_A | USE_D | 0xF0;
        blitter.bltapt = 0;
        blitter.bltdpt = 128;
        blitter.bltsize = (1 << 6) | 2;
        blitter.start_blit();
        blitter.execute_blit(&mut chip_ram);

        assert_eq!(read_word(&chip_ram, 128), 0x0123);
        assert_eq!(read_word(&chip_ram, 130), 0x4567);
    }

    #[test]
    fn descending_area_blit_subtracts_modulo_between_rows() {
        let mut chip_ram = vec![0u8; 256];
        chip_ram[0..2].copy_from_slice(&0xAAAA_u16.to_be_bytes());
        chip_ram[4..6].copy_from_slice(&0xBBBB_u16.to_be_bytes());

        let mut blitter = BlitterState::new();
        blitter.bltcon0 = USE_A | USE_D | 0xF0;
        blitter.bltcon1 = 0x0002;
        blitter.bltapt = 4;
        blitter.bltdpt = 36;
        blitter.bltamod = 2;
        blitter.bltdmod = 2;
        blitter.bltsize = (2 << 6) | 1;
        blitter.start_blit();
        blitter.execute_blit(&mut chip_ram);

        assert_eq!(read_word(&chip_ram, 32), 0xAAAA);
        assert_eq!(read_word(&chip_ram, 36), 0xBBBB);
    }

    #[test]
    fn line_mode_draws_steep_positive_slope() {
        assert_blitter_line_matches_bresenham((3, 1), (8, 12));
    }

    #[test]
    fn line_mode_draws_shallow_negative_slope() {
        assert_blitter_line_matches_bresenham((2, 12), (18, 4));
    }

    fn assert_blitter_line_matches_bresenham(start: (u16, u16), end: (u16, u16)) {
        const WIDTH: u16 = 32;
        const HEIGHT: u16 = 16;
        const ROW_BYTES: u16 = WIDTH / 8;

        let mut chip_ram = vec![0u8; usize::from(ROW_BYTES * HEIGHT)];
        let mut blitter = configured_line_blitter(start, end, ROW_BYTES);
        blitter.start_blit();
        blitter.execute_blit(&mut chip_ram);

        let expected = bresenham_points(start, end);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let expected_set = expected.contains(&(x, y));
                assert_eq!(
                    pixel_is_set(&chip_ram, ROW_BYTES, x, y),
                    expected_set,
                    "pixel ({x},{y}) mismatch for line {start:?}->{end:?}"
                );
            }
        }
    }

    #[allow(clippy::cast_possible_wrap)]
    fn configured_line_blitter(start: (u16, u16), end: (u16, u16), row_bytes: u16) -> BlitterState {
        let (x1, y1) = start;
        let (x2, y2) = end;
        let dx = x1.abs_diff(x2);
        let dy = y1.abs_diff(y2);
        let dmax = dx.max(dy);
        let dmin = dx.min(dy);
        let initial_error = 4 * i16::try_from(dmin).unwrap() - 2 * i16::try_from(dmax).unwrap();

        let mut octant = 0u16;
        if (dx >= dy && x1 >= x2) || (dx < dy && y1 >= y2) {
            octant |= 0x04;
        }
        if (dx >= dy && y1 >= y2) || (dx < dy && x1 >= x2) {
            octant |= 0x08;
        }
        if dx >= dy {
            octant |= 0x10;
        }

        let start_addr = u32::from(y1 * row_bytes + (x1 / 16) * 2);
        let start_bit = x1 & 0x0F;
        let mut blitter = BlitterState::new();
        blitter.bltcon0 = (start_bit << 12) | USE_A | USE_C | USE_D | 0xCA;
        blitter.bltcon1 = (start_bit << 12) | octant | 0x01;
        if initial_error < 0 {
            blitter.bltcon1 |= 0x40;
        }
        blitter.bltafwm = 0xFFFF;
        blitter.bltalwm = 0xFFFF;
        blitter.bltadat = 0x8000;
        blitter.bltbdat = 0xFFFF;
        blitter.bltamod = 4 * (i16::try_from(dmin).unwrap() - i16::try_from(dmax).unwrap());
        blitter.bltbmod = 4 * i16::try_from(dmin).unwrap();
        blitter.bltcmod = i16::try_from(row_bytes).unwrap();
        blitter.bltdmod = i16::try_from(row_bytes).unwrap();
        blitter.bltapt = u32::from(u16::from_be_bytes(initial_error.to_be_bytes()));
        blitter.bltcpt = start_addr;
        blitter.bltdpt = start_addr;
        blitter.bltsize = ((dmax + 1) << 6) | 2;
        blitter
    }

    fn bresenham_points(start: (u16, u16), end: (u16, u16)) -> Vec<(u16, u16)> {
        let (mut x0, mut y0) = (i32::from(start.0), i32::from(start.1));
        let (x1, y1) = (i32::from(end.0), i32::from(end.1));
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut points = Vec::new();

        loop {
            points.push((u16::try_from(x0).unwrap(), u16::try_from(y0).unwrap()));
            if x0 == x1 && y0 == y1 {
                return points;
            }
            let err2 = 2 * err;
            if err2 >= dy {
                err += dy;
                x0 += sx;
            }
            if err2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    fn pixel_is_set(chip_ram: &[u8], row_bytes: u16, x: u16, y: u16) -> bool {
        let addr = usize::from(y * row_bytes + (x / 16) * 2);
        let word = u16::from_be_bytes([chip_ram[addr], chip_ram[addr + 1]]);
        let bit = 15 - (x & 0x0F);
        (word >> bit) & 1 != 0
    }
}
