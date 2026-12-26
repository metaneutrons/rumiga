// SPDX-License-Identifier: GPL-3.0-only
//! OCS and AGA bitplane address generation and scanline data latches.

use super::{MAX_PLANES, PlayfieldState, shifter::Load};

/// Bitplane fetch order. The same schedule drives arbitration and memory reads.
/// FS-UAE 3.2.35 custom.cpp `one_fetch_cycle_0` and `create_cycle_diagram_table`.
#[derive(Clone, Copy, Default)]
pub struct BitplaneDma {
    start: u16,
    stop: u16,
    end: u16,
    planes: usize,
    period: u16,
    width: u16,
    fmode: u8,
    enabled: bool,
    aga: bool,
    transition: u16,
    disable_at: Option<u16>,
    old_modulo: Option<(u16, u16)>,
}

impl BitplaneDma {
    pub(crate) fn plane(self, hpos: u16) -> Option<usize> {
        if self.disable_at.is_some_and(|stop| hpos >= stop)
            || !(self.start..self.end).contains(&hpos)
            || (hpos >= self.transition) != self.enabled
        {
            return None;
        }
        let phase = usize::from((hpos - self.start) % self.period);
        if phase >= 8 {
            return None;
        }
        let plane = if self.period == 2 {
            [1, 0][phase & 1]
        } else if self.period == 4 {
            [3, 1, 2, 0][phase & 3]
        } else {
            [7, 3, 5, 1, 6, 2, 4, 0][phase & 7]
        };
        (plane < self.planes).then_some(plane)
    }

    pub(crate) fn active(self) -> bool {
        self.planes != 0
    }

    // WinUAE 07491870 custom.cpp fetch32_bpl/fetch64. The pointer advances by
    // the selected fetch width, while Lisa receives words selected from
    // aligned longword or quadword reads. Odd-word pointers repeat the low
    // word from each longword; FMODE 2 repeats its high word when aligned.
    fn source_word_address(self, pointer: u32, word: u16) -> u32 {
        if !self.aga {
            return pointer + u32::from(word) * 2;
        }

        match self.fmode {
            1 | 2 => {
                let base = pointer & !3;
                if pointer & 2 != 0 {
                    base + 2
                } else if self.fmode == 2 {
                    base
                } else {
                    base + u32::from(word) * 2
                }
            }
            3 => {
                let base = pointer & !7;
                let longword = base + if pointer & 4 != 0 || word >= 2 { 4 } else { 0 };
                if pointer & 2 != 0 {
                    longword + 2
                } else {
                    longword + u32::from(word % 2) * 2
                }
            }
            _ => pointer + u32::from(word) * 2,
        }
    }

    // FS-UAE 3.2.35 bpldmainitdelay. On AGA the transfer that
    // disables the planes reaches Agnus three slots after Denise.
    // The eight-plane sequence takes one extra slot.
    pub(crate) fn set_plane_enable(&mut self, h: u16, old: u16, new: u16) {
        if self.aga && self.active() {
            if PlayfieldState::plane_count(new) != 0 {
                self.disable_at = None;
            } else if PlayfieldState::plane_count(old) != 0 {
                self.disable_at = Some(h + 3 + u16::from(self.planes == 8));
            }
        }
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
        // Stop on the next fetch-unit boundary, then fetch the last
        // group. Periods above eight leave the remaining slots idle.
        let unit = self.period.max(8);
        self.end = self.start + (self.stop - self.start).next_multiple_of(unit) + 8;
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
            if self
                .disable_at
                .is_none_or(|stop| clocks.start >= u32::from(stop) * 2)
            {
                self.update_mode(pf, chips.aga);
            }
        } else if let Some(h) = pf.fetch_compare()
            && clocks.contains(&(u32::from(h) * 2))
        {
            *self = pf.dma_slots(chips);
        }
    }

    fn update_mode(&mut self, playfield: &PlayfieldState, aga: bool) {
        self.planes = playfield.num_planes();
        self.width = playfield.fetch_width(aga);
        self.period = playfield.fetch_period(aga);
        self.fmode = (playfield.fmode & 3) as u8;
    }
}

