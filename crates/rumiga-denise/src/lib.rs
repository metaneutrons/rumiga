//! OCS Denise. The board supplies the horizontal phase in Hires dots.
//! See `WinUAE` 877cde8b drawing.cpp `bpldat_docopy`, `checkhorizontal1_ecs`
//! and the separate odd and even BPLCON1 comparators.
#![no_std]
#![forbid(unsafe_code)]

mod joy;
mod sprites;

// Short PAL lines. In the board phase used by Agnus, HSTART clears the
// BPL1DAT gate at lores position 11. The DIW latch can remain set across it.
// OCS BURST suppresses the persistent gate over positions $40..$51.
const HSTART: u16 = 11 * 2;
const BURST: core::ops::Range<u16> = (0x40 * 2)..(0x52 * 2);

#[derive(Clone, Copy, Default)]
pub struct Denise {
    colors: [u16; 32],
    sprites: sprites::Sprites,
    joy: [joy::Counters; 2],
    mode: u16,
    priority: u16,
    next_priority: Option<u16>,
    scroll: [u16; 2],
    scroll_pipe: [Option<u16>; 2],
    window: [u8; 2],
    inside: bool,
    data: [u16; 6],
    staged: [u16; 6],
    copy_delay: u8,
    pending: [bool; 2],
    holding: [u16; 6],
    shift: [u16; 6],
    enabled: bool,
    held: u16,
}

impl Denise {
    /// CLXDAT acknowledges all accumulated matches on the read strobe.
    pub fn read_collisions(&mut self) -> u16 {
        self.sprites.read()
    }

    /// A word strobe on the custom bus. DIW vertical edges belong to Agnus.
    pub fn write(&mut self, reg: u16, value: u16) -> bool {
        match reg {
            0x036 => {
                for counter in &mut self.joy {
                    counter.preset(value);
                }
            }
            0x08e | 0x090 => self.window[usize::from(reg == 0x090)] = value.to_le_bytes()[0],
            0x098 | 0x140..=0x17e if reg & 1 == 0 => self.sprites.write(reg, value),
            0x100 => self.mode = value,
            0x102 => self.scroll_pipe[1] = Some(value),
            0x104 => self.next_priority = Some(value),
            0x110..=0x11a if reg & 1 == 0 => {
                self.data[usize::from((reg - 0x110) / 2)] = value;
                if reg == 0x110 {
                    // Only the next group sees a plane-count reduction.
                    // Words already being shifted run to completion.
                    let count = usize::from((self.mode >> 12) & 7);
                    let active = if self.mode & 0x8000 != 0 && count > 4 {
                        0
                    } else {
                        count.min(6)
                    };
                    self.staged = self.data;
                    self.staged[active..].fill(0);
                    // Two lores phases to the holding latch, then one
                    // phase from the comparator to the shifter.
                    self.copy_delay = 3;
                }
            }
            0x180..=0x1be if reg & 1 == 0 => {
                self.colors[usize::from((reg - 0x180) / 2)] = value & 0xfff;
            }
            _ => return false,
        }
        true
    }

    fn load(&mut self, dot: u16, hires: bool) {
        // An equality loads the next lores pixel, after the current one.
        let mask = if hires { 7 } else { 15 };
        let phase = (dot.wrapping_sub(2) / 2) & mask;
        for parity in 0..2 {
            let scroll = self.scroll[parity] & mask;
            if self.pending[parity] && phase == scroll {
                for plane in [parity, parity + 2, parity + 4] {
                    self.shift[plane] = self.holding[plane];
                }
                self.pending[parity] = false;
            }
        }
        // The palette sees the early bus strobe. The shifter sees
        // BPLCON1 one CCK later, after the previous compare has settled.
        if dot.is_multiple_of(4) {
            if let Some(value) = self.scroll_pipe[0] {
                self.scroll = [value & 15, (value >> 4) & 15];
            }
            self.scroll_pipe = [self.scroll_pipe[1], None];
        }
        if self.copy_delay > 0 {
            if self.copy_delay == 2 && !BURST.contains(&dot) {
                self.enabled = true;
            }
            self.copy_delay -= 1;
            if self.copy_delay == 0 {
                self.holding = self.staged;
                self.pending = [true; 2];
            }
        }
    }

    const fn playfield(&self, index: usize) -> usize {
        let odd = (index & 1) | ((index >> 1) & 2) | ((index >> 2) & 4);
        let even = ((index >> 1) & 1) | ((index >> 2) & 2) | ((index >> 3) & 4);
        if even != 0 && (odd == 0 || self.priority & 0x40 != 0) {
            even + 8
        } else {
            odd
        }
    }

    const fn color(&mut self, bits: u16) -> u16 {
        let index = bits as usize;
        if self.mode & 0x800 != 0 {
            let component = bits & 15;
            self.held = match index >> 4 {
                1 => (self.held & 0xff0) | component,
                2 => (self.held & 0x0ff) | (component << 8),
                3 => (self.held & 0xf0f) | (component << 4),
                _ => self.colors[index & 15],
            };
            self.held
        } else if self.mode & 0x400 != 0 {
            self.colors[self.playfield(index)]
        } else if index & 32 != 0 {
            (self.colors[index & 31] >> 1) & 0x777
        } else {
            self.colors[index]
        }
    }

    /// One Hires dot, returning the native 12-bit RGB pins. The horizontal
    /// comparator runs independently of display enable and memory traffic.
    #[must_use]
    pub fn clock(&mut self, dot: u16) -> u16 {
        let hires = self.mode & 0x8000 != 0;
        if dot == HSTART {
            self.enabled = false;
            self.held = self.colors[0];
        }
        let dual = self.mode & 0x400 != 0;
        if dot == u16::from(self.window[0]) * 2 {
            // OCS checks the preceding sprite sample against zero at
            // the opening edge (drawing.cpp do_hstrt_ecs).
            if !self.inside && self.enabled {
                self.sprites.collide(None, dual);
            }
            self.inside = true;
        }
        if dot == (u16::from(self.window[1]) | 0x100) * 2 {
            self.inside = false;
        }
        if dot & 1 == 0 {
            self.load(dot, hires);
            self.sprites.shift(dot);
        }
        let mut index = 0;
        for (i, bits) in self.shift.iter_mut().enumerate() {
            index |= (*bits >> 15) << i;
            if hires || dot & 1 != 0 {
                *bits <<= 1;
            }
        }
        let rgb = if self.enabled && self.inside {
            self.sprites.collide(Some(index), dual);
            let playfield = self.color(index);
            let pf2 = !dual || self.playfield(index as usize) >= 8;
            self.sprites
                .color(self.priority, index != 0, pf2)
                .map_or(playfield, |i| self.colors[i])
        } else {
            self.colors[0]
        };
        // BPLCON2 reaches the mixer one CCK after the palette strobe.
        if dot % 4 == 3
            && let Some(control) = self.next_priority.take()
        {
            self.priority = control;
        }
        rgb
    }
}
