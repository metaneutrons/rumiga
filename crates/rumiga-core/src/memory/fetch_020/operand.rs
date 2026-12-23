// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! `CPUEMU_21` timing before and after the first data transfer.

use super::opcode::{
    cmpm, has_destination_extension, indexed_register_store, indirect_clear, indirect_copy,
    memory_arithmetic, predecrement_store, register_load,
};
use super::{AfterTransfer, CpuBus, CpuClock, Fetch, FetchMode, INTERNAL, MAX_OVERLAP, Pipeline};

impl CpuBus<'_> {
    // CPUEMU_21. Split at the actual data bus callback, so arbitration
    // and device events run between the head and the final prefetch.
    pub(in crate::memory) fn data_access(
        &mut self,
        pc: u32,
        clock: CpuClock,
        write: bool,
        mode: FetchMode,
    ) -> Option<(u32, AfterTransfer)> {
        let mut pipe = Pipeline {
            bus: self,
            pc,
            mode,
        };
        let source = pipe.source()?;
        let [hi, lo, ..] = source else {
            return None;
        };
        let op = u16::from_be_bytes([*hi, *lo]);

        if matches!(op & !0x40, 0x4890..=0x4897 | 0x48a0..=0x48b9 | 0x4c90..=0x4c9f | 0x4ca8..=0x4caf | 0x4cb8..=0x4cba)
        {
            return pipe.movem(op, clock, write);
        }
        if write {
            pipe.write_access(op, clock)
        } else {
            pipe.read_access(op, clock)
        }
    }
}

impl Pipeline<'_, '_> {
    fn movem(&mut self, op: u16, mut clock: CpuClock, write: bool) -> Option<(u32, AfterTransfer)> {
        let words = match op & 0x38 {
            0x30 if self.source()?.get(4)? & 1 != 0 => return None, // full extension
            0x38 => 3 + u32::from(op & 1),                          // abs.W, abs.L or (d16,PC)
            0x28 | 0x30 => 3,
            _ => 2,
        };
        let mut head = self.extensions(&mut clock, words, 0)?;
        head += clock.internal(if write { 2 } else { 6 });
        Some((
            head,
            AfterTransfer::Prefetch {
                limit: MAX_OVERLAP,
                internal: 0,
                refill: self.lookup(words, words)?,
            },
        ))
    }

