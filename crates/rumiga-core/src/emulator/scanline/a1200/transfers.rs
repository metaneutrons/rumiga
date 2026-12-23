// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

#[test]
fn a1200_brief_index_fetches_the_table_word_then_jumps_via_pc() {
    chip_program(
        &[
            0x7009, 0x4e7b, 2, 0x7200, // enable cache, clear index
            0x323b, 0x100a, 0xc07c, 0x000f, // MOVE.W (10,PC,D1.W),D1 / AND.W
            0x4efb, 0x1006, 0, 0x7401, // JMP (6,PC,D1.W), table and skipped word
            0xc23c, 0x00ff, 0x4e71,
        ],
        [
            [33, 40, 0, 3, 3, 11, 5, 11, 6, 2],
            [31, 40, 3, 6, 2, 10, 5, 9, 5, 3],
        ],
    );
}

#[test]
fn a1200_autoconfig_byte_reads_use_the_fast_bank() {
    chip_program(
        &[
            0x7009, 0x4e7b, 2, 0x41f9, 0xe8, 0, // enable cache, select Zorro II
            0x7201, 0xd1c1, 0xb0fc, 1, 0x6202, 0x7200, // ADDA / CMPA.W / BHI
            0x1228, 1, 0x6002, 0x4e71, 0xe809, // MOVE.B, BRA, LSR.B
            0x7000, 0x1010, 0xc03c, 0xf0, 0x8001, 0x4e71,
        ],
        [
            [33, 40, 0, 3, 7, 1, 3, 6, 8, 4, 8, 3, 3, 4, 5, 3, 1],
            [31, 40, 3, 6, 6, 3, 1, 6, 7, 5, 7, 4, 2, 8, 6, 2, 3],
        ],
    );
}

#[test]
fn a1200_immediate_logic_fetches_irc_between_chip_read_and_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7003, 0x0068, 0x400, 14, // ORI.W #$400,14(A0)
            0x6002, 0x7000, 0x0028, 0x80, 14, 0x0228, 0x7f, 14, 0x8110, 0x8128, 2, 0x007c, 0x2000,
            0x4e71,
        ],
        [
            [33, 40, 3, 0, 19, 6, 22, 24, 16, 20, 3, 3],
            [31, 40, 3, 3, 20, 7, 25, 20, 20, 20, 3, 0],
        ],
    );
}

#[test]
fn a1200_movem_before_unlink_stops_prefetch_at_rts() {
    chip_program(
        &[
            0x6104, 0x6014, 0x4e71, 0x4e55, 0, // BSR / BRA / NOP / LINK
            0x48e7, 0x32, 0x200b, 0x4cdf, 0x4c00, 0x4e5d, 0x4e75, 0x4e71,
        ],
        [
            [33, 40, 13, 13, 28, 3, 25, 8, 15, 9, 1],
            [31, 40, 15, 11, 27, 0, 33, 8, 15, 7, 3],
        ],
    );
}

#[test]
fn a1200_predecrement_copy_reads_and_writes_at_all_widths() {
    chip_program(
        &[
            0x41f8, 0x1400, 0x43f8, 0x2000, 0x1320, 0x1320, 0x3320, 0x2320, 0x4e71,
        ],
        [
            [33, 40, 3, 3, 16, 20, 16, 20, 0],
            [31, 40, 3, 4, 23, 16, 20, 16, 3],
        ],
    );
}

#[test]
fn a1200_chip16_both_word_strobes_contribute_to_long_store_overlap() {
    chip_program(
        &[
            0x43f9, 0x00df, 0xf180, 0x2280, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71,
            0x4e71, 0x4e71, 0x4e71,
        ],
        [
            [33, 40, 3, 19, 0, 3, 0, 3, 1, 3, 1, 3, 1, 3],
            [31, 40, 6, 16, 3, 0, 3, 1, 3, 1, 3, 1, 3, 1],
        ],
    );
}

#[test]
fn a1200_chip16_word_store_retains_one_grant() {
    chip_program(
        &[
            0x43f9, 0x00df, 0xf180, 0x3280, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71,
            0x4e71, 0x4e71, 0x4e71,
        ],
        [
            [33, 40, 3, 11, 0, 3, 0, 3, 1, 3, 1, 3, 1, 3],
            [31, 40, 6, 8, 3, 0, 3, 1, 3, 1, 3, 1, 3, 1],
        ],
    );
}

