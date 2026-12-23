// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! FS-UAE 3.2.35 `newcpu.cpp`, `fill_icache020` and `flush_cpu_caches`.
//! Tags model bus occupancy only. The interpreter still fetches live
//! instruction bytes, including after writes to cached Chip RAM.

use m68k::{CACR_CEI, CACR_CI, CACR_EI, CACR_FI, CpuCore};

// Neither an aligned address nor a valid supervisor tag. Address zero
// is a valid instruction fetch when the ROM overlay is off.
const EMPTY: u32 = u32::MAX;

/// Bus-visible state of the 68020 instruction cache.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionCache {
    /// Aligned address of the last longword fetched. `u32::MAX` means empty.
    pub held: u32,
    /// Direct-mapped lines. Bit zero distinguishes supervisor fetches.
    pub tags: [u32; 64],
}

impl Default for InstructionCache {
    fn default() -> Self {
        Self {
            held: EMPTY,
            tags: [EMPTY; 64],
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct FetchMode {
    allocate: bool,
    supervisor: bool,
}

impl From<&CpuCore> for FetchMode {
    fn from(cpu: &CpuCore) -> Self {
        Self {
            allocate: cpu.cacr & (CACR_EI | CACR_FI) == CACR_EI,
            supervisor: cpu.is_supervisor(),
        }
    }
}

impl FetchMode {
    pub(super) fn with_sr(self, sr: u16) -> Self {
        Self {
            supervisor: sr & 0x2000 != 0,
            ..self
        }
    }
}

impl InstructionCache {
    const fn index(addr: u32) -> usize {
        (addr as usize >> 2) & 63
    }

    pub(super) fn valid(&self, base: u32, chip_size: u32) -> bool {
        let mapped = |addr: u32| {
            (addr < chip_size || (base..super::ROM_END).contains(&addr)) && addr.is_multiple_of(4)
        };
        (self.held == EMPTY || mapped(self.held))
            && self
                .tags
                .iter()
                .enumerate()
                .all(|(index, &tag)| tag == EMPTY || mapped(tag & !1) && Self::index(tag) == index)
    }

    pub(super) fn control(&mut self, cpu: &mut CpuCore) {
        self.held = EMPTY;
        if cpu.cacr_pending_ops & CACR_CI != 0 {
            self.tags.fill(EMPTY);
        } else if cpu.cacr_pending_ops & CACR_CEI != 0 {
            self.tags[Self::index(cpu.caar)] = EMPTY;
        }
        cpu.cacr_pending_ops &= !(CACR_CI | CACR_CEI);
    }

    pub(super) fn miss(&mut self, addr: u32, mode: FetchMode) -> bool {
        debug_assert_eq!(addr & 3, 0);
        if self.held == addr {
            return false;
        }
        self.held = addr;
        let tag = addr | u32::from(mode.supervisor);
        let line = &mut self.tags[Self::index(addr)];
        if *line == tag {
            return false;
        }
        if mode.allocate {
            *line = tag;
        }
        true
    }
}
