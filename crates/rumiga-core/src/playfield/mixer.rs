// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Denise/Lisa output controls. Agnus fetches and COLOR bus accesses
//! have separate latches, even when driven by the same register.

use super::{
    BitplaneLine, DIRECT_COLOR, DISPLAY_LEFT_HPOS, DISPLAY_WIDTH, PaletteWrite, PlayfieldState,
    rgb888_to_rgb565, wrap_x,
};
use crate::custom;

// Entry zero holds the state before slot zero. Include the visible
// tail past HSYNC for instructions that cross the line.
const SLOTS: usize = (DISPLAY_LEFT_HPOS as usize * 2 + DISPLAY_WIDTH as usize).div_ceil(4);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mixer {
    pub(crate) bplcon0: u16,
    bplcon2: u16,
    pub(crate) bplcon3: u16,
    pub(crate) bplcon4: u16,
}

impl PlayfieldState {
    pub(crate) fn mixer(&self) -> Mixer {
        Mixer {
            bplcon0: self.bplcon0,
            bplcon2: self.bplcon2,
            bplcon3: self.bplcon3,
            bplcon4: self.bplcon4,
        }
    }
}

pub(super) struct Timeline([Mixer; SLOTS + 1]);

impl BitplaneLine {
    // WinUAE 07491870 drawing.cpp expand_drga_* and FS-UAE 3.2.35
    // record_register_change. The common constant-mode line needs no
    // table initialization. Expand only when a display control changes.
    pub(crate) fn record_display(&mut self, h: u16, pf: &PlayfieldState, reg: u16, value: u16) {
        let start = usize::from(h) + 1;
        if reg == custom::BPLCON0 {
            self.dma.set_plane_enable(h, pf.bplcon0, value);
        }
        let before = self
            .modes
            .as_ref()
            .map_or_else(|| pf.mixer(), |m| m.0[start.min(SLOTS)]);
        let mut after = before;
        match reg {
            custom::BPLCON0 => after.bplcon0 = value,
            custom::BPLCON2 => after.bplcon2 = value,
            custom::BPLCON3 => after.bplcon3 = value,
            custom::BPLCON4 => after.bplcon4 = value,
            _ => return,
        }
        if before != after {
            let modes = self.modes.get_or_insert(Timeline([before; SLOTS + 1]));
            modes.0[start.min(SLOTS + 1)..].fill(after);
        }
    }

    pub(crate) fn mixer_at(&self, lores: u16, default: Mixer) -> Mixer {
        let Some(modes) = &self.modes else {
            return default;
        };
        let slot = (usize::from(lores / 2) + 1).min(SLOTS);
        let mut mode = modes.0[slot];
        // Lisa clocks the sprite bank separately from the bitplane mask.
        // FS-UAE record_color_change2 delays XOR one lores position.
        if lores.is_multiple_of(2) {
            mode.bplcon4 = (mode.bplcon4 & 0xff) | (modes.0[slot - 1].bplcon4 & 0xff00);
        }
        mode
    }
}

impl Mixer {
    pub(super) fn ehb(self, aga: bool) -> bool {
        self.bplcon0 & 0x7c10 == 0x6000 && (!aga || self.bplcon2 & 0x200 == 0)
    }

    // drawing.cpp gen_pfield_tables and render_sprites. In single
    // playfield mode PF2P controls the entire non-transparent playfield.
    fn pf2_visible(self, bits: u16, dual: bool) -> bool {
        !dual || (bits & 0xaa != 0 && (bits & 0x55 == 0 || self.bplcon2 & 0x40 != 0))
    }

    pub(super) fn sprite_visible(self, bits: u16, pair: u8, dual: bool) -> bool {
        let priority = if self.pf2_visible(bits, dual) {
            self.bplcon2 >> 3
        } else {
            self.bplcon2
        };
        bits == 0 || u16::from(pair) < (priority & 7)
    }

