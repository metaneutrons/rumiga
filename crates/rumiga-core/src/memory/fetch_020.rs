// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! A1200 instruction timing for ROM and Chip RAM.
//! FS-UAE 3.2.35 `newcpu.cpp` (`fill_icache020`, `fill_prefetch_020`,
//! `get_word_ce020_prefetch`). The CPU supplies the resolved next PC.

use super::{AmigaMemory, CpuBus, InstructionCache, instruction_cache::FetchMode};
use m68k::{CpuCore, CpuType};

mod operand;

const INTERNAL: u32 = 2;
pub(super) const FAST_READ: u32 = 3;
const OVERLAP: u32 = FAST_READ - INTERNAL;
pub(super) const COLOUR: u32 = 4;
// A single bus transfer can overlap more than the four prefetched
// words on a cache hit. Bound restored credit by the raster line budget.
const MAX_OVERLAP: u32 = crate::events::LINE_CLOCKS as u32 * COLOUR;

/// Alignment of CPU transfers and the raster clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuClock {
    /// CPU cycles elapsed within the current raster base clock.
    pub phase: u32,
    /// CPU tick within a colour clock at the end of reset prefetch.
    pub origin: u32,
    /// Internal clocks still covered by recent bus activity.
    pub overlap: u32,
    /// The next program read can overlap the last data transfer.
    pub data_overlap: bool,
}

pub(super) fn is_020(cpu: CpuType) -> bool {
    matches!(cpu, CpuType::M68020 | CpuType::M68EC020)
}

impl CpuClock {
    pub(crate) fn valid(self, cpu: CpuType) -> bool {
        if !is_020(cpu) {
            return self == Self::default();
        }
        self.phase < 2
            && self.origin < COLOUR
            && self.overlap <= MAX_OVERLAP
            && (!self.data_overlap || self.overlap != 0)
    }

    // The raster starts when reset prefetch completes. The CPU clock is
    // free-running, so whole timestamps can coincide on either side of HSYNC.
    pub(crate) fn timestamp(self, raster: u64) -> u64 {
        raster + u64::from(self.phase == 1 && self.origin % 2 == 1)
    }

    pub(super) fn retire(&mut self, ticks: u32, overlap: u32, data: bool) -> u32 {
        let elapsed = ticks + self.phase;
        self.phase = elapsed % 2;
        self.overlap = overlap.min(MAX_OVERLAP);
        self.data_overlap = data && overlap != 0;
        elapsed / 2
    }

    pub(super) fn internal(&mut self, clocks: u32) -> u32 {
        let wait = clocks.saturating_sub(self.overlap);
        self.overlap = self.overlap.saturating_sub(clocks);
        wait
    }

    // FS-UAE fill_icache020 and do_cycles_ce020_internal. Each word costs
    // two internal clocks. Only the first refill after a data transfer
    // retains its unused clocks. Later refills replace the previous credit.
    fn fetch(&mut self, cost: u32) -> u32 {
        if cost != 0 {
            self.overlap = cost + if self.data_overlap { self.overlap } else { 0 };
            self.data_overlap = false;
        }
        self.internal(INTERNAL) + cost
    }

    // fill_prefetch_020 reads two longwords, then loads IRC. A low
    // word target may shift the queue and request a third longword.
    pub(super) fn refill(
        &mut self,
        target: u32,
        shift: bool,
        mut read: impl FnMut(u32, u32) -> u32,
    ) -> u32 {
        let first = self.fetch(read(target, 0));
        let second = self.fetch(read(target + 4, first));
        let irc = self.fetch(if shift {
            read(target + 8, first + second)
        } else {
            0
        });
        first + second + irc
    }
}

// A cache lookup determines whether the bus is needed. The slot is
// granted only when execution reaches that word, possibly after data DMA.
#[derive(Clone, Copy)]
pub(super) enum Fetch {
    Held,
    Rom,
    Chip,
}

impl Fetch {
    fn cost(self, bus: &mut CpuBus<'_>, clock: CpuClock, ticks: u32) -> u32 {
        match self {
            Self::Held => 0,
            Self::Rom => FAST_READ,
            Self::Chip => bus.chip_slot_020(clock, ticks),
        }
    }
}

