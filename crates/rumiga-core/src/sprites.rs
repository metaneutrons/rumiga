// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Sprite DMA and rendering for the Amiga OCS chipset.

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::precedence,
    clippy::too_many_arguments
)]

use crate::{blitter::ChipRamRead, playfield::rgb888_to_rgb565};

/// Number of hardware sprites.
pub const NUM_SPRITES: usize = 8;

/// Width of each sprite in pixels.
pub const SPRITE_WIDTH: u32 = 16;

/// Keep the winning pair until the playfield priority is known. Attached
/// sprites use a four-bit color, so the palette index alone loses the pair.
#[derive(Clone, Copy, Default)]
pub(crate) struct SpritePixel {
    pub pair: u8,
    pub index: u8,
    pub odd_bank: bool,
    /// Every opaque sprite at this position, for the collision detector.
    pub channels: u8,
}

impl SpritePixel {
    pub(crate) const fn bank(odd: bool, bplcon4: u16) -> u16 {
        if odd {
            (bplcon4 & 15) << 4
        } else {
            bplcon4 & 0xf0
        }
    }

    // FS-UAE 3.2.35 drawing.cpp render_sprites. Channels arrive in
    // ascending channel order (sprite zero wins). A transparent channel
    // emits no pixel. Attached partners contribute two bits each.
    pub fn merge(&mut self, other: Self, attached: bool) {
        let channels = self.channels | other.channels;
        if other.index == 0 {
            // A superhires sample that only the collision detector sees.
        } else if self.index == 0 || other.pair < self.pair {
            *self = other;
        } else if attached && self.pair == other.pair {
            self.index |= other.index;
        }
        self.channels = channels;
    }
}

/// Convert sprite positions into the output raster before mixing pairs.
#[derive(Clone, Copy)]
pub(crate) struct SpriteRaster {
    left: usize,
    scale: usize,
    resolution: u16,
    aga: bool,
    slots: u16,
}

impl SpriteRaster {
    // FS-UAE 3.2.35 custom.cpp expand_sprres and SPRxCTLPOS.
    pub fn display(bplcon0: u16, bplcon3: u16, aga: bool, slots: u16) -> Self {
        let resolution = if aga {
            match (bplcon3 >> 6) & 3 {
                0 => u16::from(bplcon0 & 0x40 != 0),
                n => n - 1,
            }
        } else {
            0
        };
        Self {
            left: usize::from(crate::playfield::DISPLAY_LEFT_HPOS) * 2,
            scale: 2,
            resolution,
            aga,
            slots,
        }
    }

    fn start(self, sprite: &SpriteState, fmode: u16) -> usize {
        let fine = usize::from(self.aga && sprite.ctl & 0x10 != 0);
        let mut x = usize::from(SpriteEngine::hstart(sprite)) * self.scale + fine;
        // FS-UAE 3.2.35 decide_sprites: positions 2..=9 can also
        // trigger before horizontal blank. Test before DIW_DDF_OFFSET.
        if x < self.left && fmode & 0x8080 == 0 && (2 * self.scale..=9 * self.scale).contains(&x) {
            x += usize::from(self.slots) * 2 * self.scale;
        }
        x + usize::from(crate::playfield::DIW_DDF_OFFSET) * self.scale
    }
}

/// State of a single hardware sprite.
#[derive(Debug, Clone, Copy)]
pub struct SpriteState {
    /// Sprite data pointer (`SPRxPT`).
    pub pt: u32,
    /// `SPRxPOS` — vstart\[7:0\] in high byte, hstart\[8:1\] in low byte.
    pub pos: u16,
    /// `SPRxCTL` — vstop\[7:0\] in high byte; low byte contains hstart bit 0,
    /// vstop bit 8, vstart bit 8, and attach flag.
    pub ctl: u16,
    /// `SPRxDATA` — bitplane A.
    pub data_a: [u16; 4],
    /// `SPRxDATB` — bitplane B.
    pub data_b: [u16; 4],
    /// Sprite is armed (waiting for vstart match).
    pub armed: bool,
    /// Sprite is currently displaying.
    pub active: bool,
    /// DMA is enabled for this sprite.
    pub dma_enabled: bool,
}

