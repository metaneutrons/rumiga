// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

// FS-UAE 3.2.35 A1200 PAL, cpu_multiplier=4. With the instruction
// cache warm, both LEAs take two base clocks and MOVEQ takes one.
#[test]
fn a1200_charges_cpu_cycles_at_twice_the_raster_clock() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    machine.memory.overlay = false;
    machine.cpu.pc = 0x100;
    machine.cpu.cacr = m68k::CACR_EI;
    machine.memory.instruction_cache.tags[..5]
        .copy_from_slice(&[0x101, 0x105, 0x109, 0x10d, 0x111]);
    machine.memory.chip_ram_mut()[0x100..0x10e].copy_from_slice(&[
        0x41, 0xf8, 0x02, 0x00, // LEA $0200.W,A0
        0x43, 0xfa, 0x00, 0x04, // LEA (4,PC),A1
        0x70, 0x01, // MOVEQ #1,D0
        0x4e, 0x72, 0x27, 0x00, // STOP #$2700
    ]);
    let mut times = alloc::vec::Vec::new();
    machine.run_scanline_observed(&mut |_, clocks| times.push(clocks));
    assert_eq!(times, [0, 2, 4, 5]);
}

#[test]
fn a1200_rom_dbcc_refills_after_loop_and_counter_expiry() {
    let clocks = rom_steps(
        &[
            0x7002, 0x7201, // MOVEQ #2,D0 / MOVEQ #1,D1
            0x5282, 0x51c8, 0xfffc, // ADDQ.L #1,D2 / DBF D0,back
            0x51c9, 0xfff8, // DBF D1,back
        ],
        10,
    );
    // The fallthrough DBF starts in the held displacement longword.
    assert_eq!(clocks, [3, 1, 2, 9, 2, 9, 2, 8, 9, 2]);
}

#[test]
fn a1200_rom_dbcc_condition_true_still_consumes_displacement() {
    let clocks = rom_steps(
        &[
            0x7002, 0x7200, 0x5281, 0x50c8, 0xfffc, 0x50c9, 0xfff8, 0x4e72, 0x2700,
        ],
        5,
    );
    assert_eq!(clocks, [3, 1, 2, 8, 10]);
}

#[test]
fn a1200_rom_low_word_refill_overlaps_the_next_instruction() {
    let clocks = rom_steps(
        &[
            0x7002, 0x7200, 0x7200, 0x5281, 0x5281, 0x51c8, 0xfffa, 0x4e71, 0x4e72, 0x2700,
        ],
        12,
    );
    assert_eq!(clocks, [3, 1, 3, 1, 2, 11, 1, 2, 11, 1, 2, 10]);
}

#[test]
fn a1200_rom_short_branches_refill_on_both_paths() {
    let clocks = rom_steps(
        &[
            0x7001, 0x6702, 0x7000, 0x6702, // BEQ falls through, then branches
            0x7001, 0x7000, 0x6602, 0x7001, // BNE falls through
            0x6602, 0x7000, 0x7200, 0x4e72, 0x2700, // BNE skips to MOVEQ
        ],
        8,
    );
    assert_eq!(clocks, [2, 6, 2, 6, 2, 6, 2, 7]);
}

#[test]
fn a1200_cache_freeze_blocks_allocation_but_not_prefetch() {
    for (control, repeat) in [(0x7009, 8), (0x700b, 9)] {
        let ticks = rom_steps(
            &[
                control, 0x4e7b, 2, // MOVEC D0,CACR
                0x7203, 0x4e71, 0x51c9, 0xfffc, // NOP / DBF D1
                0x7401, 0x4e71, 0x4e72, 0x2700,
            ],
            13,
        );
        assert_eq!(
            ticks,
            [3, 7, 2, 2, repeat, 2, repeat, 2, repeat, 2, 10, 1, 3]
        );
    }
}

