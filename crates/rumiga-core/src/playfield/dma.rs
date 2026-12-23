// SPDX-License-Identifier: GPL-3.0-only
//! OCS bitplane address generation and scanline data latches.

use super::{MAX_PLANES, PlayfieldState};

/// OCS fetch order. The same schedule drives arbitration and memory reads.
/// FS-UAE 3.2.35 custom.cpp `one_fetch_cycle_0`, FMODE 0.
#[derive(Clone, Copy, Default)]
pub struct BitplaneDma {
    start: u16,
    stop: u16,
    end: u16,
    planes: usize,
    hires: bool,
    enabled: bool,
    transition: u16,
    old_modulo: Option<(u16, u16)>,
}

impl BitplaneDma {
    pub(crate) fn plane(self, hpos: u16) -> Option<usize> {
        if !(self.start..self.end).contains(&hpos) || (hpos >= self.transition) != self.enabled {
            return None;
        }
        let phase = usize::from(hpos - self.start);
        let plane = if self.hires {
            [3, 1, 2, 0][phase & 3]
        } else {
            [7, 3, 5, 1, 6, 2, 4, 0][phase & 7]
        };
        (plane < self.planes).then_some(plane)
    }

    pub(crate) fn active(self) -> bool {
        self.planes != 0
    }

    // The DDF comparators precede the corresponding fetch by four slots.
    // Once the stop has matched, later writes belong to the next line.
    pub(crate) fn set_stop(&mut self, h: u16, value: u16) {
        if h + 4 < self.stop {
            self.select_stop((h + 4).max(self.start), value);
        }
    }

    fn select_stop(&mut self, passed: u16, value: u16) {
        let stop = value & 0xfc;
        self.stop = if stop <= passed || stop > 0xd4 {
            0xd4
        } else {
            stop
        };
        self.end = self.start + PlayfieldState::fetch_groups(self.start, self.stop) * 8;
    }

    // FS-UAE one_fetch_cycle_0: disabling drains three more slots.
    // Re-enabling a started window takes five clocks to reach the bus.
    pub(crate) fn set_enabled(&mut self, hpos: u16, enabled: bool) {
        if self.active() && enabled != self.enabled {
            self.enabled = enabled;
            self.transition = hpos + if enabled { 5 } else { 3 };
        }
    }

    // BPLxMOD is sampled one slot before the final fetch (FS-UAE
    // BPL1MOD/BPL2MOD). Keep the old value only for that slot.
    pub(crate) fn before_modulo_write(&mut self, h: u16, offset: u16, old: u16) {
        let parity = usize::from(offset == crate::custom::BPL2MOD);
        if self.plane(h + 1).is_some_and(|plane| plane % 2 == parity) {
            self.old_modulo = Some((h + 1, old));
        }
    }

    /// Check the OCS comparator before the next possible register write.
    pub(crate) fn prepare(
        &mut self,
        pf: &PlayfieldState,
        chips: &crate::chipset::CustomChipState,
        clocks: core::ops::Range<u32>,
    ) {
        if self.active() {
            self.update_mode(pf);
        } else if let Some(h) = pf.fetch_compare()
            && clocks.contains(&(u32::from(h) * 2))
        {
            *self = pf.dma_slots(chips);
        }
    }

    fn update_mode(&mut self, playfield: &PlayfieldState) {
        self.planes = playfield.num_planes();
        self.hires = playfield.bplcon0 & 0x8000 != 0;
    }
}

// Eight-bit DDF positions at four clocks per hires word, plus the final pair.
const MAX_WORDS: usize = 256 / 4 + 2;

/// Transient scanline data. A machine can only be suspended between lines.
pub struct BitplaneLine {
    pub(crate) dma: BitplaneDma,
    pub(crate) spill: Option<alloc::boxed::Box<crate::emulator::SpillRaster>>,
    pub(crate) disk_sync: Option<u16>,
    pub(crate) boundary: Option<crate::emulator::FieldBoundary>,
    pub(crate) pointers: [u32; MAX_PLANES],
    pub(crate) words: [[u16; MAX_PLANES]; MAX_WORDS],
    pub(crate) planes: usize,
    pub(super) len: usize,
    seen: u8,
}

impl BitplaneLine {
    pub(crate) fn new() -> Self {
        Self {
            dma: BitplaneDma::default(),
            spill: None,
            disk_sync: None,
            boundary: None,
            pointers: [0; MAX_PLANES],
            words: [[0; MAX_PLANES]; MAX_WORDS],
            planes: 0,
            len: 0,
            seen: 0,
        }
    }