impl SpriteState {
    /// Create a zeroed sprite state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            pt: 0,
            pos: 0,
            ctl: 0,
            data_a: [0; 4],
            data_b: [0; 4],
            armed: false,
            active: false,
            dma_enabled: false,
        }
    }
}

impl Default for SpriteState {
    fn default() -> Self {
        Self::new()
    }
}

/// Sprite rendering engine managing all 8 hardware sprites.
#[derive(Debug, Clone)]
pub struct SpriteEngine {
    /// Per-sprite state.
    pub sprites: [SpriteState; NUM_SPRITES],
}

/// One sprite DMA slot, shared by bus arbitration and the DMA reader.
#[derive(Clone, Copy)]
pub(crate) struct SpriteFetch {
    index: usize,
    second: bool,
    control: bool,
}

impl SpriteEngine {
    const FIRST_SLOT: u16 = 0x15;
    const LAST_SLOT: u16 = Self::FIRST_SLOT + 4 * (NUM_SPRITES as u16 - 1) + 2;

    pub(crate) fn overlaps_dma_window(start: u32, end: u32) -> bool {
        start < (u32::from(Self::LAST_SLOT) + 1) * 2 && end > u32::from(Self::FIRST_SLOT) * 2
    }

    pub(crate) fn write_pointer(&mut self, offset: u16, value: u16, timed: bool) {
        let reg = usize::from((offset - crate::custom::SPR0PTH) / 2);
        let sprite = &mut self.sprites[reg / 2];
        if reg.is_multiple_of(2) {
            sprite.pt = (sprite.pt & 0x0000_ffff) | (u32::from(value) << 16);
        } else {
            sprite.pt = (sprite.pt & 0xffff_0000) | u32::from(value & !1);
            // Only the untimed renderer uses PTL to trigger a control fetch.
            if !timed {
                sprite.armed = false;
                sprite.active = false;
            }
        }
    }

    pub(crate) fn vertical_blank(&mut self) {
        for sprite in &mut self.sprites {
            sprite.active = false;
            sprite.armed = false;
        }
    }

    // FS-UAE 3.2.35 custom.cpp do_sprites_1. Each channel has two
    // odd slots. The control pair takes priority over a start match.
    pub(crate) fn fetch_slot(
        &self,
        chips: &crate::chipset::CustomChipState,
        h: u16,
    ) -> Option<SpriteFetch> {
        if !(Self::FIRST_SLOT..=Self::LAST_SLOT).contains(&h)
            || h.is_multiple_of(2)
            || !chips.dmaen(crate::custom::DMA_SPRITE)
        {
            return None;
        }
        let first = chips.video_standard().first_visible_line() - 1;
        if chips.vpos < first || chips.last_field_line() {
            return None;
        }
        let phase = h - Self::FIRST_SLOT;
        let index = usize::from(phase / 4);
        let sprite = &self.sprites[index];
        let (start, stop) = Self::dma_window(sprite, chips.aga);
        let control = chips.vpos == first || chips.vpos == stop;
        (control || sprite.active || chips.vpos == start).then_some(SpriteFetch {
            index,
            second: phase & 2 != 0,
            control,
        })
    }

    // FS-UAE custom.cpp start_bpl_dma and do_sprites_1. DDFSTRT
    // closes sprite DMA even with BPU=0. The comparators keep running.
    pub(crate) fn dma_blocked(
        chips: &crate::chipset::CustomChipState,
        pf: &crate::playfield::PlayfieldState,
        h: u16,
    ) -> bool {
        let start = pf.ddfstrt & 0xfe;
        chips.aga && start >= 0x18 && h >= start && pf.dma_line(chips)
    }