#[test]
fn a1200_clear_cache_between_loop_iterations() {
    let mut machine = rom_machine(
        0x102,
        &[
            0x7009, 0x4e7b, 2, 0x7203, 0x4e7b, 2, 0x51c9, 0xfffa, // MOVEC D0,CACR / DBF D1
            0x7401, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 13),
        [1, 8, 3, 7, 11, 7, 11, 7, 11, 7, 11, 1, 3]
    );
}

#[test]
fn a1200_cached_code_still_arbitrates_for_chip_ram() {
    let ticks = rom_steps(
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x7009, 0x4e7b, 2, 0x7203, 0x307c,
            0x1000, 0x2081, 0x4e71, 0xb290, 0x51c9, 0xfff8, // MOVE / NOP / CMP / DBF
            0x7401, 0x4e71, 0x4e72, 0x2700,
        ],
        24,
    );
    assert_eq!(
        ticks,
        [
            33, 40, 0, 3, 3, 4, 12, 0, 8, 8, 12, 0, 8, 8, 12, 0, 8, 8, 12, 0, 8, 9, 3, 1
        ]
    );
}

#[test]
fn a1200_cached_dbf_can_be_hidden_by_the_previous_data_store() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x7009, 0x4e7b, 2, 0x7206, 0x307c,
            0x1000, 0x4e71, 0x4298, 0x51c9, 0xfffc, // CLR.L (A0)+ / DBF D1
            0x7401, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 9),
        [33, 40, 0, 3, 3, 4, 2, 14, 0]
    );
    assert_eq!(machine.cpu_clock.overlap, 1);
    assert_eq!(machine.cpu.dar[8], 0x1004);
}

// JSR (d16,An) stops the queue behind a one-word MOVEA.L.
// The low-word branch target only needs two longword refills.
#[test]
fn a1200_displaced_jsr_stops_branch_target_prefetch() {
    assert_eq!(
        rom_steps(
            &[
                0x41f9, 0xf8, 0x118, 0x6006, 0x4e71, 0x4e71, 0x4e71, 0x2640, 0x4ea8, 0, 0x7401,
                0x6002, 0x4e75, 0x4e72, 0x2700,
            ],
            3
        ),
        [6, 7, 2]
    );
}

#[test]
fn a1200_compare_postincrement_before_cached_dbeq_stops_prefetch() {
    assert_eq!(
        rom_steps(
            &[
                0x7009, 0x4e7b, 2, 0x7003, 0x49f9, 0xf8, 0x100, 0x7401, 0x6002, 0xb45c, 0x57c8,
                0xfffc, 0x7601, 0x4e72, 0x2700,
            ],
            14
        ),
        [3, 7, 2, 6, 2, 7, 8, 6, 8, 6, 8, 6, 8, 3]
    );
}

#[test]
fn a1200_compare_address_retires_before_the_next_branch() {
    for (start, expected) in [
        (0x100, [33, 40, 3, 4, 7, 6, 13, 16, 2, 7, 3]),
        (0x102, [31, 40, 6, 4, 7, 6, 14, 16, 2, 9, 1]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x49f9, 0xf8, 0x100, 0x2a54, 0xbbd4,
                0x660c, // CMPA.L (A4),A5 then BNE
                0x6106, 0x4a80, 0x6704, 0x4e71, 0x4e75, 0x7601, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
    }
}

#[test]
fn a1200_cmpa_displacement_and_register_alu_before_branch() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x2248, 0xb3e8, 4, 0x6502, // CMPA.L 4(A0),A1
            0x76f8, 0x2209, 0xc283, 0xc389, 0x9289, 0xd081, 0x5e80, 0xc083, 0x6702, 0xb3c3, 0x7401,
        ],
        [
            [33, 40, 3, 0, 9, 8, 1, 3, 2, 4, 2, 3, 1, 2, 8, 1],
            [31, 40, 3, 3, 10, 6, 3, 1, 3, 3, 3, 1, 2, 2, 7, 3],
        ],
    );
}

