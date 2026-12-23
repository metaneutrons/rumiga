// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

mod devices;

// FS-UAE 3.2.35 CPUEMU_21. Install the same subroutine with
// MOVE.L #imm,abs.W on both ROM alignments. Timings include setup.
fn chip_subroutine<const N: usize>(code: &[u16], expected: [[u32; N]; 2]) {
    let (pairs, rest) = code.as_chunks::<2>();
    assert_eq!(rest, []);
    let mut rom = alloc::vec::Vec::new();
    for (i, &[hi, lo]) in pairs.iter().enumerate() {
        let address = 0x1000 + u16::try_from(i * 4).unwrap();
        rom.extend_from_slice(&[0x21fc, hi, lo, address]);
    }
    rom.extend_from_slice(&[
        0x41f8, 0x1000, // A0 points to the subroutine
        0x43f8, 0x2000, // A1 and A4 point to scratch memory
        0x49f8, 0x3000, 0x4ea8, 0, // JSR (0,A0)
        0x4e71,
    ]);
    chip_program(&rom, expected);
}

#[test]
fn a1200_absolute_arithmetic_fetches_irc_before_the_read() {
    chip_subroutine(
        &[
            0x8139, 0x0000, 0x2000, 0x9379, 0x0000, 0x2002, 0xb5b9, 0x0000, 0x2004, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 32, 28, 24, 17, 1],
            [31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 32, 28, 24, 15, 3],
        ],
    );
}

#[test]
fn a1200_displaced_source_to_brief_index() {
    chip_subroutine(
        &[
            0x7000, 0x33a9, 0x0002, 0x0004, 0x23a9, 0x0004, 0x0008, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 24, 24, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 24, 24, 15, 3],
        ],
    );
}