#[test]
fn a1200_chip_longword_transfers_share_one_slot_when_aligned() {
    for (start, expected) in [
        (
            0x100,
            [
                33, 40, 3, 5, 4, 10, 7, 9, 7, 9, 7, 4, 11, 8, 9, 11, 8, 9, 11, 8, 10, 1, 3,
            ],
        ),
        (
            0x102,
            [
                31, 40, 3, 4, 4, 11, 7, 9, 7, 9, 6, 3, 13, 9, 9, 10, 9, 9, 10, 9, 8, 3, 1,
            ],
        ),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, // remove overlay
                0x307c, 0x1000, 0x323c, 2, 0x43fa, 0x100, 0x20c9, 0x51c9,
                0xfffc, // MOVE.L A1,(A0)+ / DBF D1
                0x323c, 2, 0xb3e0, 0x6600, 4, 0x51c9, 0xfff8, // CMPA.L -(A0),A1 / BNE.W / DBF
                0x7400, 0x7600, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.cpu.dar[8], 0x1000);
        assert_eq!(machine.memory.read_long(0x1008), machine.cpu.dar[9]);
    }
}

#[test]
fn a1200_chip_stores_of_different_widths_share_the_bus() {
    let mut machine = rom_machine(
        0x102,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x307c, 0x2000, 0x4290, 0x42a8,
            4, // CLR.L (A0) and (4,A0)
            0x117c, 7, 8, 0x1142, 9, 0x2149, 10, 0x3141, 14, // byte, long and word stores
            0x43e8, 16, 0x2209, 0x5e81, 0xc27c, 0xfff8, 0xc389, 0x9289, 0xd081, 0xc07c, 0xfff8,
            0x90bc, 0, 8, 0x2140, 16, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 20),
        [
            31, 40, 3, 15, 12, 12, 12, 12, 12, 3, 3, 1, 5, 4, 2, 3, 6, 6, 15, 3
        ]
    );
    assert_eq!(machine.memory.read_byte(0x2008), 7);
}

#[test]
fn a1200_quick_byte_arithmetic_reserves_read_and_write_slots() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x5228, 3, // ADDQ.B #1,3(A0)
            0x4a90, 0x3028, 2, 0x5328, 3, // TST.L, MOVE.W, SUBQ.B
            0x6c02, 0x4e71, 0x7401,
        ],
        [
            [33, 40, 3, 19, 8, 12, 20, 7, 3],
            [31, 40, 3, 19, 11, 12, 21, 6, 1],
        ],
    );
}

#[test]
fn a1200_cached_byte_copy_then_custom_register_transfers() {
    chip_program(
        &[
            0x7009, 0x4e7b, 2, 0x41f8, 0x1000, 0x7203, // enable cache
            0x10c2, 0x51c9, 0xfffc, 0x3f02, 0x3f39, 0xdf, 0xf01c, // push D2 and INTENAR
            0x33e8, 2, 0xdf, 0xf09c, 0x4e71, // MOVE.W 2(A0),INTREQ
        ],
        [
            [33, 40, 0, 3, 4, 2, 9, 3, 9, 1, 11, 0, 12, 7, 13, 24, 28, 3],
            [31, 40, 3, 6, 5, 1, 11, 0, 12, 0, 8, 2, 10, 6, 10, 24, 24, 0],
        ],
    );
}

#[test]
fn a1200_move_to_sr_drops_bus_credit_before_the_internal_cycles() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x40c0, 0x46c0, 0x2268, 2, 0x46c0, 0x4e71, 0x46c0, 0x4e71, 0x4e71,
        ],
        [
            [33, 40, 3, 1, 9, 20, 8, 3, 8, 3, 1],
            [31, 40, 3, 4, 8, 19, 9, 2, 9, 2, 3],
        ],
    );
}

#[test]
fn a1200_dynamic_bit_operations_keep_data_bus_overlap() {
    chip_program(
        &[
            0x43f8, 0x1000, 0x2341, 0x0002, 0x72ff, 0x0181, 0xc3a9, 0x0002, 0xc3a9, 0x0006, 0xc3a9,
            0x000a, 0x0141, 0x0101, 0x4e71,
        ],
        [
            [33, 40, 3, 15, 0, 3, 25, 28, 28, 0, 3, 1],
            [31, 40, 3, 15, 3, 0, 29, 28, 28, 3, 0, 3],
        ],
    );
}

#[test]
fn a1200_word_movem_uses_one_slot_per_register() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x48a7, 0xf000, 0x4c9f, 0x000f, 0x4890, 0x0107, 0x4c90, 0x0107, 0x4218,
            0x4218, 0x4218, 0x4e71,
        ],
        [
            [33, 40, 3, 34, 36, 36, 36, 13, 12, 12, 3],
            [31, 40, 3, 35, 36, 36, 36, 12, 12, 12, 0],
        ],
    );
}