#[test]
fn a1200_postincrement_copy_before_dbf_and_absolute_test() {
    chip_program(
        &[
            0x41f9, 0xf8, 0x100, 0x43f8, 0x1000, 0x7002, 0x32d8, 0x51c8,
            0xfffc, // MOVE.W (A0)+,(A1)+ then DBF
            0x4a79, 0, 0x1000, 0x7601,
        ],
        [
            [33, 40, 3, 4, 2, 13, 7, 13, 7, 13, 7, 16, 2],
            [31, 40, 6, 4, 1, 15, 7, 13, 7, 13, 6, 14, 3],
        ],
    );
}

// CPUEMU_21 op_4e75. RTS spends three internal clocks after
// popping the PC and before the refill, even when both tags hit.
#[test]
fn a1200_cached_return_charges_internal_clocks_before_branch() {
    for (sp, ticks) in [
        (
            0x7ffe,
            [
                [33, 40, 3, 0, 8, 2, 16, 24, 8, 8, 9, 16, 1, 8, 7, 1],
                [31, 40, 3, 3, 7, 2, 18, 24, 8, 8, 9, 16, 1, 8, 6, 3],
            ],
        ),
        (
            0x7ffc,
            [
                [33, 40, 3, 0, 8, 2, 16, 16, 8, 8, 9, 9, 8, 8, 7, 1],
                [31, 40, 3, 3, 7, 2, 18, 16, 8, 8, 9, 9, 8, 8, 6, 3],
            ],
        ),
    ] {
        chip_program(
            &[
                0x4ff8, sp, 0x7009, 0x4e7b, 2, 0x7201, 0x6100, 12, 0x6000, 2, 0x51c9, 0xfff6,
                0x6002, 0x4e75, 0x7401,
            ],
            ticks,
        );
    }
}

#[test]
fn a1200_jump_indirect_refills_at_the_resolved_target() {
    for (start, expected) in [(0x100, [33, 40, 0, 11, 1]), (0x102, [31, 40, 3, 7, 3])] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239,
                0xbf,
                0xe001,
                0x13fc,
                3,
                0xbf,
                0xe201,
                0x41f9,
                0xf8,
                u16::try_from(start + 26).unwrap(), // LEA target,A0
                0x4ed0,
                0x7001,
                0x7202,
                0x7403,
                0x4e72,
                0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, 5), expected);
        assert_eq!(machine.cpu.dar[2], 3);
    }
}

#[test]
fn a1200_register_moves_keep_the_held_line_for_consecutive_branches() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7001, 0x2080, // store 1 in chip RAM
            0x1400, 0x1601, 0x2018, // MOVE.B twice, MOVE.L (A0)+,D0
            0x6702, 0x6e02, 0x7000, // BEQ falls through, BGT skips MOVEQ
            0x2240, 0xd3c0, 0x0880, 3, 0x0840, 2, // MOVEA, ADDA, BCLR, BCHG
            0x3200, 0xb441, 0x5241,
        ],
        [
            [33, 40, 3, 0, 11, 0, 0, 12, 6, 8, 1, 3, 7, 8, 2, 3, 1],
            [31, 40, 3, 3, 8, 3, 0, 9, 6, 6, 3, 1, 8, 8, 3, 1, 3],
        ],
    );
}