#[test]
fn a1200_displaced_source_to_absolute_short() {
    chip_subroutine(
        &[
            0x11e9, 0x0002, 0x3000, 0x21e9, 0x0004, 0x3004, 0x4e71, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 32, 24, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 32, 24, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_absolute_bit_test_and_indirect_set() {
    chip_subroutine(
        &[0x0838, 0x0002, 0x2000, 0x50d1, 0x51d1, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 26, 10, 8, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 26, 10, 8, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_compare_postincrements() {
    chip_subroutine(
        &[
            0x0c19, 0x0000, 0x0c59, 0x0000, 0x0c99, 0x0000, 0x0000, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 16, 16, 24, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 16, 16, 24, 15, 3],
        ],
    );
}

#[test]
fn a1200_arithmetic_brief_index_reads_before_write() {
    chip_subroutine(
        &[0x7000, 0xd1b1, 0x0800, 0x5331, 0x0001, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 24, 16, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 24, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_pc_relative_jump_stops_queue() {
    chip_subroutine(
        &[0x4efa, 0x0004, 0x4e71, 0x4e71, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 16, 0, 0, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 16, 0, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_absolute_short_load_before_branch() {
    chip_subroutine(
        &[0x1038, 0x2000, 0x6100, 0x0004, 0x4e75, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 24, 24, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 24, 24, 15, 3],
        ],
    );
}

#[test]
fn a1200_absolute_sources_for_push_copy_and_or() {
    chip_subroutine(
        &[
            0x2938, 0x2000, 0x2978, 0x2004, 0x0004, 0x1979, 0x0000, 0x2008, 0x0008, 0x8039, 0x0000,
            0x200a, 0x4e71, 0x4e75,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 16, 3, 3, 3, 27, 24, 32, 36, 20, 2, 15, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 16, 3, 4, 4, 25, 24, 32, 36, 20, 2, 13, 3,
            ],
        ],
    );
}

#[test]
fn a1200_pc_displacement_to_predecrement() {
    chip_subroutine(
        &[0x293a, 0x0004, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 32, 0, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 32, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_postincrement_source_to_absolute_short() {
    chip_subroutine(
        &[
            0x21d9, 0x3000, 0x31d9, 0x3004, 0x11d9, 0x3006, 0x4e71, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 28, 28, 28, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 28, 28, 28, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_and_pc_displacement_has_one_alu_tick() {
    chip_subroutine(
        &[
            0xc03a, 0x0004, 0xc07a, 0x0002, 0xc0ba, 0x0000, 0x4e71, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 17, 16, 24, 2, 18, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 17, 16, 24, 2, 16, 3],
        ],
    );
}

#[test]
fn a1200_cmpa_pc_and_indirect_byte_to_predecrement() {
    chip_subroutine(
        &[0xb1fa, 0x0002, 0x1911, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 18, 18, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 18, 18, 15, 3],
        ],
    );
}

#[test]
fn a1200_eori_loads_immediate_and_irc() {
    chip_subroutine(
        &[
            0x0a80, 0x55aa, 0x1234, 0x0a41, 0x0102, 0x0a02, 0x00ff, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 16, 8, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 16, 8, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_arithmetic_absolute_word() {
    chip_subroutine(
        &[
            0x0679, 0x0001, 0x0000, 0x2000, 0x0479, 0x0002, 0x0000, 0x2002, 0x4e71, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 32, 32, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 32, 32, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_long_multiply_fetches_immediate() {
    chip_subroutine(
        &[0x7401, 0x4c3c, 0x2400, 0x0000, 0xf525, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 34, 15, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 34, 13, 3],
        ],
    );
}

#[test]
fn a1200_set_condition_absolute_long() {
    chip_subroutine(
        &[0x50f9, 0x0000, 0x2000, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 16, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_bit_change_brief_index() {
    chip_subroutine(
        &[0x7000, 0x0171, 0x0000, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 8, 16, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 8, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_absolute_long_source_and_destination() {
    chip_subroutine(
        &[
            0x13f9, 0x0000, 0x2000, 0x0000, 0x3000, 0x23f9, 0x0000, 0x2002, 0x0000, 0x3004, 0x4e71,
            0x4e75,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 3, 3, 3, 27, 44, 48, 0, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 3, 4, 4, 25, 44, 48, 0, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_null_displacement_and_indexed_address_add() {
    chip_subroutine(
        &[
            0x203c, 0x0000, 0x2000, 0x2270, 0x0990, 0x7000, 0xd3f1, 0x0800, 0x4e71, 0x4e75,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 16, 20, 2, 18, 2, 15, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 16, 20, 2, 18, 2, 13, 3,
            ],
        ],
    );
}

#[test]
fn a1200_subtract_word_register_from_address() {
    chip_subroutine(
        &[0x7002, 0x92c0, 0x92c8, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 8, 0, 2, 15, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 8, 0, 2, 13, 3],
        ],
    );
}

#[test]
fn a1200_absolute_long_to_indirect() {
    chip_subroutine(
        &[0x28b9, 0x0000, 0x2000, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 24, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 24, 15, 3],
        ],
    );
}

#[test]
fn a1200_clear_long_absolute() {
    chip_subroutine(
        &[0x42b9, 0x0000, 0x2000, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 16, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_set_condition_indexed() {
    chip_subroutine(
        &[0x7000, 0x50f1, 0x0800, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 8, 8, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 8, 8, 15, 3],
        ],
    );
}

#[test]
fn a1200_add_address_word_pc_relative() {
    chip_subroutine(
        &[0xd0fa, 0x0002, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 16, 0, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 16, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_jsr_with_suppressed_base() {
    chip_subroutine(
        &[
            0x203c, 0x0000, 0x100e, 0x4eb0, 0x0990, 0x4e71, 0x4e75, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 24, 24, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 24, 24, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_long_and_absolute() {
    chip_subroutine(
        &[0x02b9, 0x1234, 0x5678, 0x0000, 0x2000, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 32, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 32, 15, 3],
        ],
    );
}

#[test]
fn a1200_movem_absolute_long() {
    chip_subroutine(
        &[
            0x48f9, 0x0003, 0x0000, 0x2002, 0x4cf9, 0x0003, 0x0000, 0x2002, 0x4e71, 0x4e75,
        ],
        [
            [33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 32, 48, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 32, 48, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_indexed_source_to_postincrement() {
    chip_subroutine(
        &[0x7000, 0x18f1, 0x0800, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 8, 16, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 8, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_divide_register_extension_resembling_a_branch() {
    chip_subroutine(
        &[0x7a02, 0x7c04, 0x4840, 0x4c45, 0x6005, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 0, 8, 48, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 0, 8, 48, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_word_to_indexed() {
    chip_subroutine(
        &[0x7000, 0x33bc, 0xffff, 0x0200, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 16, 0, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 16, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_indexed_source_to_absolute_long() {
    chip_subroutine(
        &[0x7000, 0x23f1, 0x0000, 0x0000, 0x3000, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 28, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 28, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_bit_change_absolute_long() {
    chip_subroutine(
        &[0x0879, 0x0002, 0x0000, 0x2000, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 36, 0, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 36, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_word_store_crossing_chip_longword_boundary() {
    chip_subroutine(
        &[0x5889, 0x5289, 0x49f8, 0x3003, 0x3880, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 0, 8, 16, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 0, 8, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_divide_long_immediate() {
    chip_subroutine(
        &[0x7070, 0x4c7c, 0x0800, 0x0000, 0x0060, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 54, 15, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 54, 13, 3],
        ],
    );
}

#[test]
fn a1200_movem_pc_displacement() {
    chip_subroutine(
        &[0x4cfa, 0x0003, 0x0002, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 40, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 40, 15, 3],
        ],
    );
}

#[test]
fn a1200_add_address_long_pc_relative() {
    chip_subroutine(
        &[0xd1fa, 0x0002, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 16, 2, 15, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 16, 2, 13, 3],
        ],
    );
}

#[test]
fn a1200_add_address_word_postincrement() {
    chip_subroutine(
        &[0xd0d9, 0x4e71, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 20, 0, 2, 15, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 20, 0, 2, 13, 3],
        ],
    );
}

#[test]
fn a1200_address_index_extension_resembling_a_branch() {
    chip_subroutine(
        &[0x2439, 0x0000, 0x2000, 0xd3f1, 0x6400, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 24, 12, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 24, 12, 15, 3],
        ],
    );
}

#[test]
fn a1200_decimal_predecrement_reads_both_bytes_before_prefetch() {
    chip_subroutine(
        &[0x44fc, 0x0000, 0xc909, 0xc909, 0x8909, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 10, 30, 28, 28, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 10, 30, 28, 28, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_subtract_long_postincrement() {
    chip_subroutine(
        &[0x0499, 0x0000, 0x0018, 0x4e75],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 24, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 24, 15, 3],
        ],
    );
}
