// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

#[test]
fn a1200_movec_and_immediate_bit_operations_consume_internal_cycles() {
    let ticks = rom_steps(
        &[
            0x7000, 0x4e7b, 2, 0x08c0, 0, // clear CACR, BSET
            0x223c, 0x8000, 0, 0x4e7b, 0x1002, 0x4e7a, 0x1002, // MOVEC to and from CACR
            0x08c0, 2, 0x0801, 0x1f, 0x6704, 0x7202, 0x7403, 0x4e71, 0x4e72, 0x2700,
        ],
        10,
    );
    assert_eq!(ticks, [3, 7, 8, 6, 8, 8, 8, 6, 9, 1]);
}

// CPUEMU_21 op_b108, op_b148, op_b188. The second operand's
// transfer overlaps IRC and six internal comparison clocks.
#[test]
fn a1200_cmpm_fetches_two_operands_before_irc() {
    chip_program(
        &[
            0x41f9, 0xf8, 0x100, 0x2248, 0xb308, 0x6602, 0xb308, // compare two ROM bytes
            0x43f8, 0x1000, 0xb348, 0xb388, 0x7601, // compare ROM with Chip RAM
        ],
        [
            [33, 40, 3, 0, 11, 8, 11, 4, 12, 17, 3],
            [31, 40, 6, 1, 11, 6, 11, 5, 11, 22, 0],
        ],
    );
}

#[test]
fn a1200_unlink_overlaps_irc_and_displaced_bit_test_samples_chip_ram() {
    chip_program(
        &[
            0x4e55, 0xfffc, 0x4e5d, 0x41f8, 0x1000, 0x0828, 0x03, 0x100, 0x7202, 0x4641, 0xc2fc, 5,
            0x7401,
        ],
        [
            [33, 40, 10, 8, 3, 18, 2, 3, 27, 2],
            [31, 40, 10, 11, 3, 16, 3, 1, 27, 3],
        ],
    );
}

#[test]
fn a1200_indirect_arithmetic_arbitrates_before_pushing_effective_addresses() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7003, 0x2080, // A0 points to a longword containing 3
            0x5890, 0x9190, 0x5250, 0x5310, // ADDQ.L / SUB.L / ADDQ.W / SUBQ.B
            0x487a, 2, 0x4878, 0x0100, 0x4850, // PEA relative, absolute and indirect
            0x241f, 0xe19a, 0xc0bc, 0, 0xffff, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 11, 16, 20, 16, 20, 12, 12, 12, 15, 6, 8, 2],
            [31, 40, 3, 3, 8, 20, 16, 20, 16, 12, 12, 12, 12, 6, 7, 3],
        ],
    );
}

#[test]
fn a1200_saved_status_and_displaced_long_compare() {
    chip_program(
        &[
            0x4878, 0x1000, 0x40d7, // PEA / MOVE SR,(A7)
            0x2f7c, 0x2000, 0xdead, 2, 0x0caf, 0x2000, 0xdead, 2, 0x6702, 0x4e71, 0x4e71,
        ],
        [
            [33, 40, 14, 8, 16, 20, 7, 3],
            [31, 40, 14, 12, 16, 20, 8, 1],
        ],
    );
}

// FS-UAE CPUEMU_21 op_4c40_21 charges 48 internal clocks after
// loading IRC, for both signed and unsigned register divisors.
#[test]
fn a1200_long_division_overlaps_the_last_prefetch() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x70ff, 0xc0a8, 18, 0x6702, 0x7001, 0x7030, 0x7203, 0x4c41, 0x0801,
            0x7202, 0x4c41, 0x0001, 0x0240, 0xff, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 16, 7, 3, 1, 52, 3, 51, 5, 1],
            [31, 40, 3, 3, 17, 8, 1, 3, 51, 2, 52, 4, 3],
        ],
    );
}

#[test]
fn a1200_absolute_bit_changes_and_immediate_or_arbitrate_both_accesses() {
    chip_program(
        &[
            0x08f9, 4, 0, 0x1000, 0x08b9, 3, 0, 0x1000, 0x39, 5, 0, 0x1000, 0x39, 1, 0xbf, 0xe201,
            0xc00, 4, 0xc40, 8, 0x4e71,
        ],
        [
            [33, 40, 30, 28, 24, 78, 3, 3, 1],
            [31, 40, 26, 28, 24, 82, 3, 4, 3],
        ],
    );
}