    /// Fetch sprite DMA data from the chip RAM word visible at `clock`.
    pub(crate) fn clock_slot_at(
        &mut self,
        chips: &crate::chipset::CustomChipState,
        pf: &crate::playfield::PlayfieldState,
        h: u16,
        ram: &ChipRamRead<'_>,
        clock: u64,
    ) {
        let mut read_word = |address| ram.read_word(address as u32, clock);
        self.clock_slot_with_reader(chips, pf, h, &mut read_word);
    }

    fn clock_slot_with_reader(
        &mut self,
        chips: &crate::chipset::CustomChipState,
        pf: &crate::playfield::PlayfieldState,
        h: u16,
        read_word: &mut impl FnMut(usize) -> u16,
    ) {
        if let Some(fetch) = self.fetch_slot(chips, h) {
            if Self::dma_blocked(chips, pf, h) {
                self.sprites[fetch.index].active = !fetch.control;
            } else {
                self.fetch_timed_slot_with_reader(chips, fetch, read_word, pf.fmode);
            }
        }
    }

    // FS-UAE SPRxCTLPOS evaluates both the old and new vertical
    // comparators. A write before the DMA slot cannot erase a stop.
    pub(crate) fn write_register(
        &mut self,
        chips: &crate::chipset::CustomChipState,
        offset: u16,
        value: u16,
    ) {
        let reg = usize::from((offset - crate::custom::SPR0POS) / 2);
        let sprite = &mut self.sprites[reg / 4];
        let compare = |sprite: &mut SpriteState| {
            if chips.aga
                && chips.vpos >= chips.video_standard().first_visible_line() - 1
                && !chips.last_field_line()
            {
                let (start, stop) = Self::dma_window(sprite, chips.aga);
                if chips.vpos == stop {
                    sprite.active = false;
                } else if chips.vpos == start {
                    sprite.active = true;
                }
            }
        };
        match reg % 4 {
            0 | 1 => {
                compare(sprite);
                if reg.is_multiple_of(2) {
                    sprite.pos = value;
                } else {
                    sprite.ctl = value;
                }
                compare(sprite);
            }
            2 => sprite.data_a[0] = value,
            _ => sprite.data_b[0] = value,
        }
    }

    fn dma_window(sprite: &SpriteState, aga: bool) -> (u16, u16) {
        // AGA inherits the extra vertical comparator bits of ECS Agnus.
        let high = if aga { sprite.ctl } else { 0 };
        (
            Self::vstart(sprite) | ((high & 0x40) << 3),
            Self::vstop(sprite) | ((high & 0x20) << 4),
        )
    }

    #[cfg(test)]
    fn fetch_timed_slot(
        &mut self,
        chips: &crate::chipset::CustomChipState,
        fetch: SpriteFetch,
        ram: &[u8],
        fmode: u16,
    ) {
        let mut read_word = |address| Self::read_word(ram, address);
        self.fetch_timed_slot_with_reader(chips, fetch, &mut read_word, fmode);
    }

    fn fetch_timed_slot_with_reader(
        &mut self,
        chips: &crate::chipset::CustomChipState,
        fetch: SpriteFetch,
        read_word: &mut impl FnMut(usize) -> u16,
        fmode: u16,
    ) {
        self.fetch_dma_slot_with_reader(fetch, read_word, fmode);
        // FS-UAE do_sprites_1 calls sprstartstop after loading CTL.
        // VSTOP wins a tie. The VBLANK reload leaves DMA inactive.
        if fetch.control
            && fetch.second
            && chips.vpos != chips.video_standard().first_visible_line() - 1
        {
            let sprite = &mut self.sprites[fetch.index];
            let (start, stop) = Self::dma_window(sprite, chips.aga);
            sprite.active = start == chips.vpos && stop != chips.vpos;
        }
    }

    const fn words_per_slot(fmode: u16) -> usize {
        match (fmode >> 2) & 3 {
            3 => 4,
            0 => 1,
            _ => 2,
        }
    }