struct Pipeline<'a, 'b> {
    bus: &'a mut CpuBus<'b>,
    pc: u32,
    mode: FetchMode,
}

impl Pipeline<'_, '_> {
    fn source(&self) -> Option<&[u8]> {
        self.bus.devices.memory.program_bytes(self.pc)
    }

    fn lookup(&mut self, words: u32, word: u32) -> Option<Fetch> {
        let bytes = self.source()?;
        if !fetches(self.pc, bytes, words, word)? {
            return Some(Fetch::Held);
        }
        let offset = word * 2 + 6;
        bytes.get(offset as usize..)?.get(..4)?;
        let memory = &mut *self.bus.devices.memory;
        Some(
            if !memory.instruction_cache.miss(self.pc + offset, self.mode) {
                Fetch::Held
            } else if self.pc < super::CHIP_WINDOW_END {
                Fetch::Chip
            } else {
                Fetch::Rom
            },
        )
    }

    fn word(&mut self, clock: &mut CpuClock, words: u32, word: u32, ticks: u32) -> Option<u32> {
        let read = self.lookup(words, word)?;
        Some(clock.fetch(read.cost(self.bus, *clock, ticks)))
    }

    fn brief_index(&mut self, clock: &mut CpuClock) -> Option<u32> {
        if self.source()?.get(2)? & 1 != 0 {
            return None;
        }
        let ea = clock.internal(4);
        clock.overlap = 0;
        Some(ea + self.word(clock, 2, 1, ea)?)
    }

    fn extensions(&mut self, clock: &mut CpuClock, words: u32, start: u32) -> Option<u32> {
        let mut ticks = 0;
        for word in 1..words {
            ticks += self.word(clock, words, word, start + ticks)?;
        }
        Some(ticks)
    }

    // Memory-to-memory MOVE reads its source before fetching any
    // destination displacement. Both fetches can overlap the read.
    fn copy_tail(&mut self, source_words: u32, op: u16) -> Option<AfterTransfer> {
        let displaced = has_destination_extension(op);
        let indexed = op & 0x1c0 == 0x180;
        let words = source_words + u32::from(displaced);
        let displacement = if displaced {
            Some(self.lookup(words, source_words)?)
        } else {
            None
        };
        Some(AfterTransfer::MoveToMemory {
            displacement,
            internal: if indexed { 4 } else { 2 },
            irc: self.lookup(words, words)?,
        })
    }

    // CPUEMU_21 immediate logic, compares and bit operations fetch
    // both the immediate and the address extensions before the operand.
    fn immediate_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        let (words, limit, internal) = match op & 0xfff8 {
            0x0818 => (2, 2, 2),
            0x0c90 => (3, 1, 3),                 // CMPI.L #imm,(An)
            0x0cb8 if op == 0x0cb8 => (4, 6, 0), // CMPI.L #imm,abs.W
            0x0cb8 if op == 0x0cb9 => (5, 5, 3), // CMPI.L #imm,abs.L
            0x0010 | 0x0050 | 0x0210 | 0x0250 | 0x0810 | 0x0c10 | 0x0c50 => (2, 1, 1),
            0x0028 | 0x0068 | 0x0228 | 0x0268 | 0x0428 | 0x0468 | 0x0628 | 0x0668 | 0x0828
            | 0x0868 | 0x08a8 | 0x08e8 | 0x0c28 | 0x0c68 => (3, 2, 2),
            0x00a8 | 0x02a8 | 0x04a8 | 0x06a8 | 0x0ca8 => (4, 4, 2),
            _ if matches!(
                op,
                0x0839 | 0x08b9 | 0x08f9 | 0x0039 | 0x0239 | 0x0c39 | 0x0c79
            ) =>
            {
                (4, 3, 3)
            }
            _ => return None,
        };
        clock.overlap = clock.overlap.min(limit);
        let mut head = clock.internal(internal);
        head += self.extensions(&mut clock, words, head)?;
        let refill = self.lookup(words, words)?;
        let tail = match op & 0xffc0 {
            0x0800 => AfterTransfer::Writeback {
                refill,
                internal: INTERNAL,
            }, // BTST
            0x0c00 | 0x0c40 | 0x0c80 => AfterTransfer::Writeback {
                refill,
                internal: 0,
            },
            _ => {
                let alu = if op >> 8 == 8 { 4 } else { 1 };
                AfterTransfer::ReadModifyWrite {
                    internal: alu,
                    reads: [refill, Fetch::Held, Fetch::Held],
                }
            }
        };
        Some((head, tail))
    }

    fn stream(&mut self, mut clock: CpuClock, words: u32, start: u32) -> Option<(u32, u32, bool)> {
        let mut ticks = self.extensions(&mut clock, words, start)?;
        ticks += self.word(&mut clock, words, words, start + ticks)?;
        Some((ticks, clock.overlap, clock.data_overlap))
    }
}