#[test]
fn a1200_displaced_jump_refills_in_chip_ram_before_a_bit_change() {
    for (start, expected) in [
        (0x100, [33, 40, 14, 16, 3, 0, 7, 18, 7, 25, 3, 13, 3, 0]),
        (0x102, [31, 40, 18, 16, 3, 3, 7, 19, 9, 23, 6, 14, 0, 3]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239,
                0xbf,
                0xe001,
                0x13fc,
                3,
                0xbf,
                0xe201,
                0x21fc,
                0x4ef9,
                0xf8,
                0x1002, // JMP back to ROM
                0x21fc,
                u16::try_from(start + 44).unwrap(),
                0,
                0x1006,
                0x41f8,
                0x1000,
                0x7009,
                0x4e7b,
                2,
                0x4ee8,
                2,
                0x08a8,
                2,
                2,
                0x6702,
                0x4268,
                4, // BCLR, BEQ, CLR.W
                0xc148,
                0x4e71,
                0x4e72,
                0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
    }
}

#[test]
fn a1200_indirect_jsr_stops_the_queue_before_pushing_the_return_pc() {
    chip_program(
        &[
            0x41fa, 12, 0x4e90, 0x4e90, 0x6008, 0x4e71, 0x4e71, 0x7000, 0x4e75, 0x4e71,
        ],
        [
            [33, 40, 0, 17, 2, 14, 16, 2, 14, 7, 3],
            [31, 40, 0, 17, 2, 14, 16, 2, 14, 9, 1],
        ],
    );
}

#[test]
fn a1200_long_immediates_and_stack_pushes_fetch_before_the_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7003, 0x4480, 0x2140, 4, // NEG.L / MOVE.L D0,4(A0)
            0x6002, 0x7000, 0x217c, 0x2222, 0x4444, 8, 0x217c, 0x3333, 0x5555, 12, 0x2f28, 4,
            0x2f28, 8, 0x42a7, 0x4868, 12, 0x4e71, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 3, 12, 6, 18, 16, 20, 20, 12, 12, 3, 0],
            [31, 40, 3, 3, 1, 15, 7, 17, 16, 20, 20, 12, 12, 0, 3],
        ],
    );
}

#[test]
fn a1200_indirect_source_precedes_destination_extension_and_relative_call() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f8, 0x2000, // A0 and A1 in Chip RAM
            0x2350, 8, 0x3350, 12, 0x1350, 14, // MOVE.L/W/B (A0),(d16,A1)
            0x4eba, 4, 0x6004, 0x7001, 0x4e75, 0x4e71,
        ],
        [
            [33, 40, 3, 3, 20, 20, 16, 15, 2, 14, 7, 3],
            [31, 40, 3, 4, 23, 20, 16, 15, 2, 14, 8, 1],
        ],
    );
}

#[test]
fn a1200_absolute_long_transfers_and_cached_predecrement_clear() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x23c8, 0, 0x1002, 0x2039, 0, 0x1002, 0x01e8, 2, 0x7009, 0x4e7b,
            2, // BSET D0,2(A0) / enable cache
            0x7203, 0x42a0, 0x51c9, 0xfffc, 0x4e71,
        ],
        [
            [
                33, 40, 3, 19, 23, 21, 0, 3, 1, 12, 7, 13, 0, 12, 1, 11, 7, 3,
            ],
            [31, 40, 3, 19, 24, 20, 3, 6, 2, 13, 3, 9, 2, 14, 0, 12, 6, 1],
        ],
    );
}

#[test]
fn a1200_exchange_and_dynamic_bit_operations_before_branches() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x43f8, 0x2000, 0x317c, 1, 6, 0x45fa, 4, 0x47fa, 8, 0xc54b, 0x6102,
            0x6004, // LEA / LEA / EXG / BSR
            0x01c1, 0x4e75, 0xc028, 6, 0xb03c, 2, 0x6602, 0x4e71, 0xe30b, 0xe780, 0x22c0, 0x4603,
            0x4e71,
        ],
        [
            [
                33, 40, 3, 3, 16, 3, 4, 4, 12, 0, 16, 8, 13, 4, 8, 3, 6, 11, 3, 0,
            ],
            [
                31, 40, 3, 4, 15, 3, 1, 4, 15, 6, 14, 7, 11, 4, 7, 4, 6, 10, 0, 3,
            ],
        ],
    );
}

#[test]
fn a1200_absolute_long_pea_and_jsr_consume_address_words() {
    for (start, expected) in [
        (0x100, [33, 40, 14, 15, 2, 14, 7, 3]),
        (0x102, [31, 40, 14, 15, 2, 14, 8, 1]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239,
                0xbf,
                0xe001,
                0x13fc,
                3,
                0xbf,
                0xe201,
                0x4879,
                0xf8,
                0x100,
                0x4eb9,
                0xf8,
                u16::try_from(start + 28).unwrap(),
                0x6004,
                0x7001,
                0x4e75,
                0x4e71,
                0x4e72,
                0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.cpu.dar[15], 0x7ffc);
    }
}

