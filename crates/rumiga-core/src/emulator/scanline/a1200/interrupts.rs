// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

#[test]
fn a1200_missing_coprocessor_takes_line_f() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, // remove overlay
            0x21fc, 0xf8, 0x11a, 0x2c, // install vector 11
            0xf201, 0x4000, // FMOVE.L D1,FP0
            0x7201, 0x4e72, 0x2700,
        ],
    );
    let ticks = rom_durations(&mut machine, 4);
    assert_eq!(machine.cpu.dar[15], 0x7ff8);
    assert_eq!(machine.cpu.pc, 0x00f8_011a);
    assert_eq!(machine.memory.read_long(0x7ffa), 0x00f8_0116);
    assert_eq!(machine.memory.read_word(0x7ffe), 0x2c);
    assert_eq!(ticks, [33, 40, 14, 41]);
}

#[test]
fn a1200_rom_prefetch_reaches_vertb_after_first_lea() {
    let mut machine = rom_machine(
        0x102,
        &[
            0x4ff8, 0x0200, 0x43fa, 0x0004, // LEA absolute short and PC-relative
            0x7001, 0x7202, 0x7403, 0x5282, 0x51c8, 0xfffc, 0x4e72, 0x2700,
        ],
    );
    let mut samples = alloc::vec::Vec::new();
    machine.run_scanline_observed(&mut |m, clocks| {
        samples.push((
            clocks,
            m.cpu_clock.phase,
            m.chipset.intreq & custom::INT_VERTB,
        ));
    });
    // CPU ticks 9, 13, 17 and 18. VERTB arrives after one colour clock.
    let v = custom::INT_VERTB;
    assert_eq!(&samples[..4], &[(0, 0, 0), (2, 0, v), (4, 0, v), (5, 1, v)]);
}

// FS-UAE 3.2.35 custom.cpp INT_PROCESSING_DELAY and newcpu.cpp
// m68k_run_2ce. On this profile the second write strobes at tick 148
// and reaches IPL at tick 160. MOVEQ and Chip RAM loads cross the
// edge at different instruction boundaries.
#[test]
fn a1200_paula_write_reaches_ipl_after_three_colour_clocks() {
    let moves: &[u16] = &[
        0x7001, 0x7202, 0x7403, 0x7604, 0x7805, 0x7a06, 0x7c07, 0x7e08,
    ];
    let loads: &[u16] = &[0x2010, 0x2210, 0x2410];
    let enable = [0x33fc, 0xc010, 0xdf, 0xf09a];
    let request = [0x33fc, 0x8010, 0xdf, 0xf09c];
    for (first, last) in [(enable, request), (request, enable)] {
        for (start, code, count, arrival) in [
            (0x100, moves, 7, 100),
            (0x102, moves, 6, 100),
            (0x100, loads, 3, 108),
            (0x102, loads, 2, 104),
        ] {
            let mut words = alloc::vec![
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xf8, 0x180,
                0x6c, // install autovector 3
                0x41f8, 0x1000, 0x46fc, 0x2000,
            ];
            words.extend_from_slice(&first);
            words.extend_from_slice(&last);
            words.extend_from_slice(code);
            words.extend_from_slice(&[0x4e72, 0x2700]);
            words.resize((0x180 - start) as usize / 2, 0);
            words.extend_from_slice(&[0x4e72, 0x2700]);
            let mut machine = rom_machine(start, &words);
            let mut trace = alloc::vec::Vec::new();
            machine.run_scanline_observed(&mut |m, t| {
                trace.push((m.cpu.pc, t, m.chipset.intena, m.chipset.intreq));
            });
            assert_eq!(trace[7].2, 0x4010);
            assert_eq!(trace[7].3 & 0x10, 0x10);
            assert_eq!(trace.len(), 8 + count, "{trace:x?}");
            assert_eq!(trace[7 + count].0, 0x00f8_0180);
            assert_eq!(
                trace[7 + count].1,
                arrival - (if start == 0x100 { 3 } else { 4 })
            );
        }
    }
}

// FS-UAE 3.2.35 CPUEMU_21 op_4e73. A format-zero frame has
// SR, PC and format. The unaligned PC takes two Chip RAM slots.
#[test]
fn a1200_rte_reads_one_format_word_and_refills_in_supervisor_mode() {
    for (start, expected) in [
        (0x100, [33, 40, 3, 11, 6, 3, 11, 16, 12, 42, 1]),
        (0x102, [31, 40, 3, 11, 6, 2, 12, 16, 12, 40, 3]),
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
                0x41f8,
                0x1000,
                0x4260,
                0xd0fc,
                1, // CLR.W -(A0) / ADDA.W
                0x518f,
                0x40d7,
                0x2f7c,
                0xf8,
                u16::try_from(start + 42).unwrap(),
                2,
                0x426f,
                6,
                0x4e73,
                0x4e71,
                0x4e72,
                0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert!(machine.cpu.is_supervisor());
        assert_eq!(machine.cpu.dar[15], 0x8000);
    }
}

