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