    // CPUEMU_21. Account for effective-address fetches before the
    // store. Only the leading clocks can overlap preceding work.
    fn store_head(&mut self, op: u16, mut clock: CpuClock) -> Option<u32> {
        let (words, head, internal, discard) = match op {
            0x13c0..=0x13c7 | 0x23c0..=0x23cf | 0x33c0..=0x33cf => (3, 0, 4, true), // MOVE Rn,abs.L
            0x23fc => (5, 4, 4, true),          // MOVE.L #imm,abs.L
            0x13fc | 0x33fc => (4, 2, 4, true), // MOVE.B/W #imm,abs.L
            0x4230..=0x4237 | 0x4270..=0x4277 | 0x42b0..=0x42b7
                if self.source()?.get(2)? & 1 == 0 =>
            {
                (2, 4, 1, true)
            } // CLR brief indexed
            0x4239 | 0x4279 | 0x42b9 => (3, 4, 1, true), // CLR abs.L
            0x4870..=0x4877 | 0x487b if self.source()?.get(2)? & 1 == 0 => (2, 4, 2, true), // PEA brief indexed
            0x4879 => (3, 4, 2, true), // PEA abs.L
            0x4868..=0x486f | 0x4878 | 0x487a => (2, 2, 2, true), // PEA with displacement or abs.W
            0x21c0..=0x21cf => (2, 0, 2, false), // MOVE.L Rn,abs.W
            // MOVE Rn,(d8,An,Xn). Full indexed modes can fetch
            // additional displacements and indirect operands.
            _ if indexed_register_store(op) && self.source()?.get(2)? & 1 == 0 => (2, 0, 4, false),
            _ if matches!(op & 0xf1ff, 0x20bc | 0x20fc | 0x213c) => (3, 4, 2, false), // MOVE.L #imm to memory
            _ if op & 0xf1ff == 0x313c => (2, 2, 2, false), // MOVE.W #imm,-(An)
            0x4e50..=0x4e57 => (2, MAX_OVERLAP, 2, false),  // LINK.W An,#imm
            _ if op == 0x21fc || op & 0xf1ff == 0x217c => (4, 4, 2, false), // MOVE.L #imm,abs.W or (d16,An)
            0x4228..=0x422f | 0x4268..=0x426f | 0x42a8..=0x42af | 0x4238 | 0x4278 | 0x42b8 => {
                (2, 2, 1, true)
            } // CLR (d16,An) or abs.W
            _ if matches!(op & 0xf1f0, 0x1140 | 0x2140 | 0x3140) => (2, 0, 2, false), // MOVE Rn,(d16,An)
            _ if op & 0xf0f8 == 0x50e8 || op & 0xf0ff == 0x50f8 => (2, 2, 0, true), // Scc (d16,An) or abs.W
            _ if op & 0xf0f8 == 0x50f0 && self.source()?.get(2)? & 1 == 0 => (2, 4, 0, true), // Scc brief indexed
            _ if op & 0xf0ff == 0x50f9 => (3, 4, 0, true), // Scc abs.L
            _ if predecrement_store(op) => (1, MAX_OVERLAP, 2, false), // MOVE Rn,-(An)
            _ if matches!(op & 0xf1ff, 0x11bc | 0x31bc) && self.source()?.get(4)? & 1 == 0 => {
                (3, 2, 4, false)
            } // MOVE #imm,(d8,An,Xn)
            _ if matches!(op & 0xf1ff, 0x117c | 0x317c) => (3, 2, 2, false), // MOVE.W #imm,(d16,An)
            _ if matches!(op & 0xf1ff, 0x10bc | 0x30bc | 0x10fc | 0x30fc) => (2, 2, 2, false), // MOVE #imm,(An)[+]
            // MOVE Rn,(An) and MOVE Rn,(An)+.
            _ if matches!(
                op & 0xf1f0,
                0x1080 | 0x10c0 | 0x2080 | 0x20c0 | 0x3080 | 0x30c0
            ) =>
            {
                (1, MAX_OVERLAP, 1, false)
            }
            _ => return None,
        };
        clock.overlap = clock.overlap.min(head);
        let (ticks, overlap, _) = self.stream(clock, words, 0)?;
        let used = if discard { 0 } else { overlap.min(internal) };
        Some(ticks + internal - used)
    }