#[test]
fn a1200_privilege_violation_fetches_the_vector_and_returns_to_user_mode() {
    for (start, expected) in [
        (0x100, [33, 40, 14, 3, 1, 4, 39, 15, 26, 41, 9, 1]),
        (0x102, [31, 40, 18, 3, 4, 5, 41, 16, 27, 41, 7, 3]),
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
                0xf8,
                u16::try_from(start + 44).unwrap(),
                0x20, // vector 8
                0x41f8,
                0x2000,
                0x4e60,
                0x027c,
                0xdfff, // set USP and clear S
                0x007c,
                0x2000,
                0x6010,
                0x4e71,
                0x4e71,
                0x4e71,
                0x0817,
                5,
                0x58af,
                2,
                0x4e73, // advance saved PC past privileged ORI
                0x4e71,
                0x4e72,
                0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert!(!machine.cpu.is_supervisor());
        assert_eq!(machine.cpu.dar[15], 0x2000);
        assert_eq!(machine.cpu.pc, 0x00f8_0000 + start + 56);
    }
}

#[test]
fn a1200_displaced_interrupt_mask_read_retires_after_alu_tick() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x223c, 0x1234, 0x5678, 0xb2bc, 0xffff, 0xffff, 0x6702,
            0x2101, // CMP.L / BEQ / MOVE.L D1,-(A0)
            0xc268, 2, 0x2c78, 4, // AND.W 2(A0),D1 / MOVEA.L 4,A6
            0xd4bc, 1, 0, 0x807c, 4, 0x3140, 6, 0x4e71,
        ],
        [
            [33, 40, 3, 4, 6, 6, 11, 12, 11, 6, 4, 15, 3],
            [31, 40, 3, 7, 6, 8, 10, 13, 11, 7, 5, 12, 0],
        ],
    );
}

// An RTE to user mode unmasks a pending level 3 interrupt. Both
// prefetched user lines must survive the second RTE (fill_icache020).
#[test]
fn a1200_interrupted_rte_tags_the_prefetch_with_the_restored_sr() {
    for (start, reset, arrival) in [(0x100, 7, 261), (0x102, 9, 269)] {
        let mut words = alloc::vec![
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xf8, 0x180, 0x6c, 0x7009,
            0x4e7b, 2, // vector and cache
            0x41f8, 0x2000, 0x4e60, 0x33fc, 0xc010, 0xdf, 0xf09a, 0x33fc, 0x8010, 0xdf, 0xf09c,
            0x4267, 0x2f3c, 0xf8, 0x200, 0x4267, 0x4e73, // user frame
        ];
        words.resize((0x180 - start) as usize / 2, 0);
        words.extend_from_slice(&[0x33fc, 0x10, 0xdf, 0xf09c, 0x4e73]);
        words.resize((0x200 - start) as usize / 2, 0);
        words.extend_from_slice(&[0x41e8, 0, 0x6100, 6, 0x60fe, 0x4e71, 0x7001, 0x60fe]);
        let mut machine = rom_machine(start, &words);
        let mut ticks = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, t| {
            ticks.push(t * 2 + reset - u64::from(m.cpu_clock.phase));
        });
        assert_eq!(
            &ticks[13..18],
            &[
                arrival,
                arrival + 21,
                arrival + 61,
                arrival + 65,
                arrival + 80
            ]
        );
        assert_eq!(machine.memory.instruction_cache.tags[1], 0x00f8_0204);
    }
}

#[test]
fn a1200_postincrement_subtracts_stop_prefetch_at_dbcc() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7e02, 0x9158, 0x9358, 0x51cf, 0xfffa, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 19, 20, 7, 21, 20, 7, 21, 20, 7, 3],
            [31, 40, 3, 3, 20, 20, 9, 19, 20, 9, 19, 20, 6, 1],
        ],
    );
}

// FS-UAE CPUEMU_21. Install a level 3 vector and lower the mask
// with STOP. Either request COPER just before STOP or clear VERTB
// before enabling it and sleep across the PAL field boundary.
fn stop_arrival(start: u32, vertical: bool, nop: bool) -> u64 {
    let source = if vertical { 0x20 } else { 0x10 };
    let mut words = alloc::vec![
        0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xf8, 0x180, 0x6c,
    ];
    if vertical {
        words.extend_from_slice(&[
            0x33fc,
            source,
            0xdf,
            0xf09c,
            0x33fc,
            0xc000 | source,
            0xdf,
            0xf09a,
        ]);
    } else {
        words.extend_from_slice(&[
            0x33fc,
            0xc000 | source,
            0xdf,
            0xf09a,
            0x33fc,
            0x8000 | source,
            0xdf,
            0xf09c,
        ]);
    }
    if nop {
        words.push(0x4e71);
    }
    words.extend_from_slice(&[0x4e72, 0x2000, 0x60fe]);
    words.resize((0x180 - start) as usize / 2, 0);
    words.extend_from_slice(&[0x33fc, source, 0xdf, 0xf09c, 0x4e71, 0x4e72, 0x2700]);
    let mut machine = rom_machine(start, &words);
    let mut arrival = None;
    let reset = if start == 0x100 { 7 } else { 9 };
    for _ in 0..314 {
        machine.run_scanline_observed(&mut |m, t| {
            if m.cpu.pc == 0x00f8_0180 {
                arrival = Some(t * 2 + reset - u64::from(m.cpu_clock.phase));
            }
        });
        if let Some(tick) = arrival {
            return tick;
        }
    }
    panic!("STOP did not wake");
}

