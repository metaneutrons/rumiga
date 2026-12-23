// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

#[test]
fn a1200_displacement_read_splits_at_chip_longword_boundary() {
    let ticks = rom_steps(
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x2238, 4, 0x2c41, 0x0801, 0,
            0x6604, // MOVE.L 4.W,D1 / MOVEA / BTST / BNE
            0xd2ae, 0x26, // ADD.L ($26,A6),D1 takes two word transfers
            0x4681, 0x6602, 0x7001, 0x7201, 0x4e71, 0x4e72, 0x2700,
        ],
        11,
    );
    assert_eq!(ticks, [33, 40, 9, 2, 6, 8, 17, 2, 7, 3, 1]);
}

#[test]
fn a1200_indexed_address_and_memory_to_memory_transfers() {
    let mut machine = rom_machine(
        0x102,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x327c, 0x1000, 0x7404, 0x2f0b, 0x47f1,
            0x2800, 0x248b, // LEA (A1,D2.L),A3 / MOVE.L A3,(A2)
            0x26d1, 0x2229, 4, 0x9280, 0x2681, // MOVE.L (A1),(A3)+
            0x91a8, 4, 0x265f, 0x9cfc, 0xfffc, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 15),
        [31, 40, 3, 3, 12, 3, 9, 16, 12, 3, 9, 20, 15, 7, 2]
    );
    assert_eq!(machine.memory.read_long(0), 0x1004);
}

#[test]
fn a1200_pc_relative_read_precedes_displacement_and_movem_stores() {
    for (start, expected) in [
        (0x100, [33, 40, 3, 15, 12, 31, 29, 12, 7, 3, 1]),
        (0x102, [31, 40, 3, 15, 12, 28, 31, 13, 8, 1, 3]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x3c7c, 0x400, 0x3d7a, 0xfffe, 0x22,
                0x3d4a, 0x28, // MOVE.W (-2,PC),($22,A6)
                0x48ee, 7, 0x32, 0x48ee, 7, 0x42, // MOVEM.L D0-D2,(d16,A6)
                0x0cb8, 0, 1, 0, 0x6602, 0x7000, 0x7601, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.memory.read_word(0x422), 0x3d7a);
    }
}

#[test]
fn a1200_displaced_arithmetic_splits_the_long_read_only() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7201, 0x5268, 2, // ADDQ.W
            0x53a8, 6, 0xd3a8, 6, // SUBQ.L and ADD.L across a longword boundary
            0x4a10, 0x4a50, 0x4a28, 3, 0x7401,
        ],
        [
            [33, 40, 3, 0, 19, 28, 28, 11, 9, 12, 3],
            [31, 40, 3, 3, 20, 28, 28, 8, 11, 12, 2],
        ],
    );
}

#[test]
fn a1200_move_from_displacement_prefetches_before_destination_store() {
    chip_program(
        &[
            0x43f8, 0x1000, 0x45f8, 0x2000, 0x4bf9, 0xf8, 0x100, 0x136d, 1, 3, 0x236d, 6,
            6, // MOVE.B/L from ROM to Chip RAM
            0x24e9, 6, 0x7401, // MOVE.L 6(A1),(A2)+
        ],
        [
            [33, 40, 3, 3, 5, 15, 16, 28, 3],
            [31, 40, 3, 4, 7, 16, 20, 28, 0],
        ],
    );
}

#[test]
fn a1200_indirect_byte_stores_and_predecrement_loads() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7203, 0x10c1, 0x1081, 0x10bc, 2, 0x4a10, 0x4a18, 0xd060, 0x7401,
        ],
        [
            [33, 40, 3, 0, 11, 8, 12, 11, 9, 11, 2],
            [31, 40, 3, 3, 8, 12, 12, 8, 15, 9, 3],
        ],
    );
}

#[test]
fn a1200_indirect_copies_arbitrate_both_operands() {
    chip_program(
        &[
            0x41f9, 0xf8, 0x100, 0x43f8, 0x1000, 0x45f8, 0x2000, 0x3290, 0x2491, 0x12d8, 0x12d8,
            0x32d8, 0x24d9, 0x7401,
        ],
        [
            [33, 40, 3, 4, 4, 15, 16, 16, 16, 16, 20, 3],
            [31, 40, 6, 4, 4, 12, 20, 16, 16, 16, 24, 0],
        ],
    );
}