#[test]
fn a1200_immediate_register_operations_overlap_extensions_before_branches() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7003, 0x0040, 0x200, 0x0480, 0x8000, 0, // ORI / SUBI
            0x6702, 0x7203, 0x0c81, 0, 5, 0x6402, // CMPI / BCC
            0xd241, 0xd0c1, 0xe1a1, 0x1028, 4, 0xc1fc, 3, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 4, 6, 6, 3, 5, 8, 1, 4, 6, 12, 27, 3],
            [31, 40, 3, 3, 4, 5, 8, 1, 6, 6, 3, 3, 6, 13, 27, 2],
        ],
    );
}

#[test]
fn a1200_displaced_byte_logic_before_shift_and_carry_branches() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7403, 0x8428, 0x29, 0x1142, 0x29, 0xc428, 0x29, 0xb528,
            0x29, // AND.B / EOR.B
            0xe20a, 0x6502, 0x7203, 0xe20a, 0x6502, 0x7203, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 11, 12, 13, 19, 0, 3, 3, 7, 3],
            [31, 40, 3, 3, 11, 13, 12, 20, 0, 7, 4, 8, 1],
        ],
    );
}

#[test]
fn a1200_long_mask_before_branch_and_displaced_ori() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7202, 0x3141, 8, 0x223c, 1, 16, 0xc290, 0x6702, 0x7200, 0x2210,
            0x2141, 6, 0x00a8, 3, 0, 18, 0x08a8, 0, 20, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 15, 3, 10, 7, 11, 13, 32, 24, 3],
            [31, 40, 3, 3, 12, 3, 10, 8, 7, 12, 28, 28, 0],
        ],
    );
}

#[test]
fn a1200_subtract_word_and_cached_postincrement_clear() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x0643, 8, 0x9050, 0x5240, 0x3140, 4, 0x9068, 2, 0x5240, 0x3140, 6,
            0x4241, 0x8280, 0x7009, 0x4e7b, 2, 0x7203, 0x4258, 0x51c9, 0xfffc, 0x4e71,
        ],
        [
            [
                33, 40, 3, 3, 8, 3, 13, 11, 2, 15, 3, 0, 3, 7, 2, 13, 3, 13, 0, 12, 1, 11, 6, 1,
            ],
            [
                31, 40, 3, 4, 14, 2, 15, 12, 3, 13, 0, 3, 0, 8, 2, 11, 7, 13, 0, 12, 1, 11, 7, 3,
            ],
        ],
    );
}

#[test]
fn a1200_displaced_word_push_and_immediate_or_on_the_stack() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x3f28, 2, 0x317c, 0x1234, 4, 0x57, 0x8000, 0x315f, 8, 0x4a41, 0x6702,
            0x4e71, 0x7001, 0x4e71,
        ],
        [
            [33, 40, 3, 19, 12, 20, 24, 0, 6, 1, 3],
            [31, 40, 3, 19, 16, 20, 20, 0, 7, 3, 1],
        ],
    );
}

#[test]
fn a1200_movea_indexed_unaligned_rom_long_uses_two_transfers() {
    chip_program(
        &[
            0x41f9, 0x00f8, 0x0104, 0x7002, 0x2270, 0x0000, 0x224b, 0x4e71, 0x3270, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 3, 3, 14, 2, 3, 11, 2],
            [31, 40, 6, 1, 13, 3, 1, 10, 3],
        ],
    );
}