#[test]
fn a1200_stop_polls_until_coper_and_times_exception_entry() {
    assert_eq!(stop_arrival(0x100, false, false), 189);
    assert_eq!(stop_arrival(0x102, false, false), 193);
    assert_eq!(stop_arrival(0x100, false, true), 189);
    assert_eq!(stop_arrival(0x102, false, true), 189);
}

#[test]
fn a1200_stop_preserves_poll_phase_across_hsync_and_vsync() {
    assert_eq!(stop_arrival(0x100, true, false), 283_365);
    assert_eq!(stop_arrival(0x102, true, false), 283_361);
}

#[test]
fn a1200_indexed_move_extension_cannot_stop_the_shift_prefetch() {
    chip_program(
        &[
            0x45f8, 0x1000, 0x224a, 0x7c01, 0x12bc, 0x00ff, 0xe546, 0x2588, 0x6008, 0x5242, 0x4e71,
        ],
        [
            [33, 40, 3, 0, 3, 12, 0, 16, 3, 0],
            [31, 40, 3, 3, 1, 15, 3, 17, 0, 3],
        ],
    );
}

#[test]
fn a1200_pc_displacement_that_resembles_bcc_does_not_stop_prefetch() {
    chip_program(
        &[
            0x21fc, 0x7000, 0x49f2, 0x1000, 0x21fc, 0x0000, 0x323a, 0x1004, 0x21fc, 0x6002, 0x343a,
            0x1008, 0x21fc, 0x6f04, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 8, 16, 8, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 8, 16, 8, 15, 3],
        ],
    );
}

#[test]
fn a1200_address_displacement_that_resembles_bcc_does_not_stop_prefetch() {
    chip_program(
        &[
            0x21fc, 0x7000, 0x49f2, 0x1000, 0x21fc, 0x0000, 0x3229, 0x1004, 0x21fc, 0x6002, 0x3429,
            0x1008, 0x21fc, 0x6f04, 0x4e75, 0x100c, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000,
            0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [33, 40, 14, 16, 16, 16, 3, 3, 3, 27, 8, 8, 16, 8, 17, 1],
            [31, 40, 18, 16, 16, 16, 3, 4, 4, 25, 8, 8, 16, 8, 15, 3],
        ],
    );
}

// FS-UAE 3.2.35 CPUEMU_21 Exception_normal. An enabled COPER request
// reaches IPL during the BLTADAT write. BLTSIZE is the last instruction
// before exception entry. Its DMA must compete for the frame writes.
#[test]
fn a1200_blitter_start_precedes_the_interrupt_frame_in_the_same_step() {
    for (start, reset, write, handler) in [(0x100, 7, 242, 417), (0x102, 9, 258, 429)] {
        for (reg, size) in [(custom::BLTSIZE, 0x50), (custom::BLTSIZH, 16)] {
            let mut words = alloc::vec![
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xf8, 0x200,
                0x6c, // level 3 vector
                0x41f9, 0xdf, 0xf000, 0x317c, 0x87c0, 0x96, // DMA with blitter priority
                0x317c, 0x09f0, 0x40, 0x317c, 1, 0x5c, 0x217c, 0, 0x1000, 0x50, 0x217c, 0, 0x2000,
                0x54, 0x317c, 0xc010, 0x9a, 0x46fc, 0x2000, 0x317c, 0x8010, 0x9c, 0x317c, 0, 0x74,
                0x317c, size, reg, 0x4e71, 0x4e71, 0x4e71, 0x4e72, 0x2700,
            ];
            words.resize((0x200 - start) as usize / 2, 0);
            words.extend_from_slice(&[0x4e72, 0x2700]);
            let mut machine = rom_machine(start, &words);
            let mut sequence = alloc::vec::Vec::new();
            machine.run_scanline_observed(&mut |m, t| {
                sequence.push((m.cpu.pc, t * 2 + reset - u64::from(m.cpu_clock.phase)));
            });
            assert_eq!(
                &sequence[13..],
                &[(0x00f8_0000 + start + 0x54, write), (0x00f8_0200, handler)],
                "start={start:x} reg={reg:x}"
            );
        }
    }
}