#[test]
fn a1200_movem_indirect_and_displaced_split_each_unaligned_long() {
    for (addr, expected) in [
        (
            0x1000,
            [[33, 40, 3, 46, 33, 44, 3, 0], [31, 40, 3, 47, 31, 44, 0, 3]],
        ),
        (
            0x1002,
            [[33, 40, 3, 86, 57, 84, 3, 0], [31, 40, 3, 87, 55, 84, 0, 3]],
        ),
    ] {
        chip_program(
            &[
                0x41f8, addr, 0x4cd0, 0x003e, // MOVEM.L (A0),D1-D5
                0x4ce8, 0x0007, 4, // MOVEM.L 4(A0),D0-D2
                0x4cd8, 0x001f, 0x4e71, 0x4e71,
            ],
            expected,
        );
    }
}

#[test]
fn a1200_postincrement_source_and_brief_indexed_movem() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f8, 0x2000, 0x7002, 0x3358, 14, 0x43e9,
            16, // MOVE.W (A0)+,14(A1) / LEA
            0x48f1, 0x0102, 0x0054, 0x4e71, 0x4e71, // MOVEM.L D1/A0,(84,A1,D0.W)
        ],
        [
            [33, 40, 3, 3, 1, 23, 3, 24, 0, 3],
            [31, 40, 3, 4, 3, 24, 3, 21, 3, 0],
        ],
    );
}

#[test]
fn a1200_pc_indexed_long_copy_fetches_the_destination_after_reading_rom() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x217b, 6, 12, 0x7203, 0x7401, 0x4e71,
        ],
        [[33, 40, 3, 0, 23, 0, 3, 0], [31, 40, 3, 3, 20, 3, 0, 3]],
    );
}

#[test]
fn a1200_displaced_or_and_clear_registers_at_each_operand_size() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x8068, 2, 0x4200, 0xc068, 4, 0x4280, 0x8028, 1, 0x80a8, 4, 0x4e71,
        ],
        [
            [33, 40, 3, 10, 2, 12, 3, 11, 12, 2],
            [31, 40, 3, 11, 3, 13, 2, 10, 12, 3],
        ],
    );
}

#[test]
fn a1200_indirect_copies_to_predecrement_arbitrate_both_operands() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f8, 0x1002, 0x2f17, 0x311f, 0x211f, 0x2f19, 0x3f19, 0x4cd1, 0x103,
            0x4e71,
        ],
        [
            [33, 40, 3, 3, 16, 24, 28, 32, 20, 28, 3],
            [31, 40, 3, 4, 23, 20, 32, 28, 24, 27, 0],
        ],
    );
}

#[test]
fn a1200_brief_indexed_register_stores_wait_for_the_extension() {
    chip_program(
        &[
            0x4df8, 0x1000, 0x7202, 0x7401, 0x3d82, 0x1074, 0x882e, 0x0135, 0x3d84, 0x1076, 0x3d40,
            0x0072, 0x1d82, 0x1074, 0x2d82, 0x1078, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 3, 16, 11, 17, 12, 16, 16, 0],
            [31, 40, 3, 3, 1, 15, 12, 16, 12, 16, 16, 3],
        ],
    );
}

#[test]
fn a1200_indexed_pushes_arbitrate_the_final_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x4870, 0x0002, 0x487b, 0x0006, 0x2f30, 0x0004, 0x3f3b, 0x0002,
            0x3f3b, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 15, 12, 28, 16, 16, 3],
            [31, 40, 3, 3, 12, 12, 28, 16, 16, 0],
        ],
    );
}

#[test]
fn a1200_absolute_copies_fetch_the_destination_after_the_source() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x2f39, 0x0000, 0x1002, 0x2179, 0x0000, 0x1000, 0x0004, 0x3179, 0x0000,
            0x1002, 0x0002, 0x3f39, 0x0000, 0x1002, 0x4e71,
        ],
        [
            [33, 40, 3, 31, 24, 24, 24, 0],
            [31, 40, 3, 35, 28, 28, 24, 3],
        ],
    );
}

#[test]
fn a1200_immediate_stores_and_movea_indexed_chip_reads() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x10fc, 0x0078, 0x10fc, 0x0034, 0x30fc, 0x1234, 0x20fc, 0x0000,
            0x1100, 0x20bc, 0x0000, 0x1100, 0x2270, 0x0000, 0x3270, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 15, 12, 12, 16, 12, 20, 16, 3],
            [31, 40, 3, 3, 12, 12, 12, 12, 16, 19, 16, 2],
        ],
    );
}

#[test]
fn a1200_indexed_byte_reads_precede_the_destination_displacement() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f9, 0x00f8, 0x0100, 0x7202, 0x1171, 0x1803, 0x0006, 0x117b, 0x1002,
            0x0008, 0x1170, 0x1002, 0x000a, 0x4e71,
        ],
        [
            [33, 40, 3, 4, 3, 20, 16, 20, 3],
            [31, 40, 3, 7, 1, 19, 16, 24, 0],
        ],
    );
}