    // FS-UAE 3.2.35 drawing.cpp gen_pfield_tables and genlinetoscr.cpp
    // CMODE_DUALPF. Resolve transparency before applying the PF2 offset.
    fn base_index(self, bits: u16, aga: bool, dual: bool) -> u16 {
        if !dual {
            return bits;
        }
        let pack = |v: u16| (v & 1) | ((v >> 1) & 2) | ((v >> 2) & 4) | ((v >> 3) & 8);
        let pf1 = pack(bits);
        let pf2 = pack(bits >> 1);
        if self.pf2_visible(bits, dual) {
            let offset = if aga {
                [0, 2, 4, 8, 16, 32, 64, 128][usize::from((self.bplcon3 >> 10) & 7)]
            } else {
                8
            };
            offset + pf2
        } else {
            pf1
        }
    }
}

// Keep the pre-XOR or pre-bank source until the beam has passed the
// visible right edge. Untagged entries remain plain palette addresses.
const OCS_HALF: u16 = 0x0200;
const AGA_PLAYFIELD: u16 = 0x0400;
const AGA_EHB: u16 = 0x0800;
const EVEN_SPRITE: u16 = 0x1000;
const ODD_SPRITE: u16 = 0x2000;

pub(super) fn sprite_source(pixel: crate::sprites::SpritePixel, aga: bool) -> u16 {
    if !aga {
        return 16 | u16::from(pixel.index);
    }
    let bank = if pixel.odd_bank {
        ODD_SPRITE
    } else {
        EVEN_SPRITE
    };
    bank | u16::from(pixel.index)
}

impl Mixer {
    pub(super) fn playfield_source(self, bits: u16, aga: bool, dual: bool) -> u16 {
        let index = self.base_index(bits, aga, dual);
        if aga {
            let tag = if self.ehb(aga) {
                AGA_EHB
            } else {
                AGA_PLAYFIELD
            };
            tag | index
        } else if self.ehb(aga) && index & 32 != 0 {
            OCS_HALF | (index & 31)
        } else {
            index
        }
    }
}

fn palette_index(source: u16, con4: u16) -> u16 {
    let data = source & 0xff;
    match source & 0xff00 {
        tag @ (EVEN_SPRITE | ODD_SPRITE) => {
            data | crate::sprites::SpritePixel::bank(tag == ODD_SPRITE, con4)
        }
        AGA_PLAYFIELD | AGA_EHB => data ^ (con4 >> 8),
        _ => data,
    }
}

impl PlayfieldState {
    pub(crate) fn valid_right_edge(&self) -> bool {
        self.right_edge.iter().all(|&source| {
            let data = source & 255;
            match source & 0xff00 {
                0 | AGA_PLAYFIELD | AGA_EHB => true,
                OCS_HALF => data < 32,
                EVEN_SPRITE | ODD_SPRITE => (1..=15).contains(&data),
                _ => source == DIRECT_COLOR,
            }
        })
    }

    // HRM chapter 3 and WinUAE 07491870 drawing.cpp decode_pixel_aga.
    // Denise halves each 4-bit DAC component, Lisa halves 8-bit components.
    pub(super) fn source_rgb(&self, source: u16, con4: u16) -> Option<u16> {
        if source == DIRECT_COLOR {
            return None;
        }
        let index = palette_index(source, con4) as u8;
        let rgb = match source & 0xff00 {
            OCS_HALF => ((self.rgb(index) >> 5) & 0x0007_0707) * 17,
            AGA_EHB if index & 32 != 0 => (self.rgb(index & 31) >> 1) & 0x007f_7f7f,
            _ => self.rgb(index),
        };
        Some(rgb888_to_rgb565(rgb))
    }