// Extension words belong to this instruction. Only inspect opcodes
// once the queue reaches the following instruction.
fn fetches(pc: u32, source: &[u8], words: u32, word: u32) -> Option<bool> {
    if (pc + 2 * word) & 2 == 0 {
        return Some(false);
    }
    let after = source.get((words * 2) as usize..)?.get(..4)?;
    match words - word {
        0 => shifts_queue(after),
        1 => Some(!stops_queue(u16::from_be_bytes([after[0], after[1]]))),
        _ => Some(true),
    }
}

#[derive(Clone, Copy)]
pub(super) enum AfterTransfer {
    Store,
    RteProbe,
    RteFrame {
        format_addr: u32,
    },
    BitSet,
    ReadModifyWrite {
        internal: u32,
        reads: [Fetch; 3],
    },
    MoveToMemory {
        internal: u32,
        displacement: Option<Fetch>,
        irc: Fetch,
    },
    Writeback {
        refill: Fetch,
        internal: u32,
    },
    Prefetch {
        limit: u32,
        refill: Fetch,
        internal: u32,
    },
    Branch {
        internal: u32,
    },
}

impl AfterTransfer {
    pub(super) fn next(
        self,
        bus: &mut CpuBus<'_>,
        initial: CpuClock,
        ticks: u32,
        overlap: u32,
    ) -> (u32, Self) {
        let delay = match self {
            Self::ReadModifyWrite { internal, reads } => {
                let mut elapsed = 0;
                for read in reads {
                    elapsed += read.cost(bus, initial, ticks + elapsed);
                }
                elapsed + internal
            }
            Self::BitSet => 4_u32.saturating_sub(overlap),
            Self::MoveToMemory {
                displacement,
                irc,
                internal,
            } => {
                let mut clock = CpuClock {
                    overlap,
                    data_overlap: true,
                    ..CpuClock::default()
                };
                let mut delay =
                    displacement.map_or(0, |read| clock.fetch(read.cost(bus, initial, ticks)));
                delay += clock.fetch(irc.cost(bus, initial, ticks + delay));
                delay + clock.internal(internal)
            }
            _ => return (ticks, self),
        };
        (ticks + delay, Self::Store)
    }

    pub(super) fn finish(
        self,
        bus: &mut CpuBus<'_>,
        clock: &mut CpuClock,
        ticks: u32,
        overlap: u32,
    ) -> Option<u32> {
        match self {
            Self::RteProbe
            | Self::RteFrame { .. }
            | Self::BitSet
            | Self::Branch { .. }
            | Self::ReadModifyWrite { .. }
            | Self::MoveToMemory { .. } => None,
            Self::Store => Some(clock.retire(ticks, overlap, true)),
            Self::Writeback { refill, internal } => {
                // A Chip RAM read covers IRC's two internal clocks.
                let extra = refill.cost(bus, *clock, ticks);
                Some(clock.retire(ticks + extra + internal, 0, false))
            }
            Self::Prefetch {
                refill,
                limit,
                internal,
            } => {
                clock.overlap = overlap;
                clock.data_overlap = true;
                let mut extra = clock.fetch(refill.cost(bus, *clock, ticks));
                clock.overlap = clock.overlap.min(limit);
                extra += clock.internal(internal);
                Some(clock.retire(ticks + extra, clock.overlap, clock.data_overlap))
            }
        }
    }
}