    // AGA transfers up to four words in a slot. POS and CTL latch only
    // the first word of each transfer, but the pointer skips the rest.
    fn fetch_dma_slot(&mut self, fetch: SpriteFetch, ram: &[u8], fmode: u16) {
        let mut read_word = |address| Self::read_word(ram, address);
        self.fetch_dma_slot_with_reader(fetch, &mut read_word, fmode);
    }

    fn fetch_dma_slot_with_reader(
        &mut self,
        fetch: SpriteFetch,
        read_word: &mut impl FnMut(usize) -> u16,
        fmode: u16,
    ) {
        let sprite = &mut self.sprites[fetch.index];
        let addr = sprite.pt as usize;
        let words = Self::words_per_slot(fmode);
        sprite.pt = sprite.pt.wrapping_add((2 * words) as u32);
        sprite.active = !fetch.control;
        if fetch.control {
            let value = read_word(addr);
            if fetch.second {
                sprite.ctl = value;
                sprite.armed = true;
            } else {
                sprite.pos = value;
            }
        } else {
            let data = if fetch.second {
                &mut sprite.data_b
            } else {
                &mut sprite.data_a
            };
            *data = [0; 4];
            for (i, word) in data[..words].iter_mut().enumerate() {
                *word = read_word(addr + 2 * i);
            }
        }
    }