    // FS-UAE 3.2.35 record_color_change carries COLOR and BPLCON4
    // through the right edge. Leave direct HAM and blanked pixels alone.
    pub(crate) fn finish_right_edge<'a>(
        &mut self,
        previous: &mut [u16; DISPLAY_WIDTH as usize],
        mut writes: &'a [PaletteWrite],
        line: &BitplaneLine,
        long: bool,
    ) -> &'a [PaletteWrite] {
        let default = self.mixer();
        let initial_mask = line
            .modes
            .as_ref()
            .map_or(default.bplcon4, |m| m.0[0].bplcon4);
        let mut changed = false;
        let wrap = wrap_x(crate::events::LINE_CLOCKS + u16::from(long));
        for (x, dest) in previous[usize::from(wrap)..].iter_mut().enumerate() {
            while let Some((write, rest)) = writes.split_first() {
                if usize::from(write.hpos) * 4 > x {
                    break;
                }
                self.apply_palette_write(*write);
                changed = true;
                writes = rest;
            }
            let mode = line.mixer_at((x / 2) as u16, default);
            changed |= mode.bplcon4 != initial_mask;
            if changed && let Some(rgb) = self.source_rgb(self.right_edge[x], mode.bplcon4) {
                *dest = rgb;
            }
        }
        writes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aga_killehb_switches_from_half_intensity_to_color_33() {
        let mut pf = PlayfieldState::new();
        pf.bplcon0 = 0x6200;
        pf.color_aga[1] = 0x00ff_ffff;
        pf.color_aga[33] = 0x00ff_0000;
        for (con2, expected) in [(0, 0x7bef), (0x0200, 0xf800)] {
            pf.bplcon2 = con2;
            let source = pf.mixer().playfield_source(33, true, false);
            assert_eq!(pf.source_rgb(source, pf.bplcon4), Some(expected));
        }
    }

    #[test]
    fn pending_edge_observes_sprite_bank_before_bitplane_xor() {
        let mut pf = PlayfieldState::new();
        pf.color_aga[1] = 0x00ff_0000;
        pf.color_aga[9] = 0x0000_ff00;
        pf.color_aga[33] = 0x0000_00ff;
        pf.right_edge[8..12].copy_from_slice(&[
            EVEN_SPRITE | 1,
            AGA_PLAYFIELD | 1,
            AGA_PLAYFIELD | 1,
            DIRECT_COLOR,
        ]);
        let mut line = BitplaneLine::new();
        line.record_display(2, &pf, custom::BPLCON4, 0x0821);
        pf.bplcon4 = 0x0821;
        let mut row = [0xffff; DISPLAY_WIDTH as usize];
        pf.finish_right_edge(&mut row, &[], &line, false);
        assert_eq!(&row[731..736], &[0xffff, 0x001f, 0xf800, 0x07e0, 0xffff]);
    }

    #[test]
    fn ocs_pending_edge_retains_half_brightness_across_palette_writes() {
        let mut pf = PlayfieldState::new();
        pf.right_edge[8] = OCS_HALF | 1;
        let mut row = [0; DISPLAY_WIDTH as usize];
        let white = PaletteWrite {
            hpos: 2,
            index: 1,
            value: 0xfff,
            bplcon3: 0,
        };
        pf.finish_right_edge(&mut row, &[white], &BitplaneLine::new(), false);
        assert_eq!(row[732], super::super::amiga_to_rgb565(0x777));

        // FS-UAE 3.2.35, NTSC Turrican II, field 395. The counter wraps two
        // lores pixels later on a long line.
        let mut row = [0; DISPLAY_WIDTH as usize];
        pf.finish_right_edge(&mut row, &[white], &BitplaneLine::new(), true);
        assert_eq!(row[732], 0);
        assert_eq!(row[736], super::super::amiga_to_rgb565(0x777));
    }

    #[test]
    fn rdram_keeps_both_nibbles_and_reads_only_the_selected_bank() {
        let mut pf = PlayfieldState::new();
        let writes = [
            PaletteWrite {
                hpos: 10,
                index: 0,
                value: 0x8123,
                bplcon3: 0x2000,
            },
            PaletteWrite {
                hpos: 12,
                index: 0,
                value: 0x0456,
                bplcon3: 0x2200,
            },
            PaletteWrite {
                hpos: 14,
                index: 0,
                value: 0x0789,
                bplcon3: 0,
            },
        ];
        for (bank, expected) in [(0, 0x789), (0x2000, 0x8123), (0x2200, 0x456)] {
            pf.bplcon3 = bank;
            assert_eq!(pf.read_palette(0, &writes), expected);
        }
        for write in writes {
            pf.apply_palette_write(write);
        }
        assert_eq!(pf.read_palette(0, &[]), 0x456);
        pf.bplcon3 = 0x2000;
        assert_eq!(pf.read_palette(0, &[]), 0x8123);
    }
}
