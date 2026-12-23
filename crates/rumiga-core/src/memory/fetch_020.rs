// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! A1200 instruction timing for ROM and Chip RAM.
//! FS-UAE 3.2.35 `newcpu.cpp` (`fill_icache020`, `fill_prefetch_020`,
//! `get_word_ce020_prefetch`). The CPU supplies the resolved next PC.

use super::{AmigaMemory, CpuBus, InstructionCache, instruction_cache::FetchMode};
use m68k::{CpuCore, CpuType};

mod opcode;
mod operand;

use opcode::{dbcc, sequential_timing, shifts_queue, stops_queue};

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

    fn short_index(&self) -> Option<bool> {
        // x_get_disp_ea_ce020 also consumes just one extension for
        // full-format, null base displacement without indirection.
        let source = self.source()?;
        Some(source.get(2)? & 1 == 0 || source.get(3)? & 0x3f == 0x10)
    }

    fn single_word_index(&mut self, clock: &mut CpuClock) -> Option<u32> {
        if !self.short_index()? {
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
    DecimalDestination(Fetch),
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
            // ABCD and SBCD read both bytes before the IRC refill
            // and eleven internal clocks (op_c108_21, op_8108_21).
            Self::DecimalDestination(irc) => {
                return (
                    ticks,
                    Self::MoveToMemory {
                        irc,
                        displacement: None,
                        internal: 11,
                    },
                );
            }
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
            | Self::DecimalDestination(_)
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

impl AmigaMemory {
    pub(super) fn program_bytes(&self, pc: u32) -> Option<&[u8]> {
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
            0x4ee8..=0x4eef | 0x4efa => (8, INTERNAL),
            0x4ef8 | 0x4ef9 => (6, 2 * INTERNAL),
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