#[test]
fn a1200_indexed_source_and_destination_share_the_read_overlap() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f8, 0x2000, 0x7002, 0x23b0, 0x0000, 0x0002, 0x23b0, 0x0004, 0x0006,
            0x33b0, 0x0004, 0x000a, 0x13b0, 0x0004, 0x000c, 0x4e71,
        ],
        [
            [33, 40, 3, 3, 1, 35, 28, 24, 20, 3],
            [31, 40, 3, 4, 3, 32, 32, 20, 24, 0],
        ],
    );
}

#[test]
fn a1200_absolute_short_clear_arbitrates_after_irc() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x4238, 0x1000, 0x4278, 0x1000, 0x42b8, 0x1000, 0x4e71,
        ],
        [[33, 40, 3, 11, 12, 12, 0], [31, 40, 3, 11, 12, 12, 3]],
    );
}

#[test]
fn a1200_immediate_byte_or_before_indirect_store() {
    chip_program(
        &[0x41f8, 0x1000, 0x0001, 0x0054, 0x1081, 0x4e71],
        [[33, 40, 3, 3, 8, 3], [31, 40, 3, 4, 11, 0]],
    );
}

#[test]
fn a1200_displaced_byte_copy_fetches_absolute_destination_after_read() {
    chip_program(
        &[0x47f8, 0x1000, 0x13eb, 0x0061, 0x00bf, 0xd100, 0x4e71],
        [[33, 40, 3, 37, 0], [31, 40, 3, 57, 3]],
    );
}

#[test]
fn a1200_pc_relative_long_copy_fetches_destination_after_source() {
    chip_program(
        &[0x47f8, 0x1000, 0x277a, 0xfffc, 0x0004, 0x4e71],
        [[33, 40, 3, 15, 3], [31, 40, 3, 19, 0]],
    );
}

#[test]
fn a1200_brief_indexed_clear_fetches_irc_before_the_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x4230, 0x0002, 0x4270, 0x0002, 0x42b0, 0x0002, 0x4e71,
        ],
        [[33, 40, 3, 0, 11, 12, 12, 3], [31, 40, 3, 3, 12, 12, 12, 0]],
    );
}