fn dbcc(op: u16) -> bool {
    op & 0xf0f8 == 0x50c8
}

// One- and two-word branches stop the pipeline on the next word.
fn stops_queue(op: u16) -> bool {
    matches!(op, 0x4e73 | 0x4e75 | 0x4eba)
        || matches!(op & 0xfff8, 0x4e90 | 0x4ea8 | 0x4ed0 | 0x4ee8)
        || dbcc(op)
        || op >> 12 == 6 && op & 0xff != 0xff
}

// Determine how many aligned longwords are available for the
// refill before charging any bus transfers or changing cache tags.
pub(super) fn refill_shift(pc: u32, bytes: &[u8]) -> Option<bool> {
    let line = bytes.get(..8)?;
    let shift = pc & 2 != 0 && shifts_queue(&line[2..])?;
    if shift {
        bytes.get(..12)?;
    }
    Some(shift)
}

fn predecrement_store(op: u16) -> bool {
    op & 0xf1f8 == 0x1100 || matches!(op & 0xf1f0, 0x2100 | 0x3100)
}

// MOVE/MOVEA to registers, TST, OR, CMP, SUB and ADD share the effective
// address phase and discard outstanding bus credit on writeback.
// CPUEMU_21 op_1010, op_4a10, op_8010, op_9010, op_b010 and op_d010 families.
fn register_load(op: u16) -> bool {
    matches!(op & 0xf1c0, 0x1000 | 0x2000 | 0x2040 | 0x3000 | 0x3040)
        || op & 0xc0 != 0xc0
            && (op & 0xff00 == 0x4a00 || matches!(op & 0xf100, 0x8000 | 0x9000 | 0xb000 | 0xd000))
}

// CLR (An), (An)+ and -(An) each use a single instruction word.
fn indirect_clear(op: u16) -> bool {
    matches!(op, 0x4210..=0x4227 | 0x4250..=0x4267 | 0x4290..=0x42a7)
}

// Register-indirect copies with no extension words.
fn indirect_copy(op: u16) -> bool {
    matches!(op & 0xf1b0, 0x1090 | 0x2090 | 0x3090)
        || matches!(op & 0xf1f0, 0x2110 | 0x3110)
        || matches!(op & 0xf1f8, 0x1120 | 0x2120 | 0x3120)
}

// Displaced and brief indexed MOVE destinations add one word.
fn has_destination_extension(op: u16) -> bool {
    matches!(op & 0x1c0, 0x140 | 0x180)
}

fn indexed_register_store(op: u16) -> bool {
    matches!(op & 0xf1f0, 0x1180 | 0x2180 | 0x3180)
}

fn cmpm(op: u16) -> bool {
    op & 0xf138 == 0xb108 && op & 0xc0 != 0xc0
}

fn memory_arithmetic(op: u16) -> bool {
    matches!(op & 0x38, 0x10 | 0x18 | 0x28)
        && op & 0xc0 != 0xc0
        && (op >> 12 == 5 || matches!(op & 0xf100, 0x8100 | 0x9100 | 0xb100 | 0xc100 | 0xd100))
}

// A low-word target shifts the two-longword queue when IRC is loaded.
// A branch already in the pipe inhibits the third read. Decline ambiguous
// extension words rather than decoding them as opcodes.
fn shifts_queue(words: &[u8]) -> Option<bool> {
    let first = u16::from_be_bytes([words[0], words[1]]);
    if stops_queue(first) || matches!(first, 0x4eb9 | 0x4ef9 | 0x4efb | 0x4ef0..=0x4ef7) {
        return Some(false);
    }
    let next = u16::from_be_bytes([words[2], words[3]]);
    if !stops_queue(next) {
        return Some(true);
    }
    if has_extension(first) {
        return Some(true);
    }
    if memory_arithmetic(first) && matches!(first & 0x38, 0x10 | 0x18)
        || first & 0xf138 == 0x0110
        || indirect_copy(first) || cmpm(first) || register_load(first) && matches!(first & 0x38, 0x10 | 0x18 | 0x20)
        || indirect_clear(first)
        || matches!(first & 0xfff8, 0x4e58 | 0x40c0 | 0x46c0) // UNLK, MOVE from/to SR
        || first & 0xf1f8 == 0xb1d0 // CMPA.L (An)
        || matches!(first & 0xf1f8, 0xc000 | 0xc040 | 0xc080 | 0xb1c0 | 0xb1c8 | 0xc140 | 0xc148 | 0x0100 | 0x0140 | 0x0180 | 0x01c0 | 0xc010 | 0xc050 | 0xc090 | 0xd0d0 | 0xd1d0 | 0xc018 | 0xc058 | 0xc098)
        || swap_or_extend(u32::from(first))
        || register_shift(u32::from(first))
        || simple_register_op(u32::from(first))
        || predecrement_store(first)
        || matches!(first & 0xf1f0, 0x1080 | 0x10c0 | 0x2080 | 0x20c0 | 0x3080 | 0x30c0 | 0xb1e0)
    {
        Some(false)
    } else {
        None
    }
}