#[test]
fn a1200_immediate_add_word_and_negate_before_a_branch() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x3142, 0x0004, 0x1140, 0x0002, 0xd27c, 0x0008, 0xe841, 0xd241, 0x3081,
            0x3028, 0x0002, 0x4440, 0x6a02, 0x4e71, 0x7000, 0x4e71,
        ],
        [
            [33, 40, 3, 15, 12, 5, 6, 3, 10, 12, 2, 8, 1, 3],
            [31, 40, 3, 15, 12, 4, 6, 2, 12, 8, 2, 7, 3, 1],
        ],
    );
}

#[test]
fn a1200_extend_carry_and_swap_update_the_prefetch_queue() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x3081, 0x48c1, 0x2081, 0x4880, 0x49c1, 0xd140, 0xdc06, 0xd140, 0x9101,
            0x4841, 0x6602, 0x4e71, 0x7001, 0x4e71,
        ],
        [
            [33, 40, 3, 7, 3, 9, 3, 0, 3, 1, 3, 1, 4, 6, 3, 1, 3],
            [31, 40, 3, 11, 0, 12, 0, 3, 0, 3, 1, 2, 4, 8, 1, 3, 1],
        ],
    );
}

#[test]
fn a1200_indexed_test_before_a_conditional_branch() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x4ab0, 0x0002, 0x6702, 0x4e71, 0x4a70, 0x0004, 0x4a30, 0x0006,
            0x4e71,
        ],
        [
            [33, 40, 3, 0, 11, 7, 13, 16, 3],
            [31, 40, 3, 3, 12, 8, 15, 16, 2],
        ],
    );
}

#[test]
fn a1200_register_eor_stops_prefetch_before_a_branch() {
    chip_program(
        &[
            0x45f8, 0x1000, 0x4840, 0x78ff, 0x3200, 0x342a, 0x0070, 0xb541, 0x6700, 0x0004, 0x7401,
            0x4e71,
        ],
        [
            [33, 40, 3, 1, 3, 1, 10, 2, 9, 3],
            [31, 40, 3, 4, 2, 3, 10, 2, 11, 1],
        ],
    );
}

#[test]
fn a1200_indexed_adda_word_fetches_the_jump_table_before_jsr() {
    chip_program(
        &[
            0x41fa, 0x0012, 0x7000, 0xe348, 0xd0f0, 0x0000, 0x4e90, 0x600a, 0x4e71, 0x4e71, 0x0002,
            0x4e71, 0x4e75, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 4, 10, 16, 2, 14, 7, 3],
            [31, 40, 3, 3, 3, 10, 18, 2, 14, 9, 1],
        ],
    );
}

// FS-UAE 3.2.35 CPUEMU_21. Install a subroutine in Chip RAM and call it
// twice. The second call hits the instruction cache only with CACR.EI.
// The data accesses on the stack still need grants on both calls.
#[test]
fn a1200_chip_code_arbitrates_for_prefetch_and_stack_independently() {
    for (control, expected) in [
        (
            8,
            [
                [
                    33, 40, 14, 16, 16, 16, 16, 3, 0, 7, 26, 16, 8, 8, 12, 15, 25, 16, 8, 8, 12,
                    15, 3,
                ],
                [
                    31, 40, 18, 16, 16, 16, 16, 3, 3, 7, 27, 16, 8, 8, 12, 15, 25, 16, 8, 8, 12,
                    17, 1,
                ],
            ],
        ),
        (
            9,
            [
                [
                    33, 40, 14, 16, 16, 16, 16, 3, 0, 7, 26, 16, 8, 8, 12, 15, 9, 12, 0, 6, 10, 11,
                    3,
                ],
                [
                    31, 40, 18, 16, 16, 16, 16, 3, 3, 7, 27, 16, 8, 8, 12, 15, 9, 12, 0, 6, 10, 14,
                    1,
                ],
            ],
        ),
    ] {
        chip_program(&stack_program(control), expected);
    }
}

