// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Horizontal bitplane loads. DIW gates the output independently of DDF.

use super::{BitplaneLine, DISPLAY_LEFT_HPOS, DIW_DDF_OFFSET, PIXELS_PER_WORD};

/// Beam coordinates in superhires pixels, shared by every fetch mode.
#[derive(Clone, Copy)]
pub(super) struct Load {
    start: [u16; 2],
    pixel_shift: u16,
}

impl Load {
    // FS-UAE 3.2.35 custom.cpp beginning_of_plane_block, update_denise,
    // compute_toscr_delay and do_delays. After BPL1DAT, wait until the
    // horizontal counter matches each parity's scroll within the block.
    pub(super) fn block(h: u16, res: u16, width: u16, scroll: u16) -> Self {
        // Lisa 2.1, BPLCON1. Even a lores playfield can start on
        // a hires half-pixel. Compare in 35 ns units before sampling.
        let pixel_shift = 2 - res;
        let mask = ((width * PIXELS_PER_WORD) << pixel_shift) - 1;
        let clock = h * 8;
        let start = [scroll, scroll >> 4].map(|bits| {
            let coarse = (bits & 15) | ((bits >> 6) & 0x30);
            let fine = (bits >> 8) & 3;
            let delay = (coarse << 2) | fine;
            let wait = delay.wrapping_sub(clock) & mask;
            // drawing.cpp pfield_init_linetoscr adds DIW_DDF_OFFSET (one lores pixel).
            clock + wait + DIW_DDF_OFFSET * 4
        });
        Self { start, pixel_shift }
    }

    pub(super) fn at_window(start: u16, res: u16) -> Self {
        Self {
            start: [start * 4; 2],
            pixel_shift: 2 - res,
        }
    }

    pub(super) fn next_word(self) -> Self {
        Self {
            start: self
                .start
                .map(|x| x + (PIXELS_PER_WORD << self.pixel_shift)),
            ..self
        }
    }
}

#[derive(Default)]
struct Channel {
    next: usize,
    current: Option<(usize, Load)>,
}

impl Channel {
    fn source(&mut self, line: &BitplaneLine, parity: usize, beam: u16) -> Option<(usize, u16)> {
        while self.next < line.len {
            // A disabled or incomplete DMA block has no BPL1DAT strobe.
            // Let the previous word drain before the output goes blank.
            if let Some(load) = line.loads[self.next] {
                if load.start[parity] > beam {
                    break;
                }
                self.current = Some((self.next, load));
            }
            self.next += 1;
        }
        let (word, load) = self.current?;
        let bit = (beam - load.start[parity]) >> load.pixel_shift;
        (bit < PIXELS_PER_WORD).then(|| (word, 15 - bit))
    }
}

#[derive(Default)]
pub(super) struct Shifter {
    channels: [Channel; 2],
}

impl Shifter {
    pub(super) fn index(&mut self, line: &BitplaneLine, px: u16) -> u16 {
        let beam = DISPLAY_LEFT_HPOS * 4 + px * 2;
        let mut index = 0;
        for (parity, channel) in self.channels.iter_mut().enumerate().take(line.planes) {
            if let Some((word, bit)) = channel.source(line, parity, beam) {
                for plane in (parity..line.planes).step_by(2) {
                    index |= ((line.words[word][plane] >> bit) & 1) << plane;
                }
            }
        }
        index
    }
}