    fn write_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        match op {
            // The extension precedes the Line-F stack frame even
            // when the coprocessor is missing (op_f200_21).
            0xf200..=0xf23f => Some((
                self.word(&mut clock, 2, 1, 0)?,
                AfterTransfer::Branch { internal: 0 },
            )),
            0x4eb9 => {
                clock.overlap = clock.overlap.min(INTERNAL);
                Some((
                    clock.internal(2 * INTERNAL),
                    AfterTransfer::Branch { internal: 0 },
                ))
            }
            // Indexed JSR consumes the queued extension before the
            // stack write (op_4eb0_21). Memory indirect needs another read.
            0x4eb0..=0x4eb7 if self.short_index()? => {
                Some((INTERNAL, AfterTransfer::Branch { internal: 0 }))
            }
            // JSR (An), JSR (d16,An) and BSR.W have already stopped the pipeline.
            0x4e90..=0x4e97 | 0x4ea8..=0x4eaf | 0x4eba | 0x6100 => Some((
                clock.internal(INTERNAL),
                AfterTransfer::Branch { internal: 0 },
            )),
            // Privilege violation before the immediate or BSR.S.
            0x007c | 0x027c | 0x6101..=0x61fe => Some((0, AfterTransfer::Branch { internal: 0 })),
            _ => Some((self.write_head(op, clock)?, AfterTransfer::Store)),
        }
    }

    fn write_head(&mut self, op: u16, mut clock: CpuClock) -> Option<u32> {
        match op {
            0x40d0..=0x40d7 => {
                // MOVE SR,(An) can overlap the EA and IRC clocks.
                clock.overlap = clock.overlap.min(4);
                let head = clock.internal(INTERNAL);
                let head = head + self.word(&mut clock, 1, 1, head)? + clock.internal(INTERNAL);
                Some(head)
            }
            0x4850..=0x4857 => {
                let head = clock.internal(INTERNAL);
                clock.overlap = 0;
                let irc = self.word(&mut clock, 1, 1, head)?;
                Some(head + irc + INTERNAL)
            }
            _ if op & 0xf0f8 == 0x50d0 => {
                // Scc (An) consumes two EA clocks before IRC.
                let head = clock.internal(INTERNAL);
                clock.overlap = 0;
                Some(head + self.word(&mut clock, 1, 1, head)?)
            }
            _ if indirect_clear(op) => {
                clock.overlap = if op & 8 == 0 {
                    clock.overlap.min(INTERNAL)
                } else {
                    0
                };
                let head = clock.internal(INTERNAL);
                let head = head + self.word(&mut clock, 1, 1, head)? + 1;
                Some(head)
            }
            _ => self.store_head(op, clock),
        }
    }

    fn read_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        match op {
            0x4e73 => Some((0, AfterTransfer::RteProbe)),
            0x4e75 => Some((0, AfterTransfer::Branch { internal: 3 })),
            // UNLK reads the saved frame pointer, then overlaps IRC and
            // three internal clocks with the stack transfer.
            0x4e58..=0x4e5f => self.prefetch_after_read(0, 1, MAX_OVERLAP, 3),
            _ if matches!(op & 0xf1f8, 0xc108 | 0x8108) => {
                Some((0, AfterTransfer::DecimalDestination(self.lookup(1, 1)?)))
            }
            _ if cmpm(op) => self.prefetch_after_read(0, 1, MAX_OVERLAP, 6),
            _ if matches!(op >> 8, 0x00 | 0x02 | 0x04 | 0x06 | 0x08 | 0x0a | 0x0c) => {
                self.immediate_access(op, clock)
            }
            _ if matches!(op & 0xf138, 0x0110 | 0x0128 | 0x0130) || op & 0xf1ff == 0x0139 => {
                self.bit_access(op, clock)
            }
            _ if op & 0xff00 == 0x4600 && op & 0xc0 != 0xc0 => self.not_access(op, clock),
            _ if memory_arithmetic(op) && op & 0x3f == 0x39 => {
                // Absolute ALU destinations fetch the full address and IRC before
                // the read. The read covers the internal ALU tick.
                clock.overlap = clock.overlap.min(1);
                let head = clock.internal(3);
                let (ticks, _, _) = self.stream(clock, 3, head)?;
                Some((head + ticks, AfterTransfer::Store))
            }
            _ if memory_arithmetic(op) => self.arithmetic_access(op, clock),
            _ if matches!(
                op & 0xf1f8,
                0xc0d0
                    | 0xc1d0
                    | 0xc0e8
                    | 0xc1e8
                    | 0xc0f0
                    | 0xc1f0
                    | 0xd0d0
                    | 0xd0d8
                    | 0xd0e8
                    | 0xd0f0
            ) || op & 0xf1ff == 0xd0fa =>
            {
                self.multiply_or_add_address(op, clock)
            }
            _ if matches!(op >> 12, 1..=3) && !register_load(op) => self.copy_access(op, clock),
            _ => self.load_access(op, clock),
        }
    }

    fn prefetch_after_read(
        &mut self,
        head: u32,
        words: u32,
        limit: u32,
        internal: u32,
    ) -> Option<(u32, AfterTransfer)> {
        Some((
            head,
            AfterTransfer::Prefetch {
                refill: self.lookup(words, words)?,
                limit,
                internal,
            },
        ))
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
            0x0818 | 0x0c18 | 0x0c58 => (2, 2, 2),
            0x0098 | 0x0298 | 0x0498 | 0x0698 | 0x0a98 | 0x0c98 => (3, 4, 2),
            0x0838 if op == 0x0838 => (3, 4, 0), // BTST #imm,abs.W
            0x0c90 => (3, 1, 3),                 // CMPI.L #imm,(An)
            0x0cb8 if op == 0x0cb8 => (4, 6, 0), // CMPI.L #imm,abs.W
            _ if matches!(op, 0x00b9 | 0x02b9 | 0x04b9 | 0x06b9 | 0x0ab9 | 0x0cb9) => (5, 5, 3), // Long immediate,abs.L
            0x0010 | 0x0050 | 0x0210 | 0x0250 | 0x0810 | 0x0850 | 0x0890 | 0x08d0 | 0x0c10
            | 0x0c50 => (2, 1, 1),
            0x0028 | 0x0068 | 0x0228 | 0x0268 | 0x0428 | 0x0468 | 0x0628 | 0x0668 | 0x0828
            | 0x0868 | 0x08a8 | 0x08e8 | 0x0c28 | 0x0c68 => (3, 2, 2),
            0x00a8 | 0x02a8 | 0x04a8 | 0x06a8 | 0x0ca8 => (4, 4, 2),
            _ if matches!(
                op,
                0x0839
                    | 0x0879
                    | 0x08b9
                    | 0x08f9
                    | 0x0039
                    | 0x0079
                    | 0x0239
                    | 0x0279
                    | 0x0439
                    | 0x0479
                    | 0x0639
                    | 0x0679
                    | 0x0c39
                    | 0x0c79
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

    fn copy_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        match op & 0xf1ff {
            // Indexed and absolute sources can feed a push or
            // a displaced destination. Fetch the source extensions
            // before requesting the first operand slot.
            _ if matches!(op & 0xf1ff, 0x213b | 0x313b | 0x117b | 0x217b | 0x317b)
                || matches!(
                    op & 0xf1f8,
                    0x10f0
                        | 0x20f0
                        | 0x30f0
                        | 0x2130
                        | 0x3130
                        | 0x1170
                        | 0x2170
                        | 0x3170
                        | 0x11b0
                        | 0x21b0
                        | 0x31b0
                ) =>
            {
                self.copy_from_indexed(op, clock)
            }
            _ if op & 0x3f == 0x39 && matches!(op & 0x1c0, 0x80 | 0xc0 | 0x100 | 0x140) => {
                let displaced = has_destination_extension(op);
                let words = 3 + u32::from(displaced);
                Some((self.absolute_source(clock, words)?, self.copy_tail(3, op)?))
            }
            _ if matches!(op & 0xffc0, 0x13c0 | 0x23c0 | 0x33c0) => {
                self.copy_to_absolute(op, clock)
            }
            _ if displaced_copy(op) => {
                if op & 0x1c0 == 0x180 && self.source()?.get(4)? & 1 != 0 {
                    return None; // full extension
                }
                let displaced = has_destination_extension(op);
                let words = if displaced { 3 } else { 2 };
                clock.overlap = clock.overlap.min(INTERNAL);
                let head = self.word(&mut clock, words, 1, 0)?;
                Some((head, self.copy_tail(2, op)?))
            }
            _ if indirect_copy(op)
                || matches!(op & 0xfff0, 0x11d0 | 0x21d0 | 0x31d0)
                || matches!(op & 0xf1f0, 0x1150 | 0x2150 | 0x3150)
                || matches!(op & 0xf1f8, 0x1160 | 0x2160 | 0x3160) =>
            {
                let head = match op & 0x38 {
                    0x20 => clock.internal(INTERNAL), // -(An)
                    0x18 => 3,                        // (An)+
                    _ => 2 - clock.overlap.min(1),    // (An)
                };
                Some((head, self.copy_tail(1, op)?))
            }
            _ => None,
        }
    }

    fn copy_from_indexed(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        let source = self.source()?;
        if source.get(2)? & 1 != 0 || op & 0x1c0 == 0x180 && source.get(4)? & 1 != 0 {
            return None;
        }
        let displaced = has_destination_extension(op);
        let head = clock.internal(4);
        clock.overlap = 0;
        let head = head + self.word(&mut clock, 2 + u32::from(displaced), 1, head)?;
        Some((head, self.copy_tail(2, op)?))
    }

    fn absolute_source(&mut self, mut clock: CpuClock, words: u32) -> Option<u32> {
        clock.overlap = clock.overlap.min(1);
        let mut head = clock.internal(3);
        for i in 1..=2 {
            head += self.word(&mut clock, words, i, head)?;
        }
        Some(head)
    }

    fn copy_to_absolute(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        // Both words of the absolute destination and IRC
        // follow the source read, before four internal ticks.
        let (head, words) = match op & 0x3f {
            0x10..=0x17 => (2 - clock.overlap.min(1), 3),
            0x18..=0x1f => (3, 3),
            0x39 => (self.absolute_source(clock, 5)?, 5),
            0x30..=0x37 | 0x3b if self.short_index()? => {
                let ea = clock.internal(4);
                clock.overlap = 0;
                (ea + self.word(&mut clock, 4, 1, ea)?, 4)
            }
            0x28..=0x2f | 0x3a => {
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 4, 1, 0)?, 4)
            }
            _ => return None,
        };
        let reads = [
            self.lookup(words, words - 2)?,
            self.lookup(words, words - 1)?,
            self.lookup(words, words)?,
        ];
        Some((head, AfterTransfer::ReadModifyWrite { internal: 4, reads }))
    }

    fn bit_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        let head = if op & 0xf1ff == 0x0139 {
            // CPUEMU_21 op_0139 fetches both address words
            // and IRC before requesting the byte.
            clock.overlap = clock.overlap.min(1);
            {
                let ea = clock.internal(3);
                ea + self.stream(clock, 3, ea)?.0
            }
        } else if op & 0x38 == 0x10 {
            let ea = clock.internal(1);
            clock.overlap = 0;
            ea + self.word(&mut clock, 1, 1, ea)?
        } else {
            let indexed = op & 0x38 == 0x30;
            if indexed && self.source()?.get(2)? & 1 != 0 {
                return None;
            }
            clock.overlap = clock.overlap.min(if indexed { 4 } else { 2 });
            self.stream(clock, 2, 0)?.0
        };
        if op & 0xc0 == 0 {
            // BTST loads IRC before the operand read. The
            // two internal clocks are covered by that read.
            return Some((
                head,
                AfterTransfer::Prefetch {
                    refill: Fetch::Held,
                    limit: MAX_OVERLAP,
                    internal: 0,
                },
            ));
        }
        Some((head, AfterTransfer::BitSet))
    }

    fn not_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        // NOT reads before IRC and discards overlap before the write.
        let (head, words) = match op & 0x38 {
            0x10 => (2 - clock.overlap.min(1), 1),
            0x18 => (3, 1),
            0x28 => {
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 2, 1, 0)?, 2)
            }
            _ => return None,
        };
        let reads = [self.lookup(words, words)?, Fetch::Held, Fetch::Held];
        Some((head, AfterTransfer::ReadModifyWrite { internal: 1, reads }))
    }

    fn arithmetic_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        if op & 0x38 == 0x18 {
            clock.overlap = 0;
            return Some((
                INTERNAL + self.word(&mut clock, 1, 1, INTERNAL)?,
                AfterTransfer::Store,
            ));
        }
        if op & 0x38 == 0x10 {
            // (An) overlaps one EA clock, then loads IRC before
            // the read. The data transfer covers the ALU tick.
            let head = clock.internal(1);
            clock.overlap = 0;
            return Some((
                head + self.word(&mut clock, 1, 1, head)?,
                AfterTransfer::Store,
            ));
        }
        // CPUEMU_21 op_d1b0 and op_d1a8 fetch the extension and IRC
        // before the read. The read covers the internal arithmetic tick.
        let indexed = op & 0x38 == 0x30;
        if indexed && self.source()?.get(2)? & 1 != 0 {
            return None;
        }
        clock.overlap = clock.overlap.min(if indexed { 4 } else { INTERNAL });
        let (ticks, _, _) = self.stream(clock, 2, 0)?;
        Some((ticks, AfterTransfer::Store))
    }

    fn multiply_or_add_address(
        &mut self,
        op: u16,
        mut clock: CpuClock,
    ) -> Option<(u32, AfterTransfer)> {
        // The final prefetch of MULU.W/MULS.W overlaps at most
        // two of the 23 internal clocks. ADDA.W retains up to four.
        let (limit, internal) = if op >> 12 == 0xc { (2, 23) } else { (4, 2) };
        let (head, words) = match op & 0x38 {
            0x10 => (2 - clock.overlap.min(1), 1),
            0x18 => (3, 1),
            0x30 => (self.single_word_index(&mut clock)?, 2),
            _ => {
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 2, 1, 0)?, 2)
            }
        };
        self.prefetch_after_read(head, words, limit, internal)
    }

    fn load_access(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, AfterTransfer)> {
        let (head, words, internal) = match op & 0xf1ff {
            0xc03b | 0xc07b | 0xc0bb => (self.single_word_index(&mut clock)?, 2, 1), // AND (d8,PC,Xn),Dn
            0xc010..=0xc017 | 0xc050..=0xc057 | 0xc090..=0xc097 => (2 - clock.overlap.min(1), 1, 1),
            0xc018..=0xc01f | 0xc058..=0xc05f | 0xc098..=0xc09f => (3, 1, 1), // AND (An)+,Dn
            0xc028..=0xc02f | 0xc068..=0xc06f | 0xc0a8..=0xc0af | 0xc03a | 0xc07a | 0xc0ba => {
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 2, 1, 0)?, 2, 1)
            }
            // Brief indexed register load or test. The index word follows four EA
            // clocks. Full extensions require separate indirect reads.
            _ if register_load(op) && matches!(op & 0x3f, 0x30..=0x37 | 0x3b) => {
                (self.single_word_index(&mut clock)?, 2, 0)
            }
            _ if matches!(op & 0xf1f8, 0x80e8 | 0x81e8) => {
                // DIVU/DIVS.W (d16,An),Dn discard overlap after IRC.
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 2, 1, 0)?, 2, 52)
            }
            0xd1f0..=0xd1f7 => (self.single_word_index(&mut clock)?, 2, 0), // ADDA.L indexed
            0xd1d0..=0xd1d7 => (2 - clock.overlap.min(1), 1, 0),            // ADDA.L (An),An
            0x91e8..=0x91ef | 0xd1e8..=0xd1ef | 0xd1fa => {
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 2, 1, 0)?, 2, 0)
            }
            0xb1e8..=0xb1ef | 0xb1fa => {
                clock.overlap = clock.overlap.min(INTERNAL);
                (self.word(&mut clock, 2, 1, 0)?, 2, INTERNAL)
            }
            0xb1d0..=0xb1d7 => (2 - clock.overlap.min(1), 1, INTERNAL),
            0xb1e0..=0xb1e7 => (clock.internal(INTERNAL), 1, INTERNAL),
            _ => self.register_source(op, clock)?,
        };
        let refill = self.lookup(words, words)?;
        Some((head, AfterTransfer::Writeback { refill, internal }))
    }

    fn register_source(&mut self, op: u16, mut clock: CpuClock) -> Option<(u32, u32, u32)> {
        Some(match op {
            _ if (register_load(op) && op & 0x3f == 0x39)
                || matches!(op & 0xf1ff, 0xc039 | 0xc079 | 0xc0b9) =>
            {
                // AND abs.L finishes one ALU tick after the final prefetch.
                let internal = u32::from(op >> 12 == 0xc);
                clock.overlap = clock.overlap.min(1);
                let mut head = clock.internal(3);
                head += self.extensions(&mut clock, 3, head)?;
                (head, 3, internal)
            }
            _ if register_load(op) => match op & 0x3f {
                0x10..=0x17 => (2 - clock.overlap.min(1), 1, 0), // (An)
                0x18..=0x1f => (3, 1, 0),                        // (An)+
                0x20..=0x27 => (clock.internal(INTERNAL), 1, 0), // -(An)
                0x28..=0x2f | 0x38 | 0x3a => {
                    // (d16,An), absolute short or (d16,PC)
                    clock.overlap = clock.overlap.min(INTERNAL);
                    (self.word(&mut clock, 2, 1, 0)?, 2, 0)
                }
                _ => return None,
            },
            _ => return None,
        })
    }
}

// MOVE (d16,An),(d16,An) or (An)+. A PC-relative
// source has the same extension and data transfer order.
fn displaced_copy(op: u16) -> bool {
    matches!(
        op & 0xf1ff,
        0x10ba
            | 0x20ba
            | 0x30ba
            | 0x10fa
            | 0x20fa
            | 0x30fa
            | 0x213a
            | 0x313a
            | 0x2138
            | 0x3138
            | 0x1178
            | 0x2178
            | 0x3178
            | 0x217a
            | 0x317a
    ) || matches!(
        op & 0xf1f8,
        0x1168
            | 0x2168
            | 0x3168
            | 0x11a8
            | 0x21a8
            | 0x31a8
            | 0x11e8
            | 0x21e8
            | 0x31e8
            | 0x2128
            | 0x3128
            | 0x10a8
            | 0x20a8
            | 0x30a8
            | 0x10e8
            | 0x20e8
            | 0x30e8
    )
}