// Eight-bit DDF positions at two clocks per superhires word, plus the final unit.
const MAX_WORDS: usize = 256 / 2 + 4;

/// Transient scanline data. A machine can only be suspended between lines.
pub struct BitplaneLine {
    pub(crate) dma: BitplaneDma,
    pub(crate) spill: Option<alloc::boxed::Box<crate::emulator::SpillRaster>>,
    pub(crate) disk_sync: Option<u16>,
    pub(crate) boundary: Option<crate::emulator::FieldBoundary>,
    /// Requests that a device raised after VSYNC in a stall from an earlier line.
    pub(crate) late_requests: u16,
    pub(crate) pointers: [u32; MAX_PLANES],
    pub(crate) words: [[u16; MAX_PLANES]; MAX_WORDS],
    pub(crate) planes: usize,
    pub(super) output_end: u16,
    pub(super) first_load: Option<u16>,
    pub(super) loads: [Option<Load>; MAX_WORDS],
    pub(super) len: usize,
    seen: u8,
    pub(super) modes: Option<super::mixer::Timeline>,
    /// Colour clocks in this line, 228 for a long NTSC line.
    pub(crate) slots: u16,
    /// Output pixels already checked for collisions.
    pub(crate) collided: u16,
}

impl BitplaneLine {
    pub(crate) fn new() -> Self {
        Self {
            dma: BitplaneDma::default(),
            spill: None,
            disk_sync: None,
            boundary: None,
            late_requests: 0,
            pointers: [0; MAX_PLANES],
            words: [[0; MAX_PLANES]; MAX_WORDS],
            planes: 0,
            output_end: u16::MAX,
            first_load: None,
            loads: [None; MAX_WORDS],
            len: 0,
            seen: 0,
            modes: None,
            slots: crate::events::LINE_CLOCKS,
            collided: 0,
        }
    }