#[test]
fn a1200_indirect_and_predecrement_clear_share_the_same_bus_sequence() {
    chip_program(
        &[
            0x21fc, 0x4211, 0x4251, 0x1000, 0x21fc, 0x4291, 0x4221, 0x1004, 0x21fc, 0x4261, 0x42a1,
            0x1008, 0x21fc, 0x4e71, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 16, 12, 16, 12, 16, 12, 0, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 16, 12, 16, 12, 16, 12, 0, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_pc_relative_copy_to_indirect_uses_both_bus_grants() {
    chip_program(
        &[
            0x21fc, 0x12ba, 0x001e, 0x1000, 0x21fc, 0x32ba, 0x001a, 0x1004, 0x21fc, 0x22ba, 0x0016,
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
fn a1200_subroutine_times_stack_and_each_movem_transfer() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x6100, 6, 0x6010,
            0x4e71, // BSR.W / BRA.S
            0x48e7, 0xa0, 0x2078, 0x10, 0x4cdf, 0x500,
            0x4e75, // save A0/A2, load A0, restore, RTS
            0x7200, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 9),
        [33, 40, 15, 22, 12, 25, 15, 7, 3]
    );
    assert_eq!(machine.cpu.dar[15], 0x8000);
}

// Two calls through a JMP abs.L in Chip RAM. FS-UAE 3.2.35
// fill_prefetch_020 issues two chip reads on the first call. With
// CACR.EI set the second call needs only the stack write.
#[test]
fn a1200_subroutine_refills_from_chip_ram_then_returns_through_rom() {
    for (start, control, expected) in [
        (0x100, 8, [33, 40, 14, 16, 3, 0, 7, 26, 7, 16, 25, 7, 16, 3]),
        (0x100, 9, [33, 40, 14, 16, 3, 0, 7, 26, 7, 16, 9, 9, 10, 3]),
        (0x102, 8, [31, 40, 18, 16, 3, 3, 7, 27, 7, 16, 25, 7, 18, 1]),
        (0x102, 9, [31, 40, 18, 16, 3, 3, 7, 27, 7, 16, 9, 9, 13, 1]),
    ] {
        for target in [0x1000, 0x1002] {
            let mut words = alloc::vec![
                0x4239,
                0xbf,
                0xe001,
                0x13fc,
                3,
                0xbf,
                0xe201, // remove overlay
                0x21fc,
                0x4ef9,
                0xf8,
                target,
                0x21fc,
                0x0140,
                0,
                target + 4, // JMP $F80140
                0x41f8,
                target,
                0x7000 + control,
                0x4e7b,
                2, // LEA, MOVEQ, MOVEC CACR
                0x4ea8,
                0,
                0x4ea8,
                0,
                0x7201,
                0x4e72,
                0x2700,
            ];
            words.resize((0x140 - start) as usize / 2, 0);
            words.push(0x4e75);
            let mut machine = rom_machine(start, &words);
            assert_eq!(rom_durations(&mut machine, expected.len()), expected);
            assert_eq!(machine.cpu.dar[15], 0x8000);
        }
    }
}

#[test]
fn a1200_byte_read_and_short_call_follow_chip_store() {
    for (start, expected) in [
        (0x100, [33, 40, 3, 15, 0, 12, 8, 15, 16, 8, 1]),
        (0x102, [31, 40, 3, 15, 3, 9, 8, 15, 16, 7, 3]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f8, 0x1000, 0x2148, 4, 0x5888,
                0x4290, // ADDQ.L #4,A0 then CLR.L
                0x1228, 1, 0x6104, 0x6004, 0x4e71, 0x4e75, 0x7401, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
    }
}

#[test]
fn a1200_link_overlaps_extension_and_irc_before_stack_write() {
    for (start, expected) in [
        (0x100, [33, 40, 10, 0, 12, 3, 9, 12, 0]),
        (0x102, [31, 40, 10, 3, 13, 0, 12, 8, 3]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x4e55, 0xfffc, 0x264f, 0x274b,
                0xfffa, // LINK A5,#-4 and stack accesses
                0x588b, 0x4293, 0x270b, 0x7401, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.cpu.dar[13], 0x7ffc);
    }
}

#[test]
fn a1200_user_stack_pointer_and_indirect_movem_preserve_prefetch_overlap() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f8, 0x2000, 0x2148, 4, 0x4e60, 0x4e6a, 0x48d1,
            0x0301, // MOVE A0,USP / MOVE USP,A2 / MOVEM
            0xc329, 2, 0x20a9, 4, 0x7202, 0x42a0, 0x51c9, 0xfffc, 0x4e71,
        ],
        [
            [
                33, 40, 3, 3, 12, 0, 3, 28, 17, 20, 0, 12, 7, 13, 7, 13, 6, 1,
            ],
            [
                31, 40, 3, 4, 15, 3, 0, 29, 20, 20, 0, 12, 7, 13, 7, 13, 7, 3,
            ],
        ],
    );
}