fn has_extension(first: u16) -> bool {
    // A single-word instruction lets the pipeline see the branch.
    // Extension words that resemble branches must not stop prefetch.
    first == 0x21fc
        || indexed_register_store(first)
        || register_load(first) && matches!(first & 0x3f, 0x28..=0x3c)
        || matches!(first & 0xf1ff, 0x41f8..=0x41fa)
        || matches!(
            first & 0xfff8,
            0x0800
                | 0x0840
                | 0x0880
                | 0x08c0
                | 0x4890
                | 0x48a0
                | 0x4c90
                | 0x4c98
                | 0x4ca8
                | 0x48d0
                | 0x48e0
                | 0x4cd0
                | 0x4cd8
                | 0x4ce8
        )
}

fn swap_or_extend(op: u32) -> bool {
    matches!(op & 0xfff8, 0x4840 | 0x4880 | 0x48c0 | 0x49c0)
}

fn register_shift(op: u32) -> bool {
    op >> 12 == 0xe && op & 0xc0 != 0xc0
}

// Single-word register operations with only IRC to fetch.
fn simple_register_op(op: u32) -> bool {
    op == 0x4e71 || op & 0xf100 == 0x7000 || matches!(op & 0xfff8, 0x4200 | 0x4240 | 0x4280 | 0x4400 | 0x4440 | 0x4480 | 0x4600 | 0x4640 | 0x4680 | 0x4a00 | 0x4a40 | 0x4a80)
        || matches!(op & 0xf138, 0x9100 | 0xd100) && op & 0xc0 != 0xc0 // SUBX / ADDX Dn,Dm
        || op & 0xf138 == 0xb100 && op & 0xc0 != 0xc0 // EOR Dn,Dm
        || op & 0xf0f8 == 0x50c0 // Scc Dn
        || op & 0xf030 == 0x5000 && op & 0xc0 != 0xc0 // ADDQ / SUBQ
        || matches!(op & 0xf1f0, 0x1000 | 0x2000 | 0x2040 | 0x3000 | 0x3040) // MOVE / MOVEA
        || matches!(op & 0xf1f0, 0x91c0 | 0xd1c0) // SUBA.L / ADDA.L
        || matches!(op & 0xf130, 0x8000 | 0x9000 | 0xb000 | 0xd000) && op & 0xc0 != 0xc0
}