#[test]
fn a1200_register_shifts_and_rotates_overlap_irc() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x3081, 0xe21a, 0x0c02, 0x0078, 0xe68b, 0x3403, 0xe289, 0xe749, 0xe100,
            0xe138, 0xe190, 0xe1b0, 0x4e71,
        ],
        [
            [33, 40, 3, 7, 3, 3, 3, 3, 3, 4, 6, 8, 12, 12, 2],
            [31, 40, 3, 11, 0, 3, 4, 2, 4, 4, 6, 8, 12, 12, 3],
        ],
    );
}

#[test]
fn a1200_immediate_compare_reads_an_indirect_operand_after_the_extensions() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x0c28, 0x0002, 0x0004, 0x6602, 0x4e71, 0x0c68, 0x0000, 0x0002, 0x0c10,
            0x0004, 0x0c50, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 3, 11, 7, 16, 12, 12, 2],
            [31, 40, 3, 11, 8, 12, 12, 12, 3],
        ],
    );
}

#[test]
fn a1200_displaced_multiply_address_add_and_bit_test() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0xc0e8, 0x0002, 0xd080, 0xc1e8, 0x0004, 0xd2e8, 0x0002, 0x2210,
            0x0128, 0x0002, 0x6602, 0x4e71, 0x01e8, 0x0004, 0x0128, 0x0004, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 32, 3, 32, 11, 9, 12, 6, 1, 21, 12, 3],
            [31, 40, 3, 3, 32, 2, 31, 11, 11, 13, 3, 3, 18, 12, 0],
        ],
    );
}

#[test]
fn a1200_long_multiply_and_postincrement_memory_arithmetic() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7003, 0x7202, 0x4c01, 0x0000, 0x4c01, 0x0800, 0x9158, 0x9358, 0x0818,
            0x0005, 0x6702, 0x4e71, 0x7401, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 3, 31, 32, 21, 20, 10, 8, 1, 3],
            [31, 40, 3, 3, 1, 32, 32, 19, 20, 10, 7, 3, 1],
        ],
    );
}

#[test]
fn a1200_indirect_word_multiply_and_address_arithmetic() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7003, 0x7202, 0xc0d0, 0xc3d0, 0xd3e8, 0x0002, 0x93e8, 0x0002, 0x8e3c,
            0x0008, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 3, 29, 35, 19, 20, 5, 2],
            [31, 40, 3, 3, 1, 35, 29, 19, 20, 4, 3],
        ],
    );
}

#[test]
fn a1200_dynamic_bit_operations_on_indirect_bytes() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7401, 0x3081, 0x0550, 0x0590, 0x05d0, 0x0510, 0x6602, 0x4e71, 0x7002,
            0x4e71,
        ],
        [
            [33, 40, 3, 0, 11, 16, 20, 16, 8, 6, 1, 3],
            [31, 40, 3, 3, 8, 20, 16, 16, 8, 7, 3, 1],
        ],
    );
}

#[test]
fn a1200_displaced_not_reads_irc_before_the_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x4628, 0x0003, 0x4668, 0x0004, 0x46a8, 0x0006, 0x4e71,
        ],
        [[33, 40, 3, 19, 20, 28, 0], [31, 40, 3, 19, 20, 28, 3]],
    );
}

#[test]
fn a1200_register_multiply_restarts_the_internal_clock() {
    chip_program(
        &[0x7003, 0x7202, 0xc0c1, 0x4841, 0xc3c0, 0x4841, 0x4e71],
        [
            [33, 40, 0, 3, 25, 4, 25, 4, 2],
            [31, 40, 3, 0, 25, 4, 25, 4, 3],
        ],
    );
}

#[test]
fn a1200_displaced_immediate_arithmetic_accounts_for_misalignment() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x02a8, 0xffff, 0x1234, 0x0004, 0x06a8, 0x0001, 0x0002, 0x0006, 0x04a8,
            0x0001, 0x0002, 0x0002, 0x0628, 0x0001, 0x0005, 0x0668, 0x0001, 0x0004, 0x4e71,
        ],
        [
            [33, 40, 3, 23, 32, 32, 20, 24, 0],
            [31, 40, 3, 23, 28, 28, 24, 20, 3],
        ],
    );
}

