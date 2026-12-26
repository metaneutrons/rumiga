// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Collision detection in Denise and Lisa (`CLXCON`, `CLXCON2`, `CLXDAT`).

use super::{
    BitplaneLine, DISPLAY_LEFT_HPOS, LINE_WIDTH, PlayfieldState, mixer::Mixer, shifter::Shifter,
};
use crate::{custom, sprites::SpritePixel};

/// The serial data at one output pixel, before color selection.
#[allow(clippy::struct_excessive_bools)] // Independent comparator outputs.
pub(super) struct Sample {
    pub mode: Mixer,
    pub inside: bool,
    pub blank: bool,
    /// Sprites reach the output here, whatever their priority.
    pub sprites: bool,
    pub index: u16,
    /// Bitplane data that the sprite comparators see.
    held: u16,
    loaded: bool,
}

impl Sample {
    pub fn dual(&self) -> bool {
        self.mode.bplcon0 & 0x0400 != 0
    }
}

/// Walks one line from left to right.
pub(super) struct Beam {
    default: Mixer,
    window: core::ops::Range<u16>,
    data_start: u16,
    aga: bool,
    held: u16,
    shifter: Shifter,
}

impl Beam {
    pub fn new(pf: &PlayfieldState, line: &BitplaneLine, aga: bool) -> Self {
        let (left, right, _) = pf.window_edges(line.slots, aga);
        // Lisa 2.1 DIWHIGH, H1/H0 are 70/35 ns. Compare before
        // downsampling to the hires framebuffer.
        let fine = if aga && pf.diwhigh_written {
            pf.diwhigh
        } else {
            0
        };
        let start = left * 4
            + if pf.horizontal_open {
                0
            } else {
                (fine >> 3) & 3
            };
        Self {
            default: pf.mixer(),
            window: start..right * 4 + ((fine >> 11) & 3),
            // custom.cpp calcsprite, isbrdblank and issprbrd. A sprite can
            // start at BPL1DAT, one lores position ahead of bitplane data.
            data_start: line.first_load.unwrap_or(0) * 2,
            aga,
            held: 0,
            shifter: Shifter::default(),
        }
    }

    pub fn at(&mut self, line: &BitplaneLine, px: u16) -> Sample {
        let raster_hpos = DISPLAY_LEFT_HPOS + px / 2;
        let beam = DISPLAY_LEFT_HPOS * 4 + px * 2;
        let inside = line.planes != 0 && self.window.contains(&beam);
        let mode = line.mixer_at(raster_hpos, self.default);
        let extended = self.aga && mode.bplcon0 & 1 != 0;
        let blank = extended && mode.bplcon3 & 0x20 != 0;
        let border_sprites = extended && !blank && mode.bplcon3 & 2 != 0;
        let loaded = inside && raster_hpos >= self.data_start;
        let index = if inside && raster_hpos < line.output_end {
            self.shifter.index(line, px)
        } else {
            0
        };
        // WinUAE 07491870 lts_unaligned_ecs. Denise compares sprites with
        // the first pixel of a lores position, Lisa with each pixel.
        if self.aga || px.is_multiple_of(2) {
            self.held = index;
        }
        Sample {
            mode,
            inside,
            blank,
            sprites: border_sprites || loaded,
            index,
            held: self.held,
            loaded,
        }
    }
}

/// Comparator masks and the read-clear latch behind `CLXDAT`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Collisions {
    /// Bits 0..14 collected since the last read.
    pub data: u16,
    /// `CLXCON`.
    pub control: u16,
    /// `CLXCON2`, cleared by every `CLXCON` write.
    pub control2: u16,
}

impl Collisions {
    pub(super) const fn new() -> Self {
        Self {
            data: 0,
            control: 0,
            control2: 0,
        }
    }

    // WinUAE 07491870 drawing.cpp expand_clxcon. CLXCON clears the
    // masks for planes 7 and 8, so CLXCON2 must follow it.
    pub(crate) fn write(&mut self, offset: u16, value: u16) {
        if offset == custom::CLXCON {
            self.control = value;
            self.control2 = 0;
        } else {
            self.control2 = value & 0xc3;
        }
    }

    pub(crate) fn take(&mut self) -> u16 {
        core::mem::take(&mut self.data) | 0x8000
    }

    pub(crate) const fn valid(self) -> bool {
        self.data & 0x8000 == 0 && self.control2 & !0xc3 == 0
    }

    // WinUAE 07491870 drawing.cpp denise_collide_sprites and
    // expand_colmask. Priority and attachment have no effect.
    pub(super) fn sample(&mut self, sample: &Sample, channels: u8) {
        let enable = ((self.control >> 6) & 0x3f) | (self.control2 & 0xc0);
        let value = (self.control & 0x3f) | ((self.control2 & 3) << 6);
        let hit = |index: u16, planes: u16| (index ^ value) & enable & planes == 0;
        if self.data & 1 == 0 && sample.loaded && hit(sample.index, 0xff) {
            self.data |= 1;
        }
        if channels == 0 || !sample.sprites {
            return;
        }
        // Even sprites always take part. ENSP1/3/5/7 add the odd ones.
        let pairs: u16 = (0..4)
            .filter(|&pair| {
                let odd = (self.control >> (12 + pair)) & 1;
                (u16::from(channels) >> (2 * pair)) & (1 | odd << 1) != 0
            })
            .fold(0, |pairs, pair| pairs | 1 << pair);
        for (bit, both) in [3, 5, 9, 6, 10, 12].into_iter().enumerate() {
            if pairs & both == both {
                self.data |= 0x0200 << bit;
            }
        }
        // Outside dual playfield mode the odd planes only count
        // where the even planes match as well.
        let even = hit(sample.held, 0xaa);
        if even {
            self.data |= pairs << 5;
        }
        if (even || sample.dual()) && hit(sample.held, 0x55) {
            self.data |= pairs << 1;
        }
    }
}

impl PlayfieldState {
    /// Catch up with the beam before the CPU or Copper touches the latch.
    pub(crate) fn collide_until(
        &mut self,
        line: &mut BitplaneLine,
        h: u16,
        sprites: &[SpritePixel],
        aga: bool,
    ) {
        let end = Self::collision_end(h, line.slots);
        let mut beam = Beam::new(self, line, aga);
        for px in line.collided..end {
            let sample = beam.at(line, px);
            let channels = sprites.get(usize::from(px)).map_or(0, |s| s.channels);
            self.collisions.sample(&sample, channels);
        }
        line.collided = line.collided.max(end);
    }

    /// First output pixel that the serializer has not produced at slot `h`.
    pub(crate) fn collision_end(h: u16, slots: u16) -> u16 {
        if h >= slots {
            return LINE_WIDTH;
        }
        ((h * 2).saturating_sub(DISPLAY_LEFT_HPOS) * 2).min(LINE_WIDTH)
    }
}