    pub(crate) fn fetch(
        &mut self,
        hpos: u16,
        plane: usize,
        pf: &mut PlayfieldState,
        ram: &[u8],
        modulo: u16,
    ) {
        let period = if self.dma.hires { 4 } else { 8 };
        let word = usize::from((hpos - self.dma.start) / period);
        self.latch(pf, ram, plane, word);
        if hpos + period >= self.dma.end {
            // Each plane adds its own signed, word-aligned modulo on its last read.
            let modulo = match self.dma.old_modulo {
                Some((slot, old)) if slot == hpos => old,
                _ => modulo,
            };
            let delta = (modulo & !1).cast_signed();
            pf.bplpt[plane] = pf.bplpt[plane].wrapping_add_signed(i32::from(delta));
        }
    }

    fn latch(&mut self, pf: &mut PlayfieldState, ram: &[u8], plane: usize, word: usize) {
        if self.seen == 0 {
            self.pointers = pf.bplpt;
        }
        if self.seen & (1 << plane) == 0 {
            self.pointers[plane] = pf.bplpt[plane];
            self.seen |= 1 << plane;
        }
        pf.fetch_bitplane_word(plane, ram);
        self.words[word][plane] = pf.bpldat[plane];
        self.len = self.len.max(word + 1);
        self.planes = self.planes.max(plane + 1);
    }

    // Standalone rendering and modes outside the OCS bus model.
    pub(crate) fn fetch_untimed(&mut self, pf: &mut PlayfieldState, ram: &[u8]) {
        for word in 0..pf.data_fetch_words(pf.bplcon0 & 0x8000 != 0) {
            for plane in 0..pf.num_planes() {
                self.latch(pf, ram, plane, word);
            }
        }
    }
}

impl PlayfieldState {
    // FS-UAE decide_line compares for equality. Moving DIWSTRT behind
    // the beam cannot retroactively open the display window.
    pub(crate) fn vertical_window(&self, chips: &crate::chipset::CustomChipState) -> bool {
        let (_, _, top, bottom) = self.display_window();
        !chips.last_field_line() && chips.vpos != bottom && (chips.vpos == top || self.diw_active)
    }

    pub(crate) fn dma_line(&self, chips: &crate::chipset::CustomChipState) -> bool {
        chips.dmaen(crate::custom::DMA_BITPLANE) && self.vertical_window(chips)
    }

    pub(crate) fn ocs_fetch_mode(&self) -> bool {
        let limit = if self.bplcon0 & 0x8000 != 0 { 4 } else { 6 };
        self.fmode.is_multiple_of(4) && self.num_planes() <= limit
    }

    fn fetch_compare(&self) -> Option<u16> {
        let start = self.ddfstrt & 0xfc;
        match start {
            0 => Some(0),
            0x18..=0xd4 => Some(start - 4),
            _ => None,
        }
    }

    pub(crate) fn dma_slots(&self, chips: &crate::chipset::CustomChipState) -> BitplaneDma {
        if self.fetch_compare().is_none()
            || self.num_planes() == 0
            || !self.dma_line(chips)
            || !self.ocs_fetch_mode()
        {
            return BitplaneDma::default();
        }
        let hires = self.bplcon0 & 0x8000 != 0;
        let start = self.ddfstrt & 0xfc;
        // OCS Agnus toggles the enable latch on alternate DIW lines
        // when DDFSTRT stays at zero (FS-UAE decide_line).
        let (_, _, top, _) = self.display_window();
        if start == 0 && !chips.vpos.wrapping_sub(top).is_multiple_of(2) {
            return BitplaneDma::default();
        }
        let mut dma = BitplaneDma {
            start,
            planes: self.num_planes(),
            hires,
            enabled: true,
            ..BitplaneDma::default()
        };
        dma.select_stop(start, self.ddfstop);
        dma
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{emulator::Emulator, memory::MemoryConfig};

    // FS-UAE 3.2.35 decide_line. A Copper write below the new top
    // leaves the comparator waiting for the next field's match.
    #[test]
    fn moving_diw_start_behind_the_beam_does_not_start_dma() {
        let mut machine = Emulator::new(MemoryConfig::a500());
        let chips = &mut machine.chipset;
        chips.dmacon = 0x300;
        let mut pf = PlayfieldState::new();
        pf.diwstrt = 0x0581;
        pf.diwstop = 0x40c1;
        pf.ddfstrt = 0x3c;
        pf.ddfstop = 0xd0;
        pf.bplcon0 = 0xa200;
        chips.vpos = 44;
        assert_eq!(pf.dma_slots(chips).plane(67), None);
        chips.vpos = 5;
        pf.diw_active = pf.vertical_window(chips);
        chips.vpos = 44;
        assert_eq!(pf.dma_slots(chips).plane(67), Some(0));
        chips.vpos = 312;
        assert!(!pf.vertical_window(chips));
    }
}