    pub(crate) fn fetch(
        &mut self,
        hpos: u16,
        plane: usize,
        pf: &mut PlayfieldState,
        ram: &[u8],
        modulo: u16,
        previous: impl Fn(u32) -> Option<u16>,
    ) {
        let period = self.dma.period;
        let width = self.dma.width;
        let word = ((hpos - self.dma.start) / period) * width;
        let pointer = pf.bplpt[plane];
        for i in word..word + width {
            let source = self.dma.source_word_address(pointer, i - word);
            self.latch(pf, ram, plane, usize::from(i), source, &previous);
        }
        if plane == 0 {
            self.first_load.get_or_insert(hpos + 1);
            // beginning_of_plane_block updates Denise before applying
            // scroll. The final DMA word still advances its pointer.
            if self.dma.disable_at.is_some() {
                self.output_end = (hpos + 1) * 2 + super::DIW_DDF_OFFSET;
            }
            let aga = self.dma.aga;
            let scroll = if aga { pf.bplcon1 } else { pf.bplcon1 & 0xff };
            let mut load = Load::block(hpos + 1, pf.resolution(aga), width, scroll);
            for i in word..word + width {
                self.loads[usize::from(i)] = Some(load);
                load = load.next_word();
            }
        }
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

    fn latch(
        &mut self,
        pf: &mut PlayfieldState,
        ram: &[u8],
        plane: usize,
        word: usize,
        source: u32,
        previous: impl FnOnce(u32) -> Option<u16>,
    ) {
        if self.seen == 0 {
            self.pointers = pf.bplpt;
        }
        if self.seen & (1 << plane) == 0 {
            self.pointers[plane] = pf.bplpt[plane];
            self.seen |= 1 << plane;
        }
        pf.fetch_word(plane, source, ram, previous);
        self.words[word][plane] = pf.bpldat[plane];
        self.len = self.len.max(word + 1);
        self.planes = self.planes.max(plane + 1);
    }

    // Standalone rendering and modes outside the OCS bus model.
    pub(crate) fn fetch_untimed(&mut self, pf: &mut PlayfieldState, ram: &[u8]) {
        let res = u16::from(pf.bplcon0 & 0x8000 != 0);
        let mut load = if pf.ddfstrt == 0 && pf.ddfstop == 0 {
            Load::at_window(pf.display_window().0, res)
        } else {
            let first = (pf.ddfstrt & 0xfc) + (8 >> res);
            Load::block(first, res, 1, pf.bplcon1 & 0xff)
        };
        for word in 0..pf.data_fetch_words(res != 0) {
            self.loads[word] = Some(load);
            load = load.next_word();
            for plane in 0..pf.num_planes() {
                self.latch(pf, ram, plane, word, pf.bplpt[plane], |_| None);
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

    fn fetch_width(&self, aga: bool) -> u16 {
        if aga {
            [1, 2, 2, 4][usize::from(self.fmode & 3)]
        } else {
            1
        }
    }

    // FS-UAE 3.2.35 custom.cpp fetchstarts. SHRES takes precedence over HIRES.
    pub(crate) fn resolution(&self, aga: bool) -> u16 {
        if aga && self.bplcon0 & 0x40 != 0 {
            2
        } else {
            self.bplcon0 >> 15
        }
    }

    fn fetch_period(&self, aga: bool) -> u16 {
        self.fetch_width(aga) * (8 >> self.resolution(aga))
    }

    pub(crate) fn timed_fetch_mode(&self, aga: bool) -> bool {
        let limit = usize::from(self.fetch_period(aga)).min(if aga { 8 } else { 6 });
        (aga || self.fmode.is_multiple_of(4)) && self.num_planes() <= limit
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
            || !self.timed_fetch_mode(chips.aga)
        {
            return BitplaneDma::default();
        }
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
            period: self.fetch_period(chips.aga),
            width: self.fetch_width(chips.aga),
            fmode: (self.fmode & 3) as u8,
            enabled: true,
            aga: chips.aga,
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

    fn aga_fetch_words(
        fmode: u16,
        pointer: u32,
        previous: impl Fn(u32) -> Option<u16>,
    ) -> ([u16; 4], u32) {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        machine.chipset.dmacon = 0x300;
        machine.chipset.vpos = 44;
        let pf = &mut machine.playfield;
        pf.write_window(crate::custom::DIWSTRT, 0x2c71);
        pf.write_window(crate::custom::DIWSTOP, 0x2cd1);
        pf.ddfstrt = 0x38;
        pf.ddfstop = 0xa0;
        pf.bplcon0 = 0x0211;
        pf.bplpt[0] = pointer;
        pf.fmode = fmode;

        let mut ram = [0; 64];
        for (index, bytes) in ram.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            bytes.copy_from_slice(&(0x1000 + index as u16).to_be_bytes());
        }

        let mut line = BitplaneLine::new();
        line.dma = pf.dma_slots(&machine.chipset);
        let h = (0..227)
            .find(|&h| line.dma.plane(h) == Some(0))
            .expect("bitplane zero must have a fetch slot");
        line.fetch(h, 0, pf, &ram, 0, previous);

        (
            core::array::from_fn(|index| line.words[index][0]),
            pf.bplpt[0],
        )
    }

    // WinUAE 07491870 custom.cpp fetch32_bpl and fetch64.
    #[test]
    fn aga_wide_fetch_selects_words_from_aligned_reads() {
        assert_eq!(aga_fetch_words(1, 0, |_| None), ([0x1000, 0x1001, 0, 0], 4));
        assert_eq!(aga_fetch_words(1, 2, |_| None), ([0x1001, 0x1001, 0, 0], 6));
        assert_eq!(aga_fetch_words(2, 0, |_| None), ([0x1000, 0x1000, 0, 0], 4));
        assert_eq!(aga_fetch_words(2, 2, |_| None), ([0x1001, 0x1001, 0, 0], 6));
        assert_eq!(
            aga_fetch_words(3, 0, |_| None),
            ([0x1000, 0x1001, 0x1002, 0x1003], 8)
        );
        assert_eq!(
            aga_fetch_words(3, 2, |_| None),
            ([0x1001, 0x1001, 0x1003, 0x1003], 10)
        );
        assert_eq!(
            aga_fetch_words(3, 4, |_| None),
            ([0x1002, 0x1003, 0x1002, 0x1003], 12)
        );
        assert_eq!(
            aga_fetch_words(3, 6, |_| None),
            ([0x1003, 0x1003, 0x1003, 0x1003], 14)
        );
    }

    #[test]
    fn aga_wide_fetch_checks_history_at_the_selected_word_address() {
        let addresses = core::cell::RefCell::new(alloc::vec::Vec::new());
        let (words, pointer) = aga_fetch_words(2, 0, |address| {
            addresses.borrow_mut().push(address);
            Some(0xbeef)
        });

        assert_eq!(words, [0xbeef, 0xbeef, 0, 0]);
        assert_eq!(pointer, 4);
        assert_eq!(*addresses.borrow(), [0, 0]);
    }

    #[test]
    fn aga_wide_lores_fetches_eight_planes_then_releases_the_bus() {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        let chips = &mut machine.chipset;
        chips.dmacon = 0x300;
        chips.vpos = 44;
        for (fmode, period) in [(1, 16), (2, 16), (3, 32)] {
            let pf = &mut machine.playfield;
            pf.write_window(crate::custom::DIWSTRT, 0x2c71);
            pf.write_window(crate::custom::DIWSTOP, 0x2cd1);
            pf.ddfstrt = 0x38;
            pf.ddfstop = 0xa0;
            pf.bplcon0 = 0x0211;
            pf.bplpt = [0; 8];
            pf.fmode = fmode;
            let mut line = BitplaneLine::new();
            line.dma = pf.dma_slots(chips);
            let last = 56 + 104_u16.next_multiple_of(period);
            for h in 0..227 {
                let plane = line.dma.plane(h);
                assert_eq!(
                    plane.is_some(),
                    (56..last + 8).contains(&h) && (h - 56) % period < 8
                );
                if let Some(i) = plane {
                    line.fetch(h, i, pf, machine.memory.chip_ram(), 4, |_| None);
                }
            }
            let words = if period == 32 { 20 } else { 16 };
            assert_eq!(pf.bplpt, [2 * words + 4; 8]);
            assert_eq!(line.len, words as usize);
        }
    }

    #[test]
    fn aga_superhires_uses_two_slots_per_word_and_one_modulo() {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        let chips = &mut machine.chipset;
        chips.dmacon = 0x300;
        chips.vpos = 44;
        let pf = &mut machine.playfield;
        pf.write_window(crate::custom::DIWSTRT, 0x2c71);
        pf.write_window(crate::custom::DIWSTOP, 0x2cd1);
        pf.ddfstrt = 0x30;
        pf.ddfstop = 0xd8;
        pf.bplcon0 = 0x1040;
        let mut line = BitplaneLine::new();
        line.dma = pf.dma_slots(chips);
        for h in 0..227 {
            let plane = line.dma.plane(h);
            assert_eq!(plane.is_some(), (48..224).contains(&h) && h % 2 == 1);
            if let Some(i) = plane {
                line.fetch(h, i, pf, machine.memory.chip_ram(), 4, |_| None);
            }
        }
        assert_eq!(pf.bplpt[0], 180);
        assert_eq!(line.len, 88);
    }

    // FS-UAE 3.2.35 decide_line. A Copper write below the new top
    // leaves the comparator waiting for the next field's match.
    #[test]
    fn moving_diw_start_behind_the_beam_does_not_start_dma() {
        let mut machine = Emulator::new(MemoryConfig::a500());
        let chips = &mut machine.chipset;
        chips.dmacon = 0x300;
        let mut pf = PlayfieldState::new();
        pf.write_window(crate::custom::DIWSTRT, 0x0581);
        pf.write_window(crate::custom::DIWSTOP, 0x40c1);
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

    // FS-UAE 3.2.35 custom.cpp, plffirstline and plflastline start at zero.
    // Kickstart 1.3 under NTSC enables bitplane DMA on line 4 and fetches
    // nothing until the first line of the window it has just written.
    #[test]
    fn the_window_stays_closed_until_it_is_written() {
        let mut machine = Emulator::new(MemoryConfig::a500());
        let chips = &mut machine.chipset;
        let mut pf = PlayfieldState::new();
        assert!(!pf.vertical_window(chips));
        pf.write_window(crate::custom::DIWSTRT, 0);
        assert!(pf.vertical_window(chips));
    }
}