#[test]
fn a1200_immediate_division_discards_prefetch_credit() {
    chip_program(
        &[
            0x7030, 0x81fc, 0x0004, 0x80fc, 0x0002, 0x5300, 0xe1a1, 0x4e71,
        ],
        [[33, 40, 0, 56, 56, 3, 5, 3], [31, 40, 3, 57, 57, 2, 6, 2]],
    );
}

#[test]
fn a1200_register_scc_overlaps_the_following_shift() {
    chip_program(
        &[0xb441, 0x5fc3, 0xe048, 0x4880, 0x50c0, 0xe048, 0x4e71],
        [[33, 40, 0, 3, 0, 4, 2, 4, 2], [31, 40, 3, 0, 4, 4, 3, 3, 3]],
    );
}

#[test]
fn a1200_indirect_long_compare_reads_before_irc() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x0c90, 0x1234, 0x5678, 0x6602, 0x7000, 0x4e71,
        ],
        [[33, 40, 3, 15, 7, 3], [31, 40, 3, 15, 8, 1]],
    );
}

#[test]
fn a1200_displaced_word_division_times_the_operand_read() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x30bc, 0x0004, 0x7020, 0x80e8, 0x0000, 0x81e8, 0x0000, 0x4e71,
        ],
        [[33, 40, 3, 11, 0, 64, 64, 3], [31, 40, 3, 15, 3, 64, 64, 2]],
    );
}

#[test]
fn a1200_displaced_multiply_times_nonzero_destination_register() {
    chip_program(
        &[0x45f8, 0x1000, 0xc2ea, 0x0000, 0x4e71],
        [[33, 40, 3, 31, 2], [31, 40, 3, 32, 3]],
    );
}

#[test]
fn a1200_immediate_byte_and_prefetches_a_conditional_fallthrough() {
    chip_program(
        &[
            0x47f8, 0x1000, 0x7000, 0x7200, 0x74ff, 0x0202, 0x0080, 0xb401, 0x670a, 0x08ab, 0x0007,
            0x0061, 0x832b, 0x0061, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 3, 1, 4, 2, 6, 31, 20, 0],
            [31, 40, 3, 3, 1, 3, 3, 2, 8, 27, 20, 3],
        ],
    );
}

#[test]
fn a1200_postincrement_and_reads_each_longword_before_irc() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x203c, 0x5555, 0x5555, 0x2200, 0xc098, 0xc298, 0xe388, 0x8081, 0x4e71,
        ],
        [
            [33, 40, 3, 4, 3, 13, 15, 4, 3, 1],
            [31, 40, 3, 7, 2, 14, 13, 4, 2, 3],
        ],
    );
}

#[test]
fn a1200_pc_relative_arithmetic_overlaps_the_previous_operand() {
    chip_program(
        &[
            0x21fc, 0x3411, 0xd47a, 0x1000, 0x21fc, 0x001c, 0x947a, 0x1004, 0x21fc, 0x0018, 0x4e75,
            0x1008, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x7009, 0x4e7b, 0x0002, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 3, 3, 1, 8, 25, 16, 16, 8, 15, 3],
            [31, 40, 18, 16, 16, 3, 4, 3, 7, 27, 16, 16, 8, 17, 1],
        ],
    );
}

#[test]
fn a1200_immediate_word_multiply_limits_chip_prefetch_overlap() {
    chip_program(
        &[
            0x21fc, 0x7c00, 0xc2fc, 0x1000, 0x21fc, 0x0003, 0xc7fc, 0x1004, 0x21fc, 0xfffd, 0x3802,
            0x1008, 0x21fc, 0x4a42, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 0, 24, 8, 29, 32, 2, 2, 16, 1],
            [31, 40, 18, 16, 16, 16, 0, 24, 8, 29, 32, 2, 2, 14, 3],
        ],
    );
}

#[test]
fn a1200_register_word_multiply_limits_chip_prefetch_overlap() {
    chip_program(
        &[
            0x21fc, 0xc2c0, 0xc7c0, 0x1000, 0x21fc, 0xc2c0, 0xc7c0, 0x1004, 0x21fc, 0x4e71, 0x4e75,
            0x1008, 0x41f8, 0x1000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 0, 24, 29, 25, 27, 25, 2, 17, 1],
            [31, 40, 18, 16, 16, 0, 24, 29, 25, 27, 25, 2, 15, 3],
        ],
    );
}