// CPUEMU_21 limits overlap separately on entry and after IRC.
// MULU/S.W can hide only two of its 23 internal ticks behind
// the last fetch, even when the chip bus held it up longer.
fn sequential_timing(op: u32) -> Option<(u32, u32, u32, u32)> {
    Some(match op & 0xf1ff {
        _ if matches!(op, 0x4c00..=0x4c07) => (2, MAX_OVERLAP, 28, MAX_OVERLAP), // MULL
        _ if matches!(op, 0x4c40..=0x4c47) => (2, MAX_OVERLAP, 48, MAX_OVERLAP), // DIVL
        _ if matches!(op, 0x0800..=0x0807) => (2, MAX_OVERLAP, 2, MAX_OVERLAP),
        _ if matches!(op, 0x0840..=0x0847 | 0x0880..=0x0887 | 0x08c0..=0x08c7 | 0x4e7a | 0x4e7b) => {
            (2, MAX_OVERLAP, 4, MAX_OVERLAP)
        }
        0xc000..=0xc007 | 0xc040..=0xc047 | 0xc080..=0xc087 => (1, 0, 0, 2), // AND Dn,Dm
        _ if swap_or_extend(op) || matches!(op, 0x4e60..=0x4e6f) => {
            (1, MAX_OVERLAP, 2, MAX_OVERLAP)
        } // SWAP, EXT or MOVE USP
        _ if register_shift(op) => {
            // CPUEMU_21: the operation and count source select
            // the internal tail, independent of the operand size.
            let tail = match op & 0x38 {
                0x08 => 2,         // immediate logical shift
                0x10 | 0x30 => 10, // rotate through extend
                0x38 => 6,         // register rotate
                _ => 4,
            };
            (1, MAX_OVERLAP, tail, MAX_OVERLAP)
        }
        0x0100..=0x0107 | 0xd0c0..=0xd0cf | 0xb1c0..=0xb1cf | 0xc140..=0xc14f | 0xc188..=0xc18f => {
            (1, MAX_OVERLAP, 2, MAX_OVERLAP)
        }
        _ if matches!(op, 0x007c | 0x027c) => (2, MAX_OVERLAP, 0, MAX_OVERLAP), // ORI/ANDI to SR
        _ if op & 0xfff8 == 0x40c0 => (1, MAX_OVERLAP, 2, MAX_OVERLAP),         // MOVE SR,Dn
        _ if op & 0xfff8 == 0x46c0 => (1, 0, 6, 0),                             // MOVE Dn,SR
        _ if op == 0x46fc => (2, 0, 6, 0),                                      // MOVE.W #imm,SR
        _ => return operand_timing(op),
    })
}

fn operand_timing(op: u32) -> Option<(u32, u32, u32, u32)> {
    Some(match op & 0xf1ff {
        0x103c | 0x303c | 0x307c => (2, 2, 0, 0),
        0x203c | 0x207c => (3, 4, 0, 0),
        0xd0fc => (2, 0, 2, MAX_OVERLAP),          // ADDA.W #imm,An
        0x90fc | 0xb0fc => (2, 0, 2, 0),           // SUBA.W / CMPA.W #imm,An
        0x41f0..=0x41f7 => (2, 6, 0, MAX_OVERLAP), // LEA brief indexed
        0x803c | 0x807c | 0x903c | 0x907c | 0xb03c | 0xb07c | 0xd03c | 0xd07c => (2, 0, 0, 0), // OR, SUB, CMP, ADD #imm,Dn
        0x90bc | 0xb0bc | 0xd0bc | 0xd1fc => (3, 0, 0, 0), // SUB/CMP/ADD/ADDA.L immediate
        0xb1fc => (3, 0, 2, 0),                            // CMPA.L #imm,An
        0xc0c0..=0xc0c7 | 0xc1c0..=0xc1c7 => (1, 0, 23, 2), // MULU/MULS.W Dn,Dm
        0x80c0..=0x80c7 | 0x81c0..=0x81c7 => (1, MAX_OVERLAP, 52, MAX_OVERLAP), // DIVU/DIVS.W Dn,Dm
        0x80fc | 0x81fc => (2, 0, 52, 0),                  // DIVU/DIVS.W #imm,Dn
        0xc0fc | 0xc1fc => (2, 0, 23, 2),                  // MULU/MULS.W #imm,Dn
        0xc0bc => (3, 0, 1, 0),                            // AND.L #imm,Dn
        0x0140..=0x0147 | 0x0180..=0x0187 | 0x01c0..=0x01c7 => (1, MAX_OVERLAP, 4, MAX_OVERLAP),
        0xc03c | 0xc07c => (2, 0, 1, 0), // AND.B/W #imm,Dn
        // Byte and word immediates use one extension word.
        _ if matches!(op & 0xffb8, 0x0000 | 0x0200 | 0x0400 | 0x0600 | 0x0c00)
            || matches!(op & 0xf1ff, 0x41e8..=0x41ef | 0x41f8 | 0x41fa) =>
        {
            (2, 4, 0, MAX_OVERLAP)
        }
        _ if matches!(op, 0x0280..=0x0287 | 0x0480..=0x0487 | 0x0680..=0x0687 | 0x0c80..=0x0c87)
            || op & 0xf1ff == 0x41f9 =>
        {
            (3, 6, 0, MAX_OVERLAP)
        }
        _ if simple_register_op(op) => (1, MAX_OVERLAP, 0, MAX_OVERLAP),
        _ => return None,
    })
}

