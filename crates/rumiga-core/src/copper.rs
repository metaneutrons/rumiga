// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Copper coprocessor emulation.
//!
//! The Copper is a simple coprocessor that executes a list of instructions
//! synchronised to the video beam. It supports three instructions: MOVE
//! (write a register), WAIT (wait for beam position), and SKIP (conditionally
//! skip the next instruction).

#[cfg(test)]
use alloc::vec::Vec;

use crate::blitter::ChipRamRead;

/// Execution state of the Copper coprocessor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CopperExecState {
    /// Copper is idle (DMA disabled or waiting forever).
    #[default]
    Idle,
    /// Fetching the first instruction word.
    FetchFirst,
    /// Fetching the second instruction word.
    FetchSecond,
    /// Executing the decoded instruction.
    Execute,
    /// Waiting for the first Copper DMA slot after the `VBlank` strobe.
    Restart,
    /// Dummy read following a Copper-initiated list jump.
    JumpRead,
    /// Load the selected list pointer on the second strobe slot.
    JumpLoad,
    /// Free slot between a WAIT or SKIP fetch and the first comparison.
    CompareDelay,
    /// CPU jump while the Copper is waiting. The first slot stays free.
    WaitJump,
    /// Discard the old list word without claiming a transfer.
    WaitLoad,
}

/// Action produced by the Copper on a given cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopperAction {
    /// Copper MOVE: write `value` to custom register at `offset`.
    WriteRegister {
        /// Register offset from `$DFF000`.
        offset: u16,
        /// Value to write.
        value: u16,
    },
}

/// Copper coprocessor state.
#[derive(Clone, Debug)]
pub struct CopperState {
    /// Copper list 1 pointer.
    pub cop1lc: u32,
    /// Copper list 2 pointer.
    pub cop2lc: u32,
    /// Newly set INTREQ bits awaiting propagation to the CPU.
    pub irq_mask: u16,
    /// Base clocks remaining until Paula presents these bits on IPL.
    pub irq_delay: u8,
    /// Current program counter.
    pub pc: u32,
    /// First instruction word (fetched).
    pub ir1: u16,
    /// Second instruction word (fetched).
    pub ir2: u16,
    /// Current execution state.
    pub state: CopperExecState,
    /// Copper DMA enabled.
    pub enabled: bool,
    /// OCS `COPCON.CDANG` permits writes to blitter registers at `$40`–`$7F`.
    pub danger: bool,
}

impl Default for CopperState {
    fn default() -> Self {
        Self::new()
    }
}

