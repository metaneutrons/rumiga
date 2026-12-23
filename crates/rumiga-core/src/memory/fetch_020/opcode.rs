// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Instruction lengths, queue shifts and internal timing in FS-UAE 3.2.35 `CPUEMU_21`.

use super::MAX_OVERLAP;

pub(super) fn dbcc(op: u16) -> bool {
    op & 0xf0f8 == 0x50c8
}

// One- and two-word branches stop the pipeline on the next word.
pub(super) fn stops_queue(op: u16) -> bool {
    matches!(op, 0x4e73 | 0x4e75 | 0x4eba | 0x4ef8 | 0x4efa)
        || matches!(op & 0xfff8, 0x4e90 | 0x4ea8 | 0x4ed0 | 0x4ee8)
        || dbcc(op)
        || op >> 12 == 6 && op & 0xff != 0xff
}

pub(super) fn predecrement_store(op: u16) -> bool {
    op & 0xf1f8 == 0x1100 || matches!(op & 0xf1f0, 0x2100 | 0x3100)
}

// MOVE/MOVEA to registers, TST, OR, CMP, SUB and ADD share the effective
// address phase and discard outstanding bus credit on writeback.
// CPUEMU_21 op_1010, op_4a10, op_8010, op_9010, op_b010 and op_d010 families.
pub(super) fn register_load(op: u16) -> bool {
    matches!(op & 0xf1c0, 0x1000 | 0x2000 | 0x2040 | 0x3000 | 0x3040)
        || op & 0xc0 != 0xc0
            && (op & 0xff00 == 0x4a00 || matches!(op & 0xf100, 0x8000 | 0x9000 | 0xb000 | 0xd000))
}

// CLR (An), (An)+ and -(An) each use a single instruction word.
pub(super) fn indirect_clear(op: u16) -> bool {
    matches!(op, 0x4210..=0x4227 | 0x4250..=0x4267 | 0x4290..=0x42a7)
}

// Register-indirect copies with no extension words.
pub(super) fn indirect_copy(op: u16) -> bool {
    matches!(op & 0xf1b0, 0x1090 | 0x2090 | 0x3090)
        || matches!(op & 0xf1f0, 0x1110 | 0x2110 | 0x3110)
        || matches!(op & 0xf1f8, 0x1120 | 0x2120 | 0x3120)
}

// Displaced, brief indexed and absolute short MOVE destinations add one word.
pub(super) fn has_destination_extension(op: u16) -> bool {
    matches!(op & 0x1c0, 0x140 | 0x180) || op & 0xfc0 == 0x1c0
}

pub(super) fn indexed_register_store(op: u16) -> bool {
    matches!(op & 0xf1f0, 0x1180 | 0x2180 | 0x3180)
}

pub(super) fn cmpm(op: u16) -> bool {
    op & 0xf138 == 0xb108 && op & 0xc0 != 0xc0
}

pub(super) fn memory_arithmetic(op: u16) -> bool {
    (matches!(op & 0x38, 0x10 | 0x18 | 0x28 | 0x30) || op & 0x3f == 0x39)
        && op & 0xc0 != 0xc0
        && (op >> 12 == 5 || matches!(op & 0xf100, 0x8100 | 0x9100 | 0xb100 | 0xc100 | 0xd100))
}

// A low-word target shifts the two-longword queue when IRC is loaded.
// A branch already in the pipe inhibits the third read. Decline ambiguous
// extension words rather than decoding them as opcodes.
pub(super) fn shifts_queue(words: &[u8]) -> Option<bool> {
    let first = u16::from_be_bytes([words[0], words[1]]);
    if stops_queue(first)
        || matches!(first, 0x4eb0..=0x4eb7 | 0x4eb9 | 0x4ef9 | 0x4efb | 0x4ef0..=0x4ef7)
    {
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
        || first & 0xf0f8 == 0x50d0 // Scc (An)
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
        || matches!(first & 0xf1f8,0xd0f0|0xd1f0) // ADDA indexed
        || memory_arithmetic(first) && matches!(first & 0x38, 0x28 | 0x30 | 0x38)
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
                | 0x4c00 | 0x4c40 // MULL / DIVL register pair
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
pub(super) fn sequential_timing(op: u32) -> Option<(u32, u32, u32, u32)> {
    Some(match op & 0xf1ff {
        _ if op == 0x4c7c => (4, MAX_OVERLAP, 48, MAX_OVERLAP), // DIVL #imm
        _ if op == 0x4c3c => (4, MAX_OVERLAP, 28, MAX_OVERLAP), // MULL #imm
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
        _ if op == 0x44fc => (2, 0, 2, 0),                                      // MOVE.W #imm,CCR
        _ if op == 0x46fc => (2, 0, 6, 0),                                      // MOVE.W #imm,SR
        _ => return operand_timing(op),
    })
}

fn operand_timing(op: u32) -> Option<(u32, u32, u32, u32)> {
    Some(match op & 0xf1ff {
        0x103c | 0x303c | 0x307c => (2, 2, 0, 0),
        0x203c | 0x207c => (3, 4, 0, 0),
        0x90c0..=0x90cf => (1, MAX_OVERLAP, 2, MAX_OVERLAP), // SUBA.W Rn,An
        0xd0fc => (2, 0, 2, MAX_OVERLAP),                    // ADDA.W #imm,An
        0x90fc | 0xb0fc => (2, 0, 2, 0),                     // SUBA.W / CMPA.W #imm,An
        0x41f0..=0x41f7 => (2, 6, 0, MAX_OVERLAP),           // LEA brief indexed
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
        _ if matches!(
            op & 0xffb8,
            0x0000 | 0x0200 | 0x0400 | 0x0600 | 0x0a00 | 0x0c00
        ) || matches!(op & 0xf1ff, 0x41e8..=0x41ef | 0x41f8 | 0x41fa) =>
        {
            (2, 4, 0, MAX_OVERLAP)
        }
        _ if matches!(op, 0x0280..=0x0287 | 0x0480..=0x0487 | 0x0680..=0x0687 | 0x0a80..=0x0a87 | 0x0c80..=0x0c87)
            || op & 0xf1ff == 0x41f9 =>
        {
            (3, 6, 0, MAX_OVERLAP)
        }
        _ if simple_register_op(op) => (1, MAX_OVERLAP, 0, MAX_OVERLAP),
        _ => return None,
    })
}