    /// Create a new `SpriteEngine` with all sprites in their default state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sprites: [SpriteState::new(); NUM_SPRITES],
        }
    }

    /// Extract vertical start position from pos/ctl registers.
    ///
    /// Bit 8 comes from CTL bit 2, bits 7-0 from POS high byte.
    #[must_use]
    pub const fn vstart(sprite: &SpriteState) -> u16 {
        let low = sprite.pos >> 8;
        let high = if sprite.ctl & 0x04 != 0 { 1u16 } else { 0 };
        (high << 8) | low
    }

    /// Extract vertical stop position from ctl register.
    ///
    /// Bit 8 comes from CTL bit 1, bits 7-0 from CTL high byte.
    #[must_use]
    pub const fn vstop(sprite: &SpriteState) -> u16 {
        let low = sprite.ctl >> 8;
        let high = if sprite.ctl & 0x02 != 0 { 1u16 } else { 0 };
        (high << 8) | low
    }

    /// Extract horizontal start position from pos/ctl registers.
    ///
    /// Bits 8-1 from POS low byte, bit 0 from CTL bit 0.
    #[must_use]
    pub const fn hstart(sprite: &SpriteState) -> u16 {
        let high = (sprite.pos & 0xFF) << 1;
        let low = sprite.ctl & 0x01;
        high | low
    }

    /// Process the start of a scanline: activate or deactivate sprites based on `vpos`.
    pub fn begin_scanline(&mut self, vpos: u16) {
        for sprite in &mut self.sprites {
            if !sprite.dma_enabled {
                continue;
            }
            let vs = Self::vstart(sprite);
            let ve = Self::vstop(sprite);
            if vpos == vs {
                sprite.armed = true;
                sprite.active = true;
            } else if vpos == ve {
                sprite.active = false;
                sprite.armed = false;
            }
        }
    }

    /// Render a single sprite into the line buffer.
    ///
    /// `display_left_hpos` is the left edge of the visible raster used to
    /// convert sprite hardware coordinates to buffer pixel positions.
    ///
    /// Sprite pair N (sprites 2N, 2N+1) uses palette colors `16 + N*4` through
    /// `16 + N*4 + 3`. Color index 0 (both planes zero) is transparent and does
    /// not overwrite the buffer.
    pub fn render_into_line(
        &self,
        line_buffer: &mut [u16],
        color_aga: &[u32; 256],
        colors: &[u16; 32],
        sprite_idx: usize,
        display_left_hpos: u16,
        horizontal_scale: u16,
        bplcon4: u16,
        fmode: u16,
    ) {
        let raster = SpriteRaster {
            left: usize::from(display_left_hpos) * usize::from(horizontal_scale),
            scale: usize::from(horizontal_scale),
            resolution: 0,
            aga: false,
            slots: crate::events::LINE_CLOCKS,
        };
        self.visit_pixels(sprite_idx, raster, fmode, |x, pixel, _| {
            if let Some(dest) = line_buffer.get_mut(x) {
                let bank = SpritePixel::bank(pixel.odd_bank, bplcon4) as u8;
                let rgb = crate::playfield::palette_rgb(color_aga, colors, bank | pixel.index);
                *dest = rgb888_to_rgb565(rgb);
            }
        });
    }

    /// Sample sprite resolution at the horizontal start. Resolve
    /// bank and priority later, at each output pixel.
    pub(crate) fn overlay(
        &self,
        sprite_idx: usize,
        line: &crate::playfield::BitplaneLine,
        pf: &crate::playfield::PlayfieldState,
        aga: bool,
        pixels: &mut [SpritePixel],
    ) {
        let start = Self::hstart(&self.sprites[sprite_idx]);
        let h = if start < crate::playfield::DISPLAY_LEFT_HPOS {
            start + line.slots * 2
        } else {
            start
        };
        let mode = line.mixer_at(h, pf.mixer());
        let raster = SpriteRaster::display(mode.bplcon0, mode.bplcon3, aga, line.slots);
        self.visit_pixels(sprite_idx, raster, pf.fmode, |x, pixel, attached| {
            if let Some(dest) = pixels.get_mut(x) {
                dest.merge(pixel, attached);
            }
        });
    }

    // Leave palette lookup to the compositor. The same sprite can span
    // multiple CPU and Copper colour changes on one scanline.
    pub(crate) fn visit_pixels(
        &self,
        sprite_idx: usize,
        raster: SpriteRaster,
        fmode: u16,
        mut pixel: impl FnMut(usize, SpritePixel, bool),
    ) {
        let Some(sprite) = self.sprites.get(sprite_idx) else {
            return;
        };
        if !sprite.active {
            return;
        }

        let hstart = raster.start(sprite, fmode);
        let repeat = (raster.scale >> raster.resolution).max(1);
        let odd = !sprite_idx.is_multiple_of(2);
        let attached = self.sprites[sprite_idx | 1].ctl & 0x80 != 0;
        let pair = (sprite_idx / 2) as u8;
        let base = if attached { 0 } else { pair * 4 };

        let width = 16 * Self::words_per_slot(fmode);
        // FS-UAE 3.2.35 record_sprite_1 masks bit 1 when reducing
        // superhires sprites to hires. Transparent samples also advance x.
        let mut next = hstart;
        for pixel_idx in 0..width {
            let hidden = raster.resolution == 2 && pixel_idx & 2 != 0;
            let start = next;
            if !hidden {
                next += repeat;
            }
            let word_idx = pixel_idx / 16;
            let bit_in_word = 15 - (pixel_idx % 16);
            let a = (sprite.data_a[word_idx] >> bit_in_word) & 1;
            let b = (sprite.data_b[word_idx] >> bit_in_word) & 1;
            let idx = (b << 1) | a;
            if idx == 0 {
                continue;
            }
            // Lisa compares every superhires pixel, two per output pixel.
            if raster.resolution == 2
                && let Some(x) = (hstart + pixel_idx / 2).checked_sub(raster.left)
            {
                let sample = SpritePixel {
                    channels: 1 << sprite_idx,
                    ..SpritePixel::default()
                };
                pixel(x, sample, attached);
            }
            if hidden {
                continue;
            }
            let value = SpritePixel {
                pair,
                channels: u8::from(raster.resolution != 2) << sprite_idx,
                odd_bank: odd || attached,
                index: base + ((idx as u8) << if attached && odd { 2 } else { 0 }),
            };
            for x in start..start + repeat {
                if let Some(x) = x.checked_sub(raster.left) {
                    pixel(x, value, attached);
                }
            }
        }
    }

    /// Fetch the next two words from chip RAM at the sprite pointer and advance it.
    ///
    /// If the sprite is not yet active, the words are loaded into pos/ctl.
    /// Otherwise they are loaded into `data_a`/`data_b` based on `fmode` width.
    pub fn fetch_data(&mut self, sprite_idx: usize, chip_ram: &[u8], fmode: u16) {
        let Some(sprite) = self.sprites.get_mut(sprite_idx) else {
            return;
        };
        let control = !sprite.active;
        // The legacy line renderer reads a single pair of control words.
        let mode = if control { 0 } else { fmode };
        for second in [false, true] {
            self.fetch_dma_slot(
                SpriteFetch {
                    index: sprite_idx,
                    second,
                    control,
                },
                chip_ram,
                mode,
            );
        }
    }

    /// Read a big-endian u16 from a byte slice, returning 0 if out of bounds.
    const fn read_word(data: &[u8], addr: usize) -> u16 {
        let addr = addr % data.len();
        if addr + 1 < data.len() {
            ((data[addr] as u16) << 8) | data[addr + 1] as u16
        } else {
            0
        }
    }
}