#[test]
fn a1200_indexed_pc_and_reads_before_irc_at_all_widths() {
    chip_program(
        &[
            0x21fc, 0xc03b, 0x1012, 0x1000, 0x21fc, 0xc07b, 0x100e, 0x1004, 0x21fc, 0xc0bb, 0x100a,
            0x1008, 0x21fc, 0x1300, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x7200, 0x70ff,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 3, 3, 1, 2, 27, 17, 20, 20, 11, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 3, 4, 2, 2, 25, 17, 20, 20, 11, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_indexed_pc_and_prefetches_rts_before_predecrement_byte_store() {
    chip_program(
        &[
            0x21fc, 0xd241, 0xc07b, 0x1000, 0x21fc, 0x100c, 0x4e75, 0x1004, 0x41f8, 0x1000, 0x43f8,
            0x2000, 0x7200, 0x70ff, 0x4ea8, 0x0000, 0x1300, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 3, 3, 1, 2, 27, 8, 9, 16, 11, 3],
            [31, 40, 18, 16, 3, 4, 2, 2, 25, 8, 9, 14, 13, 0],
        ],
    );
}

#[test]
fn a1200_pc_relative_move_and_addi_long_arbitrate_in_chip_ram() {
    chip_program(
        &[
            0x21fc, 0x203a, 0x001e, 0x1000, 0x21fc, 0x0680, 0x0000, 0x1004, 0x21fc, 0x0001, 0x22fa,
            0x1008, 0x21fc, 0x0014, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x4ea8, 0x0000,
            0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 1, 24, 16, 16, 16, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 1, 24, 16, 16, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_pc_relative_loads_and_copies_fetch_displacements_before_operands() {
    chip_program(
        &[
            0x21fc, 0x103a, 0x001e, 0x1000, 0x21fc, 0x303a, 0x001a, 0x1004, 0x21fc, 0x207a, 0x0016,
            0x1008, 0x21fc, 0x307a, 0x0012, 0x100c, 0x21fc, 0x12fa, 0x000e, 0x1010, 0x21fc, 0x32fa,
            0x000a, 0x1014, 0x21fc, 0x4e71, 0x4e75, 0x1018, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x4ea8,
            0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 16, 3, 1, 24, 16, 16, 16, 16, 24, 24, 0, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 16, 3, 1, 24, 16, 16, 16, 16, 24, 24, 0, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_predecrement_copy_fetches_the_destination_displacement_after_read() {
    chip_program(
        &[
            0x21fc, 0x2961, 0x0004, 0x1000, 0x21fc, 0x3961, 0x0002, 0x1004, 0x21fc, 0x1961, 0x0001,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 24, 24, 24, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 24, 24, 24, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_pc_relative_copy_fetches_an_absolute_destination_after_the_read() {
    chip_program(
        &[
            0x21fc, 0x13fa, 0x001e, 0x1000, 0x21fc, 0x0000, 0x2000, 0x1004, 0x21fc, 0x33fa, 0x0016,
            0x1008, 0x21fc, 0x0000, 0x2002, 0x100c, 0x21fc, 0x23fa, 0x000e, 0x1010, 0x21fc, 0x0000,
            0x2004, 0x1014, 0x21fc, 0x4e71, 0x4e75, 0x1018, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8,
            0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 16, 3, 3, 3, 27, 36, 36, 36, 0, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 16, 3, 4, 4, 25, 36, 36, 36, 0, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_displaced_copy_to_indirect_reads_before_irc() {
    chip_program(
        &[
            0x21fc, 0x12ac, 0x0002, 0x1000, 0x21fc, 0x32ac, 0x0004, 0x1004, 0x21fc, 0x22ac, 0x0008,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 24, 24, 24, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 24, 24, 24, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_scc_fetches_the_destination_displacement_before_irc() {
    chip_program(
        &[
            0x21fc, 0x50e9, 0x0001, 0x1000, 0x21fc, 0x51e9, 0x0002, 0x1004, 0x21fc, 0x57e9, 0x0003,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 16, 16, 16, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 16, 16, 16, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_long_store_fetches_all_four_extension_words() {
    chip_program(
        &[
            0x21fc, 0x7002, 0x23fc, 0x1000, 0x21fc, 0x1234, 0x5678, 0x1004, 0x21fc, 0x0000, 0x2002,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 28, 0, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 28, 0, 15, 3],
        ],
    );
}

#[test]
fn a1200_indexed_word_multiply_reads_after_the_brief_extension() {
    chip_program(
        &[
            0x21fc, 0x7400, 0x7601, 0x1000, 0x21fc, 0xc7f1, 0x2002, 0x1004, 0x21fc, 0xc6f1, 0x2004,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 0, 37, 40, 2, 18, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 0, 37, 40, 2, 16, 3],
        ],
    );
}

#[test]
fn a1200_indirect_copy_fetches_the_absolute_destination_after_read() {
    chip_program(
        &[
            0x21fc, 0x13d1, 0x0000, 0x1000, 0x21fc, 0x3000, 0x33d1, 0x1004, 0x21fc, 0x0000, 0x3002,
            0x1008, 0x21fc, 0x23d1, 0x0000, 0x100c, 0x21fc, 0x3004, 0x4e75, 0x1010, 0x41f8, 0x1000,
            0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 36, 28, 28, 17, 1],
            [31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 36, 28, 28, 15, 3],
        ],
    );
}

#[test]
fn a1200_postincrement_copy_fetches_the_absolute_destination_after_read() {
    chip_program(
        &[
            0x21fc, 0x33d9, 0x0000, 0x1000, 0x21fc, 0x3002, 0x23d9, 0x1004, 0x21fc, 0x0000, 0x3004,
            0x1008, 0x21fc, 0x13d9, 0x0000, 0x100c, 0x21fc, 0x3000, 0x4e75, 0x1010, 0x41f8, 0x1000,
            0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 40, 40, 32, 17, 1],
            [31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 40, 40, 32, 15, 3],
        ],
    );
}

#[test]
fn a1200_immediate_comparison_reads_absolute_operands_after_both_extensions() {
    chip_program(
        &[
            0x21fc, 0x0c39, 0x0001, 0x1000, 0x21fc, 0x0000, 0x2001, 0x1004, 0x21fc, 0x0c79, 0x0002,
            0x1008, 0x21fc, 0x0000, 0x2002, 0x100c, 0x21fc, 0x0cb9, 0x0000, 0x1010, 0x21fc, 0x0004,
            0x0000, 0x1014, 0x21fc, 0x2004, 0x4e75, 0x1018, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8,
            0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 16, 3, 3, 3, 27, 24, 28, 28, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 16, 3, 4, 4, 25, 24, 28, 28, 15, 3,
            ],
        ],
    );
}