impl AmigaMemory {
    fn program_bytes(&self, pc: u32) -> Option<&[u8]> {
        if self.stock_020() && !self.overlay && pc < super::CHIP_WINDOW_END {
            self.chip_ram.get(pc as usize..)
        } else {
            self.main_rom(pc)
        }
    }

    pub(crate) fn reset_clock(&mut self, cpu: &mut CpuCore) -> CpuClock {
        if !is_020(cpu.cpu_type) {
            return CpuClock::default();
        }
        self.instruction_cache = InstructionCache::default();
        self.instruction_cache.control(cpu);
        let mut clock = CpuClock::default();
        if let Some(ticks) = self.refill(cpu.pc, &mut clock, FetchMode::from(&*cpu)) {
            // The common raster timeline starts at RESET_FETCH_CLOCKS.
            // FS-UAE counts the first E-clock from before the ROM refill.
            if self.config.gayle_cia_decode {
                let reference = super::RESET_FETCH_CLOCKS * 2 - u64::from(ticks);
                let cia = self.cia.get_mut();
                cia.sync_bus(reference, crate::cia::E_CLOCK_020);
                cia.timer_phase = cia.bus_phase;
            }
            clock.origin = ticks % COLOUR;
        }
        clock
    }
}

impl CpuBus<'_> {
    // FS-UAE set_68020_compa uses four CPU cycles per colour clock.
    // The scanline runner advances in half-colour clocks.
    pub(super) fn elapsed(
        &mut self,
        cpu: &mut CpuCore,
        clock: &mut CpuClock,
        nominal: u32,
        mode: FetchMode,
        interrupted: Option<u32>,
    ) -> u32 {
        if !is_020(cpu.cpu_type) {
            return nominal;
        }
        if let Some((ticks, overlap, data)) =
            self.sequential(cpu, *clock, mode, interrupted.unwrap_or(cpu.pc))
        {
            return clock.retire(ticks, overlap, data);
        }
        let mut next = *clock;
        if let Some(ticks) = self.devices.memory.branch_head(cpu, &mut next, interrupted)
            && let Some(elapsed) =
                self.refill_target(interrupted.unwrap_or(cpu.pc), mode, clock, next, ticks)
        {
            return elapsed;
        }
        clock.retire(nominal.saturating_sub(clock.overlap.min(OVERLAP)), 0, false)
    }

    fn sequential(
        &mut self,
        cpu: &mut CpuCore,
        mut clock: CpuClock,
        mode: FetchMode,
        next_pc: u32,
    ) -> Option<(u32, u32, bool)> {
        let op = cpu.ir;
        // STOP consumes the queued SR word without refilling, then
        // spends six internal ticks before polling for an interrupt.
        if op == 0x4e72
            && next_pc == cpu.ppc.wrapping_add(4)
            && self.devices.memory.program_bytes(cpu.ppc).is_some()
        {
            return Some((clock.internal(8), 0, false));
        }
        let (words, head, internal, tail_limit) = sequential_timing(op)?;
        if next_pc.checked_sub(cpu.ppc)? != words * 2 {
            return None;
        }
        clock.overlap = clock.overlap.min(head);
        let mut pipe = Pipeline {
            bus: self,
            pc: cpu.ppc,
            mode,
        };
        // MOVEC writes CACR between fetching its extension and IRC.
        if op == 0x4e7b
            && u16::from_be_bytes(pipe.source()?.get(2..4)?.try_into().ok()?) & 0x0fff == 2
        {
            let mut ticks = pipe.word(&mut clock, 2, 1, 0)?;
            pipe.bus.devices.memory.instruction_cache.control(cpu);
            pipe.mode = FetchMode::from(&*cpu);
            ticks += pipe.word(&mut clock, 2, 2, ticks)?;
            ticks += clock.internal(internal);
            return Some((ticks, clock.overlap, clock.data_overlap));
        }
        let (ticks, overlap, data) = pipe.stream(clock, words, 0)?;
        let overlap = overlap.min(tail_limit);
        let remaining = overlap.saturating_sub(internal);
        Some((
            ticks + internal.saturating_sub(overlap),
            remaining,
            data && remaining != 0,
        ))
    }
}