#[test]
fn a1200_absolute_and_prefetches_the_address_before_the_operand() {
    chip_program(
        &[
            0x21fc, 0xc039, 0x0000, 0x1000, 0x21fc, 0x2000, 0xc079, 0x1004, 0x21fc, 0x0000, 0x2002,
            0x1008, 0x21fc, 0xc0b9, 0x0000, 0x100c, 0x21fc, 0x2004, 0x4e75, 0x1010, 0x41f8, 0x1000,
            0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 16, 3, 3, 3, 27, 25, 20, 20, 16, 1],
            [31, 40, 18, 16, 16, 16, 16, 3, 4, 4, 25, 25, 20, 20, 14, 3],
        ],
    );
}

#[test]
fn a1200_indirect_not_reads_before_irc_at_all_widths() {
    chip_program(
        &[
            0x21fc, 0x4611, 0x4651, 0x1000, 0x21fc, 0x4691, 0x4e75, 0x1004, 0x41f8, 0x1000, 0x43f8,
            0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 24, 16, 16, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 24, 16, 16, 15, 3],
        ],
    );
}

#[test]
fn a1200_postincrement_not_starts_without_overlap() {
    chip_program(
        &[
            0x21fc, 0x4619, 0x4659, 0x1000, 0x21fc, 0x4699, 0x4e75, 0x1004, 0x41f8, 0x1000, 0x43f8,
            0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 28, 20, 36, 17, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 28, 20, 36, 15, 3],
        ],
    );
}

#[test]
fn a1200_indirect_and_reads_before_irc_at_all_widths() {
    chip_program(
        &[
            0x21fc, 0xc051, 0xc011, 0x1000, 0x21fc, 0xc091, 0x4e75, 0x1004, 0x41f8, 0x1000, 0x43f8,
            0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 3, 3, 3, 27, 17, 12, 12, 16, 1],
            [31, 40, 18, 16, 3, 4, 4, 25, 17, 12, 12, 14, 3],
        ],
    );
}

#[test]
fn a1200_indirect_adda_word_retains_more_overlap_than_long() {
    chip_program(
        &[
            0x21fc, 0xd2d1, 0x4a81, 0x1000, 0x21fc, 0xd3d1, 0x4e71, 0x1004, 0x21fc, 0xd2d1, 0x4e75,
            0x1008, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 16, 0, 16, 2, 10, 17, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 16, 0, 16, 2, 10, 15, 3],
        ],
    );
}

#[test]
fn a1200_chip16_long_not_prefetches_between_operands() {
    chip_program(
        &[
            0x43f9, 0x00df, 0xf180, 0x4691, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71,
            0x4e71, 0x4e71, 0x4e71,
        ],
        [
            [33, 40, 3, 35, 0, 3, 0, 3, 1, 3, 1, 3, 1, 3],
            [31, 40, 6, 32, 3, 0, 3, 1, 3, 1, 3, 1, 3, 1],
        ],
    );
}

#[test]
fn a1200_register_and_limits_following_shift_overlap() {
    chip_program(
        &[
            0x21fc, 0xc041, 0xe448, 0x1000, 0x21fc, 0xc001, 0xe408, 0x1004, 0x21fc, 0xc081, 0xe488,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 2, 6, 2, 6, 2, 2, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 2, 6, 2, 6, 2, 2, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_register_division_keeps_the_preceding_transfer_overlap() {
    chip_program(
        &[
            0x21fc, 0x7403, 0x780c, 0x1000, 0x21fc, 0x4e71, 0x88c2, 0x1004, 0x21fc, 0x89c2, 0x4e75,
            0x1008, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 0, 8, 48, 54, 15, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 0, 8, 48, 54, 13, 3],
        ],
    );
}

#[test]
fn a1200_absolute_quick_arithmetic_fetches_irc_before_both_transfers() {
    chip_program(
        &[
            0x21fc, 0x5339, 0x0000, 0x1000, 0x21fc, 0x2000, 0x5379, 0x1004, 0x21fc, 0x0000, 0x2002,
            0x1008, 0x21fc, 0x5c79, 0x0000, 0x100c, 0x21fc, 0x2002, 0x54b9, 0x1010, 0x21fc, 0x0000,
            0x2004, 0x1014, 0x21fc, 0x4e71, 0x4e75, 0x1018, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8,
            0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 16, 3, 3, 3, 27, 32, 28, 32, 28, 0, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 16, 3, 4, 4, 25, 32, 28, 32, 28, 0, 15, 3,
            ],
        ],
    );
}