impl Default for SpriteEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playfield::amiga_to_rgb565;

    const fn make_sprite(pos: u16, ctl: u16) -> SpriteState {
        SpriteState {
            pos,
            ctl,
            ..SpriteState::new()
        }
    }

    // FS-UAE 3.2.35 custom.cpp expands both vertical comparators
    // to ten bits on ECS Agnus and AGA. OCS ignores CTL bits 5 and 6.
    #[test]
    fn aga_sprite_dma_compares_the_high_vertical_bits() {
        let mut engine = SpriteEngine::new();
        let mut chips = crate::chipset::CustomChipState::default();
        chips.dmacon = 0x220;
        for (line, mask) in [(0x40, 0x20), (0x30, 0x40)] {
            chips.vpos = line;
            engine.sprites[0] = make_sprite(0x3000, 0x4000 | mask);
            for aga in [false, true] {
                chips.aga = aga;
                assert_eq!(engine.fetch_slot(&chips, 0x15).is_some(), !aga);
            }
        }
    }

    #[test]
    fn aga_copper_replacing_stop_before_sprite_slot_preserves_match() {
        let mut chips = crate::chipset::CustomChipState::default();
        chips.aga = true;
        chips.dmacon = 0x220;
        chips.vpos = 284;
        let mut engine = SpriteEngine::new();
        engine.sprites[0].active = true;
        engine.sprites[0].pos = 0x1300;
        engine.sprites[0].ctl = 0x1c06;
        engine.write_register(&chips, crate::custom::SPR0POS + 2, 0x2606);
        engine.write_register(&chips, crate::custom::SPR0POS, 0x1d00);
        assert!(engine.fetch_slot(&chips, 21).is_none());
        chips.vpos += 1;
        assert!(engine.fetch_slot(&chips, 21).is_some());
    }

    #[test]
    fn aga_control_reload_rechecks_start_and_stop_on_the_same_line() {
        let mut chips = crate::chipset::CustomChipState::default();
        chips.aga = true;
        chips.dmacon = 0x220;
        chips.vpos = 128;
        for (ctl, active) in [(0, true), (0x8000, false), (0x0040, false)] {
            let mut engine = SpriteEngine::new();
            engine.sprites[7].ctl = 0x8000;
            let mut ram = [0; 16];
            ram[0] = 128;
            ram[8..10].copy_from_slice(&u16::to_be_bytes(ctl));
            for h in [49, 51] {
                assert!(SpriteEngine::overlaps_dma_window(2 * h + 1, 2 * h + 2));
                let fetch = engine.fetch_slot(&chips, h as u16).unwrap();
                engine.fetch_timed_slot(&chips, fetch, &ram, 12);
            }
            assert_eq!(engine.sprites[7].active, active);
        }
    }

    #[test]
    fn fetch_reads_all_a_words_before_b_and_clears_unused_slots() {
        let mut engine = SpriteEngine::new();
        engine.sprites[0].active = true;
        let ram = [0, 1, 0, 2, 0, 3, 0, 4, 0, 5, 0, 6, 0, 7, 0, 8];
        for (fmode, a, b, next) in [
            (12, [1, 2, 3, 4], [5, 6, 7, 8], 16),
            (8, [1, 2, 0, 0], [3, 4, 0, 0], 8),
            (4, [1, 2, 0, 0], [3, 4, 0, 0], 8),
            (0, [1, 0, 0, 0], [2, 0, 0, 0], 4),
        ] {
            engine.sprites[0].pt = 0;
            engine.fetch_data(0, &ram, fmode);
            let sprite = engine.sprites[0];
            assert_eq!((sprite.data_a, sprite.data_b, sprite.pt), (a, b, next));
        }
    }

    #[test]
    fn a1200_sprite_control_and_data_have_the_same_dma_stride() {
        for (fmode, words) in [(0, 1), (4, 2), (8, 2), (12, 4)] {
            let mut engine = SpriteEngine::new();
            let ram: [u8; 32] = core::array::from_fn(|i| (i / 2 + 1) as u8 * (i % 2) as u8);
            for control in [true, false] {
                for second in [false, true] {
                    engine.fetch_dma_slot(
                        SpriteFetch {
                            index: 0,
                            second,
                            control,
                        },
                        &ram,
                        fmode,
                    );
                }
            }
            let s = &engine.sprites[0];
            assert_eq!((s.pos, s.ctl), (1, 1 + words));
            assert_eq!((s.data_a[0], s.data_b[0]), (1 + 2 * words, 1 + 3 * words));
            assert_eq!(s.data_b[usize::from(words) - 1], 4 * words);
            assert_eq!(s.pt, 8 * u32::from(words));
        }
    }

    #[test]
    fn vstart_extraction() {
        // vstart = 0x2C (pos high byte), bit 8 clear
        let s = make_sprite(0x2C00, 0x0000);
        assert_eq!(SpriteEngine::vstart(&s), 0x2C);

        // vstart bit 8 set (ctl bit 2)
        let s = make_sprite(0x2C00, 0x0004);
        assert_eq!(SpriteEngine::vstart(&s), 0x12C);
    }

    #[test]
    fn vstop_extraction() {
        // vstop = 0x3C (ctl high byte), bit 8 clear
        let s = make_sprite(0x0000, 0x3C00);
        assert_eq!(SpriteEngine::vstop(&s), 0x3C);

        // vstop bit 8 set (ctl bit 1)
        let s = make_sprite(0x0000, 0x3C02);
        assert_eq!(SpriteEngine::vstop(&s), 0x13C);
    }

    #[test]
    fn hstart_extraction() {
        // hstart[8:1] = 0x40 from pos low byte, bit 0 clear
        let s = make_sprite(0x0040, 0x0000);
        assert_eq!(SpriteEngine::hstart(&s), 0x80);

        // hstart bit 0 set (ctl bit 0)
        let s = make_sprite(0x0040, 0x0001);
        assert_eq!(SpriteEngine::hstart(&s), 0x81);
    }

    // FS-UAE 3.2.35 drawing.cpp draw_sprites_1. The first failing
    // sprite edges in the PAL replays are at hardware x=418 and 180.
    #[test]
    fn sprite_pixels_share_the_playfield_output_phase() {
        let mut engine = SpriteEngine::new();
        let mut colors = [0; 32];
        colors[17] = 0xfff;
        for (hstart, x) in [(418, 654), (180, 178)] {
            engine.sprites[0].active = true;
            engine.sprites[0].pos = hstart / 2;
            engine.sprites[0].data_a[0] = 0x8000;
            let mut row = [0; crate::playfield::DISPLAY_WIDTH as usize];
            engine.render_into_line(
                &mut row,
                &[0; 256],
                &colors,
                0,
                crate::playfield::DISPLAY_LEFT_HPOS,
                2,
                0x0011,
                0,
            );
            assert_eq!(row.iter().position(|&p| p != 0), Some(x));
            assert_eq!(&row[x..x + 3], &[0xffff, 0xffff, 0]);
        }
    }

    #[test]
    fn render_at_correct_position() {
        let mut engine = SpriteEngine::new();
        engine.sprites[0].active = true;
        engine.sprites[0].pos = 0x0020; // hstart[8:1] = 0x20 -> hstart = 0x40
        engine.sprites[0].ctl = 0x0000;
        engine.sprites[0].data_a[0] = 0x8000; // only leftmost pixel, plane A
        engine.sprites[0].data_b[0] = 0x0000;

        let mut colors = [0u16; 32];
        colors[17] = 0x0F00; // pair 0, index 1 — red

        let color_aga = [0u32; 256];
        let mut buf = [0u16; 256];
        engine.render_into_line(&mut buf, &color_aga, &colors, 0, 0, 1, 0x0011, 0);

        assert_eq!(buf[0x41], amiga_to_rgb565(0x0F00));
        assert_eq!(buf[0x40], 0);
        assert_eq!(buf[0x42], 0);
    }

    #[test]
    fn transparent_pixels_dont_overwrite() {
        let mut engine = SpriteEngine::new();
        engine.sprites[0].active = true;
        engine.sprites[0].pos = 0x0010; // hstart = 0x20
        engine.sprites[0].ctl = 0x0000;
        engine.sprites[0].data_a[0] = 0x0000; // all transparent
        engine.sprites[0].data_b[0] = 0x0000;

        let mut colors = [0u16; 32];
        colors[17] = 0xFFFF;

        let color_aga = [0u32; 256];
        let mut buf = [0xAAAA_u16; 256];
        engine.render_into_line(&mut buf, &color_aga, &colors, 0, 0, 1, 0x0011, 0);

        // Buffer should be unchanged
        for px in &buf {
            assert_eq!(*px, 0xAAAA);
        }
    }

    #[test]
    fn sprite_uses_correct_palette_for_pair() {
        let mut engine = SpriteEngine::new();
        // Sprite 4 is in pair 2 -> palette base = 16 + 2*4 = 24
        engine.sprites[4].active = true;
        engine.sprites[4].pos = 0x0000; // hstart = 0
        engine.sprites[4].ctl = 0x0000;
        engine.sprites[4].data_a[0] = 0x8000; // index 1 at pixel 0
        engine.sprites[4].data_b[0] = 0x8000; // index 3 at pixel 0

        let mut colors = [0u16; 32];
        colors[24 + 3] = 0x00F0; // pair 2, index 3 — green

        let color_aga = [0u32; 256];
        let mut buf = [0u16; 256];
        engine.render_into_line(&mut buf, &color_aga, &colors, 4, 0, 1, 0x0011, 0);

        assert_eq!(buf[1], amiga_to_rgb565(0x00F0));
    }

    #[test]
    fn begin_scanline_activates_and_deactivates() {
        let mut engine = SpriteEngine::new();
        engine.sprites[0].dma_enabled = true;
        engine.sprites[0].pos = 0x2C00; // vstart = 0x2C
        engine.sprites[0].ctl = 0x3C00; // vstop = 0x3C

        // Before vstart
        engine.begin_scanline(0x2B);
        assert!(!engine.sprites[0].active);

        // At vstart
        engine.begin_scanline(0x2C);
        assert!(engine.sprites[0].active);
        assert!(engine.sprites[0].armed);

        // At vstop
        engine.begin_scanline(0x3C);
        assert!(!engine.sprites[0].active);
        assert!(!engine.sprites[0].armed);
    }
}