impl AmigaMemory {
    // JMP consumes the address words already in the stopped queue
    // before arbitrating for the target, whether it is in ROM or RAM.
    fn jump_head(&self, cpu: &CpuCore, clock: &mut CpuClock) -> Option<u32> {
        let (limit, ticks) = match cpu.ir {
            0x4ed0..=0x4ed7 => (6, INTERNAL),
            0x4ee8..=0x4eef => (8, INTERNAL),
            0x4ef9 => (6, 2 * INTERNAL),
            0x4ef0..=0x4ef7 | 0x4efb if self.program_bytes(cpu.ppc)?.get(2)? & 1 == 0 => {
                (0, INTERNAL)
            }
            _ => return None,
        };
        clock.overlap = clock.overlap.min(limit);
        Some(clock.internal(ticks))
    }

    // JMP, DBcc and Bcc preserve A7. A stack change here indicates an
    // exception, unless we explicitly received the pre-interrupt PC.
    fn branch_head(
        &self,
        cpu: &CpuCore,
        clock: &mut CpuClock,
        interrupted: Option<u32>,
    ) -> Option<u32> {
        if interrupted.is_none() && cpu.dar_save[15] != cpu.dar[15] {
            return None;
        }
        let op = u16::try_from(cpu.ir).ok()?;
        if let Some(ticks) = self.jump_head(cpu, clock) {
            return Some(ticks);
        }
        if !(dbcc(op) || op >> 12 == 6 && op >> 8 != 0x61 && op & 0xff != 0xff) {
            return None;
        }
        let extension = if dbcc(op) || op.to_be_bytes()[1] == 0 {
            INTERNAL
        } else {
            0
        };
        self.program_bytes(cpu.ppc)?.get(..4)?;
        Some(clock.internal(extension))
    }

    // fill_prefetch_020 issues two aligned longword reads before IRC.
    // A held word or cache hit pays only the internal clocks, which a
    // preceding data access can already have covered.
    pub(super) fn refill(&mut self, pc: u32, clock: &mut CpuClock, mode: FetchMode) -> Option<u32> {
        if pc & 1 != 0 {
            return None;
        }
        let target = pc & !3;
        let shift = refill_shift(pc, self.main_rom(target)?)?;
        Some(clock.refill(target, shift, |addr, _| {
            if self.instruction_cache.miss(addr, mode) {
                FAST_READ
            } else {
                0
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{CpuClock, FetchMode};
    use crate::{emulator::Emulator, memory::MemoryConfig};

    #[test]
    fn only_charge_rom_refills_without_exception_entry() {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        let cpu = &mut machine.cpu;
        let memory = &mut machine.memory;
        let start = memory.rom_base();
        cpu.ppc = start + 6;
        cpu.pc = start;
        cpu.ir = 0x51c8;
        cpu.dar_save = cpu.dar;
        let mut clock = CpuClock::default();
        assert_eq!(memory.branch_head(cpu, &mut clock, None), Some(2));
        assert_eq!(
            memory.refill(cpu.pc, &mut clock, FetchMode::default()),
            Some(7)
        );
        assert_eq!(memory.refill(0x100, &mut clock, FetchMode::default()), None);
        cpu.ppc = 0x100;
        assert_eq!(memory.branch_head(cpu, &mut clock, None), None);
        memory.overlay = false;
        assert_eq!(
            memory.branch_head(cpu, &mut CpuClock::default(), None),
            Some(2)
        );
        cpu.ppc = start + 6;
        cpu.dar[15] = cpu.dar[15].wrapping_sub(8);
        assert_eq!(memory.branch_head(cpu, &mut clock, None), None);
    }
}