impl CopperState {
    /// Create a new Copper in its initial (idle) state.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            cop1lc: 0,
            cop2lc: 0,
            irq_mask: 0,
            irq_delay: 0,
            pc: 0,
            ir1: 0,
            ir2: 0,
            state: CopperExecState::Idle,
            enabled: false,
            danger: false,
        }
    }

    pub(crate) fn advance_ipl(&mut self, clocks: u32) {
        self.irq_delay = self
            .irq_delay
            .saturating_sub(u8::try_from(clocks).unwrap_or(u8::MAX));
        if self.irq_delay == 0 {
            self.irq_mask = 0;
        }
    }

    /// Reset the Copper to its initial state, loading PC from `cop1lc`.
    pub fn reset(&mut self) {
        self.pc = self.cop1lc;
        self.ir1 = 0;
        self.ir2 = 0;
        self.state = CopperExecState::FetchFirst;
    }

    /// Called on vertical blank — restarts execution from `cop1lc`.
    pub fn restart_vertical_blank(&mut self) {
        self.state = CopperExecState::Restart;
    }

    pub(crate) fn write_list_pointer(&mut self, offset: u16, value: u16, ram_len: usize) {
        use crate::custom;
        let pointer = match offset {
            custom::COP1LCH | custom::COP1LCL => &mut self.cop1lc,
            custom::COP2LCH | custom::COP2LCL => &mut self.cop2lc,
            _ => return,
        };
        let address = if matches!(offset, custom::COP1LCH | custom::COP2LCH) {
            (*pointer & 0xffff) | (u32::from(value) << 16)
        } else {
            (*pointer & 0xffff_0000) | u32::from(value & !1)
        };
        *pointer = address
            & u32::try_from(ram_len)
                .expect("chip RAM address space")
                .wrapping_sub(1);
    }

    /// Set the Copper list 1 address from high and low words.
    pub fn set_cop1lc(&mut self, high: u16, low: u16) {
        self.cop1lc = (u32::from(high) << 16) | u32::from(low);
    }

    /// Set the Copper list 2 address from high and low words.
    pub fn set_cop2lc(&mut self, high: u16, low: u16) {
        self.cop2lc = (u32::from(high) << 16) | u32::from(low);
    }

    /// Strobe: restart execution from `cop1lc`.
    pub fn strobe_cop1(&mut self) {
        self.pc = self.cop1lc;
        self.state = CopperExecState::FetchFirst;
    }

    /// Strobe: restart execution from `cop2lc`.
    pub fn strobe_cop2(&mut self) {
        self.pc = self.cop2lc;
        self.state = CopperExecState::FetchFirst;
    }

    /// Execute one Copper DMA cycle.
    ///
    /// Reads instruction words directly from `chip_ram` (the Copper can only
    /// access chip RAM). Returns a [`CopperAction`] when the Copper wants to
    /// write a custom register.
    pub fn cycle(&mut self, chip_ram: &[u8], vpos: u16, hpos: u16) -> Option<CopperAction> {
        let mut read = |address| Self::read_word(chip_ram, address);
        self.cycle_with(vpos, hpos, &mut read)
    }

    fn cycle_with(
        &mut self,
        vpos: u16,
        hpos: u16,
        read_word: &mut impl FnMut(u32) -> u16,
    ) -> Option<CopperAction> {
        if !self.enabled {
            return None;
        }

        match self.state {
            CopperExecState::Idle => {}
            CopperExecState::Restart => {
                self.reset();
            }
            CopperExecState::JumpRead => {
                self.pc = self.pc.wrapping_add(2);
                self.state = CopperExecState::JumpLoad;
            }
            CopperExecState::WaitJump => {
                self.state = CopperExecState::WaitLoad;
            }
            CopperExecState::JumpLoad | CopperExecState::WaitLoad => {
                if self.ir1 & 0x1fe == crate::custom::COPJMP1 {
                    self.strobe_cop1();
                } else {
                    self.strobe_cop2();
                }
            }
            CopperExecState::FetchFirst => {
                self.ir1 = read_word(self.pc);
                self.pc = self.pc.wrapping_add(2);
                self.state = CopperExecState::FetchSecond;
            }
            CopperExecState::FetchSecond => {
                self.ir2 = read_word(self.pc);
                self.pc = self.pc.wrapping_add(2);
                self.state = CopperExecState::Execute;
            }
            CopperExecState::CompareDelay => {
                self.state = CopperExecState::Execute;
            }
            CopperExecState::Execute => return self.execute(vpos, hpos, false),
        }
        None
    }

    #[cfg(test)]
    /// FS-UAE custom.cpp: a MOVE takes effect on its second fetch.
    /// WAIT and SKIP use a separate comparison slot.
    pub(crate) fn dma_slot(
        &mut self,
        ram: &[u8],
        vpos: u16,
        hpos: u16,
        busy: bool,
    ) -> Option<CopperAction> {
        let mut read = |address| Self::read_word(ram, address);
        self.dma_slot_with(vpos, hpos, false, busy, &mut read)
    }

    /// Execute a Copper DMA slot against the chip RAM word visible at `clock`.
    pub(crate) fn dma_slot_at(
        &mut self,
        ram: &ChipRamRead<'_>,
        vpos: u16,
        hpos: u16,
        long: bool,
        busy: bool,
        clock: u64,
    ) -> Option<CopperAction> {
        let mut read = |address| ram.read_word(address, clock);
        self.dma_slot_with(vpos, hpos, long, busy, &mut read)
    }

    fn dma_slot_with(
        &mut self,
        vpos: u16,
        hpos: u16,
        long: bool,
        busy: bool,
        read_word: &mut impl FnMut(u32) -> u16,
    ) -> Option<CopperAction> {
        // FS-UAE copper_cant_read2 / update_copper: on a 227-slot line
        // slot 224 is claimed without a fetch. The Copper retries at 225.
        // A 228-slot line has no odd remainder and fetches at 224 and 226.
        if !long && hpos == crate::chipset::HPOS_MAX - 2 {
            return None;
        }
        if self.state == CopperExecState::Execute {
            // FS-UAE update_copper tests WAIT against the incremented
            // position while checking bus availability at the old one.
            return self.execute(vpos, hpos + 2, busy);
        }
        let second = self.state == CopperExecState::FetchSecond;
        self.cycle_with(vpos, hpos, read_word);
        if !second || self.state != CopperExecState::Execute {
            return None;
        }
        if self.ir1 & 1 != 0 {
            // COP_wait_in2 / COP_skip_in2 tests bus availability
            // without claiming a transfer or comparing the beam.
            self.state = CopperExecState::CompareDelay;
            return None;
        }
        if matches!(
            self.ir1 & 0x1fe,
            crate::custom::COPJMP1 | crate::custom::COPJMP2
        ) {
            self.state = CopperExecState::JumpRead;
            return None;
        }
        self.execute(vpos, hpos, busy)
    }

    pub(crate) fn clock_slot(h: u16, long: bool) -> bool {
        h.is_multiple_of(2) || !long && h == crate::chipset::HPOS_MAX - 1
    }

    pub(crate) fn wants_bus(&self, hpos: u16, long: bool) -> bool {
        self.enabled
            && Self::clock_slot(hpos, long)
            && hpos < crate::chipset::HPOS_MAX + u16::from(long)
            && !matches!(
                self.state,
                CopperExecState::Idle
                    | CopperExecState::Execute
                    | CopperExecState::CompareDelay
                    | CopperExecState::WaitJump
                    | CopperExecState::WaitLoad
            )
    }

    /// Read a big-endian word from chip RAM at `address`.
    /// The copper can only access chip RAM; addresses wrap within chip RAM size.
    const fn read_word(chip_ram: &[u8], address: u32) -> u16 {
        if chip_ram.is_empty() {
            return 0;
        }

        let addr = (address as usize) % chip_ram.len();
        if addr + 1 < chip_ram.len() {
            u16::from_be_bytes([chip_ram[addr], chip_ram[addr + 1]])
        } else {
            0
        }
    }

    /// Execute the decoded instruction pair (IR1/IR2).
    fn execute(&mut self, vpos: u16, hpos: u16, busy: bool) -> Option<CopperAction> {
        if self.ir1 & 1 == 0 {
            // MOVE instruction
            // FS-UAE custom.cpp test_copper_dangerous. An illegal
            // destination stops the list until another strobe.
            let offset = self.ir1 & 0x01FE;
            let minimum = if self.danger { 0x40 } else { 0x80 };
            if offset < minimum {
                self.state = CopperExecState::Idle;
                return None;
            }
            self.state = CopperExecState::FetchFirst;
            Some(CopperAction::WriteRegister {
                offset,
                value: self.ir2,
            })
        } else {
            // WAIT or SKIP
            let target_v = (self.ir1 >> 8) & 0xFF;
            // WinUAE custom.cpp, coppercomp: compare in colour clocks.
            // Bit zero selects the instruction and is absent from both operands.
            let target_h = self.ir1 & 0xFE;
            let vmask = (self.ir2 >> 8) | 0x80;
            let hmask = self.ir2 & 0xFE;
            let is_skip = self.ir2 & 1 != 0;

            let beam_v = vpos & vmask;
            let wait_v = target_v & vmask;
            // Vertical priority: if beam is past target vertically, pass immediately
            let beam_reached =
                beam_v > wait_v || (beam_v == wait_v && (hpos & hmask) >= (target_h & hmask));
            let condition_met = beam_reached && (!busy || self.ir2 & 0x8000 != 0);

            if is_skip {
                self.state = CopperExecState::FetchFirst;
                if condition_met {
                    self.pc = self.pc.wrapping_add(4);
                }
            } else if condition_met {
                // WAIT: condition met, advance
                self.state = CopperExecState::FetchFirst;
            }
            // else: WAIT stays in Execute state (keep waiting)
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        blitter::{BlitterState, ChipRamRead},
        custom,
    };

    /// Build chip RAM with a copper list at address 0.
    fn make_chip_ram(instructions: &[(u16, u16)]) -> Vec<u8> {
        let mut ram = Vec::new();
        for &(w1, w2) in instructions {
            ram.extend_from_slice(&w1.to_be_bytes());
            ram.extend_from_slice(&w2.to_be_bytes());
        }
        ram
    }

    fn enabled_copper(chip_ram: &[(u16, u16)]) -> (CopperState, Vec<u8>) {
        let ram = make_chip_ram(chip_ram);
        let mut copper = CopperState::new();
        copper.enabled = true;
        copper.state = CopperExecState::FetchFirst;
        (copper, ram)
    }

    // FS-UAE 3.2.35 update_copper passes through COP_wait_in2 even
    // when the beam is already past the requested position.
    #[test]
    fn satisfied_wait_needs_two_free_slots_before_the_next_fetch() {
        let (mut copper, ram) = enabled_copper(&[(0x0c01, 0xfffe), (0x0180, 0x123)]);
        for h in [170, 172, 174, 176] {
            copper.dma_slot(&ram, 275, h, false);
            if h >= 172 {
                assert_eq!(copper.pc, 4);
                assert_eq!(copper.wants_bus(h + 2, false), h == 176);
            }
        }
        copper.dma_slot(&ram, 275, 178, false);
        assert_eq!(copper.pc, 6);
    }

    // FS-UAE copper_cant_read2 and update_copper with maxhpos 228. The
    // even slots continue up to the refresh slot.
    #[test]
    fn long_line_has_no_odd_copper_slot() {
        let (mut copper, ram) = enabled_copper(&[(0x180, 0xabc)]);
        let mut read = |address| CopperState::read_word(&ram, address);
        assert!(!CopperState::clock_slot(225, true));
        assert!(copper.wants_bus(224, true));
        assert_eq!(copper.dma_slot_with(255, 224, true, false, &mut read), None);
        assert_eq!(copper.pc, 2);
        assert!(copper.wants_bus(226, true));
        assert_eq!(
            copper.dma_slot_with(255, 226, true, false, &mut read),
            Some(CopperAction::WriteRegister {
                offset: 0x180,
                value: 0xabc
            })
        );
    }

    // FS-UAE copper_cant_read2, A500 PAL line with an odd slot count.
    #[test]
    fn last_copper_read_retries_on_the_odd_slot_before_refresh() {
        let (mut copper, ram) = enabled_copper(&[(0x180, 0xabc)]);
        for h in [222, 224] {
            assert!(copper.wants_bus(h, false));
            assert_eq!(copper.dma_slot(&ram, 255, h, false), None);
            assert_eq!(copper.pc, 2);
        }
        assert!(copper.wants_bus(225, false));
        assert_eq!(
            copper.dma_slot(&ram, 255, 225, false),
            Some(CopperAction::WriteRegister {
                offset: 0x180,
                value: 0xabc
            })
        );
        assert_eq!(copper.pc, 4);
        assert!(!copper.wants_bus(226, false));
    }

    #[test]
    fn move_writes_correct_register_and_value() {
        // MOVE COLOR00 ($180), value $0ABC
        let (mut copper, ram) = enabled_copper(&[(0x0180, 0x0ABC)]);

        // Fetch first word
        assert_eq!(copper.cycle(&ram, 0, 0), None);
        // Fetch second word
        assert_eq!(copper.cycle(&ram, 0, 0), None);
        // Execute
        let action = copper.cycle(&ram, 0, 0);
        assert_eq!(
            action,
            Some(CopperAction::WriteRegister {
                offset: 0x0180,
                value: 0x0ABC,
            })
        );
    }

    #[test]
    fn empty_chip_ram_reads_as_zero() {
        let mut copper = CopperState::new();
        copper.enabled = true;
        copper.state = CopperExecState::FetchFirst;

        assert_eq!(copper.cycle(&[], 0, 0), None);
        assert_eq!(copper.ir1, 0);
    }

    #[test]
    fn move_blocked_when_offset_below_40_and_no_danger() {
        // MOVE to $02E (COPCON), should be blocked
        let (mut copper, ram) = enabled_copper(&[(0x002E, 0x0002)]);

        copper.cycle(&ram, 0, 0); // fetch first
        copper.cycle(&ram, 0, 0); // fetch second
        let action = copper.cycle(&ram, 0, 0);
        assert_eq!(action, None);
    }

    #[test]
    fn ocs_blocks_copcon_even_with_danger() {
        let (mut copper, ram) = enabled_copper(&[(0x002E, 0x0002)]);
        copper.danger = true;

        copper.cycle(&ram, 0, 0);
        copper.cycle(&ram, 0, 0);
        let action = copper.cycle(&ram, 0, 0);
        assert_eq!(action, None);
        assert_eq!(copper.state, CopperExecState::Idle);
    }

    #[test]
    fn wait_blocks_until_beam_matches() {
        // WAIT for vpos=100, hpos=0, full masks
        let ir1: u16 = (100 << 8) | 1;
        let ir2: u16 = (0x7F << 8) | (0x7F << 1); // WAIT (bit 0 = 0)
        let (mut copper, ram) = enabled_copper(&[(ir1, ir2)]);

        copper.cycle(&ram, 0, 0); // fetch first
        copper.cycle(&ram, 0, 0); // fetch second

        // Execute at vpos=50 — should stay waiting
        assert_eq!(copper.cycle(&ram, 50, 0), None);
        assert_eq!(copper.state, CopperExecState::Execute);

        // Execute at vpos=100 — should pass
        assert_eq!(copper.cycle(&ram, 100, 0), None);
        assert_eq!(copper.state, CopperExecState::FetchFirst);
    }

    #[test]
    fn wait_passes_when_beam_already_past() {
        // WAIT for vpos=50, hpos=10
        let ir1: u16 = (50 << 8) | 0x0A | 1;
        let ir2: u16 = (0x7F << 8) | (0x7F << 1);
        let (mut copper, ram) = enabled_copper(&[(ir1, ir2)]);

        copper.cycle(&ram, 0, 0); // fetch first
        copper.cycle(&ram, 0, 0); // fetch second

        // Beam is already past (vpos=200, hpos=50)
        assert_eq!(copper.cycle(&ram, 200, 50), None);
        assert_eq!(copper.state, CopperExecState::FetchFirst);
    }

    #[test]
    fn end_of_list_never_completes() {
        // End of copper list: WAIT $FFFF/$FFFE
        let (mut copper, ram) = enabled_copper(&[(0xFFFF, 0xFFFE)]);

        copper.cycle(&ram, 0, 0); // fetch first
        copper.cycle(&ram, 0, 0); // fetch second

        // The beam never reaches $FE on line 255, including at the
        // previous incorrect half-width match ($7F).
        for hpos in 0..227 {
            assert_eq!(copper.cycle(&ram, 255, hpos), None);
            assert_eq!(copper.state, CopperExecState::Execute);
        }

        assert_eq!(copper.cycle(&ram, 311, 113), None);
        assert_eq!(copper.state, CopperExecState::Execute);
    }

    #[test]
    fn skip_advances_pc_when_condition_met() {
        // SKIP if vpos >= 0, hpos >= 0 (always true), then a MOVE
        let ir1: u16 = 1;
        let ir2: u16 = (0x7F << 8) | (0x7F << 1) | 1; // SKIP (bit 0 = 1)
        // Second instruction (should be skipped): MOVE COLOR00
        let (mut copper, ram) = enabled_copper(&[(ir1, ir2), (0x0180, 0x0FFF)]);

        copper.cycle(&ram, 10, 10); // fetch first
        copper.cycle(&ram, 10, 10); // fetch second

        let pc_before = copper.pc;
        assert_eq!(copper.cycle(&ram, 10, 10), None); // execute SKIP
        assert_eq!(copper.state, CopperExecState::FetchFirst);
        assert_eq!(copper.pc, pc_before + 4); // skipped one instruction
    }

    #[test]
    fn vertical_blank_restart_waits_for_dma() {
        let mut copper = CopperState::new();
        copper.set_cop1lc(0x0000, 0x1000);
        copper.pc = 0x5000;
        copper.state = CopperExecState::Execute;

        copper.restart_vertical_blank();
        copper.cycle(&[], 0, 0);
        assert_eq!(copper.pc, 0x5000);
        copper.enabled = true;
        copper.cycle(&[], 0, 0);

        assert_eq!(copper.pc, 0x0000_1000);
        assert_eq!(copper.state, CopperExecState::FetchFirst);
    }

    #[test]
    fn projected_copper_reads_the_word_before_a_spilled_blitter_write() {
        let mut ram = alloc::vec![0; 0x200];
        ram[0x20..0x24].copy_from_slice(&[0x01, 0x80, 0x0a, 0xbc]);
        ram[0x100..0x102].copy_from_slice(&[0xff, 0xff]);

        let mut blitter = BlitterState::new();
        blitter.bltcon0 = 0x09f0;
        blitter.bltapt = 0x100;
        blitter.bltdpt = 0x20;
        blitter.start_legacy_size_blit(0x41);
        blitter.advance(&mut ram, true, false, 10, Some(500));
        assert_eq!(&ram[0x20..0x22], &[0xff, 0xff]);

        let reads = ChipRamRead::projected(&ram, &blitter);
        let mut copper = CopperState::new();
        copper.enabled = true;
        copper.state = CopperExecState::FetchFirst;
        copper.pc = 0x20;
        assert_eq!(copper.dma_slot_at(&reads, 44, 0, false, false, 454), None);
        assert_eq!(
            copper.dma_slot_at(&reads, 44, 2, false, false, 458),
            Some(CopperAction::WriteRegister {
                offset: custom::COLOR00,
                value: 0x0abc,
            })
        );
    }
}