fn stack_program(control: u16) -> [u16; 30] {
    [
        0x21fc,
        0x2f09,
        0x43f9,
        0x1000, // push A1, LEA abs.L
        0x21fc,
        0,
        0x1400,
        0x1004,
        0x21fc,
        0x203c,
        0x1234,
        0x1008, // MOVE.L #imm,D0
        0x21fc,
        0x5678,
        0x225f,
        0x100c, // pop A1
        0x21fc,
        0x4e75,
        0,
        0x1010, // RTS
        0x41f8,
        0x1000,
        0x7000 + control,
        0x4e7b,
        2,
        0x4ea8,
        0,
        0x4ea8,
        0,
        0x4e71,
    ]
}

#[test]
fn a1200_chip_ram_branches_refill_on_fallthrough_and_taken_paths() {
    chip_program(
        &[
            0x21fc, 0x7001, 0x6702, 0x1000, 0x21fc, 0x7202, 0x6602, 0x1004, 0x21fc, 0x7403, 0x4e75,
            0x1008, 0x41f8, 0x1000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 0, 24, 0, 8, 0, 8, 17, 1],
            [31, 40, 18, 16, 16, 0, 24, 0, 8, 0, 8, 15, 3],
        ],
    );
}

#[test]
fn a1200_predecrement_copy_overlaps_the_following_dbcc() {
    chip_program(
        &[
            0x21fc, 0x1323, 0x51cc, 0x1000, 0x21fc, 0xfffc, 0x4e75, 0x1004, 0x41f8, 0x1000, 0x43f8,
            0x2000, 0x47f8, 0x1400, 0x7802, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 3, 3, 3, 2, 25, 16, 16, 16, 16, 16, 8, 15, 3],
            [31, 40, 18, 16, 3, 4, 4, 2, 27, 16, 16, 16, 16, 16, 8, 17, 1],
        ],
    );
}

#[test]
fn a1200_cached_dbcc_overlaps_the_predecrement_copy() {
    chip_program(
        &[
            0x21fc, 0x1323, 0x51cc, 0x1000, 0x21fc, 0xfffc, 0x4e75, 0x1004, 0x41f8, 0x1000, 0x43f8,
            0x2000, 0x47f8, 0x1400, 0x7802, 0x7009, 0x4e7b, 0x0002, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 3, 3, 4, 1, 3, 7, 27, 16, 0, 16, 0, 16, 8, 17, 1,
            ],
            [
                31, 40, 18, 16, 3, 4, 4, 3, 1, 8, 25, 16, 0, 16, 0, 16, 8, 15, 3,
            ],
        ],
    );
}

#[test]
fn a1200_chip16_long_store_overlaps_a_cached_loop_branch() {
    chip_program(
        &[
            0x21fc, 0x2280, 0x7401, 0x1000, 0x21fc, 0x7602, 0x51cd, 0x1004, 0x21fc, 0xfff8, 0x4e75,
            0x1008, 0x41f8, 0x1000, 0x43f9, 0x00df, 0xf180, 0x7a02, 0x7009, 0x4e7b, 0x0002, 0x4ea8,
            0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 3, 4, 3, 1, 8, 25, 24, 0, 0, 0, 16, 0, 0, 0, 16, 0, 0, 8, 15, 3,
            ],
            [
                31, 40, 18, 16, 16, 3, 7, 1, 3, 7, 27, 24, 0, 0, 0, 16, 0, 0, 0, 16, 0, 0, 8, 17, 1,
            ],
        ],
    );
}

#[test]
fn a1200_immediate_register_add_and_subtract_overlap_the_branch_queue() {
    chip_program(
        &[
            0x21fc, 0x0400, 0x0002, 0x1000, 0x21fc, 0x0c00, 0x0001, 0x1004, 0x21fc, 0x6402, 0x4e71,
            0x1008, 0x21fc, 0x0440, 0x0002, 0x100c, 0x21fc, 0x0600, 0x0003, 0x1010, 0x21fc, 0x4e71,
            0x4e75, 0x1014, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 3, 3, 3, 27, 8, 0, 16, 8, 8, 0, 17, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 3, 4, 4, 25, 8, 0, 16, 8, 8, 0, 15, 3,
            ],
        ],
    );
}
