// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! FS-UAE 3.2.35 `CPUEMU_21`, A1200 PAL, synthetic ROMs.

use super::*;
use crate::memory::MemoryConfig;
use m68k::AddressBus;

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

// FS-UAE 3.2.35 `CPUEMU_21`, PAL A1200 with a synthetic 512 KiB ROM.
// Read the CPU cycle count before division into raster base clocks.
fn rom_machine(start: u32, words: &[u16]) -> Emulator {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    let mut rom = alloc::vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x8000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&(0x00f8_0000 + start).to_be_bytes());
    for (pair, word) in rom[start as usize..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(words)
    {
        *pair = word.to_be_bytes();
    }
    machine.load_rom(&rom);
    machine
}

// FS-UAE 3.2.35 `CPUEMU_21`, A1200 PAL. These MOVE instructions
// sample the undriven bus first at even addresses and then at odd ones.
#[test]
fn a1200_open_bus_follows_instruction_alignment_and_byte_lanes() {
    for (start, high, low, expected) in [
        (
            0x100,
            0x00f0,
            0,
            [0x3210, 0x2610, 0x2610, 0x5288_5288, 0x52, 0x10, 0x724e],
        ),
        (
            0x102,
            0x0030,
            0x0100,
            [0x3410, 0x3410, 0x1810, 0x1810_1810, 0x1a, 2, 0x027e],
        ),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x207c, high, low, // MOVEA.L #address,A0
                0x3010, 0x3210, 0x3410, // MOVE.W (A0),D0/D1/D2
                0x2610, 0x1810, // MOVE.L (A0),D3 / MOVE.B (A0),D4
                0x5288, 0x1a10, 0x3c10, // ADDQ.L #1,A0 / MOVE.B and MOVE.W
                0x7e02, 0x4e72, 0x2700,
            ],
        );
        machine.run_scanline();
        assert_eq!(&machine.cpu.dar[..7], &expected);
    }
}

#[test]
fn a1200_open_bus_compare_uses_the_prefetched_word() {
    for (start, sample) in [(0x100, 0x7201), (0x102, 0x6602)] {
        let mut machine = rom_machine(
            start,
            &[
                0x207c, 0x00f0, 0x0000, // MOVEA.L #$F00000,A0
                0x0c50, 0x1234, // CMPI.W #$1234,(A0)
                0x6602, 0x7201, 0x7401, 0x4e72, 0x2700,
            ],
        );
        machine.step_instruction();
        machine.step_instruction();
        assert_eq!(machine.memory.data_bus, sample);
        assert_eq!(machine.cpu.get_sr(), 0x2700);
    }
}

// get_long_ce020_prefetch preserves the bus sample from the
// first extension word even when the second crosses a longword.
#[test]
fn a1200_open_bus_long_extension_preserves_first_sample() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x3039, 0x00f0, 0x0000, 0x3239, 0x00f0, 0x0000, 0x3439, 0x00f0, 0x0000, 0x7601, 0x4e72,
            0x2700,
        ],
    );
    machine.run_scanline();
    assert_eq!(&machine.cpu.dar[..3], &[0, 0x3439, 0]);
}

fn rom_steps(words: &[u16], count: usize) -> alloc::vec::Vec<u32> {
    rom_durations(&mut rom_machine(0x100, words), count)
}

fn rom_durations(machine: &mut Emulator, count: usize) -> alloc::vec::Vec<u32> {
    let mut line = playfield::BitplaneLine::new();
    let mut clock = RESET_FETCH_CLOCKS + machine.total_cycles + u64::from(machine.cpu_lead);
    let mut durations = alloc::vec::Vec::new();
    for _ in 0..count {
        let phase = machine.cpu_clock.phase;
        let (elapsed, _) = machine.run_cpu_step(&mut line, clock, CYCLES_PER_LINE);
        clock += u64::from(elapsed);
        durations.push(elapsed * 2 + machine.cpu_clock.phase - phase);
    }
    durations
}

// FS-UAE 3.2.35 `CPUEMU_21`, PAL A1200, synthetic ROMs. Despite
// different reset prefetch lengths, both CLR requests reach CIA-A
// at CPU tick 15. The data strobes occur at ticks 28 and 68.
#[test]
fn a1200_cia_port_writes_wait_for_the_e_clock() {
    for (start, expected) in [(0x100, [33, 40, 0, 3]), (0x102, [31, 40, 3, 0])] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, // CLR.B PRA
                0x13fc, 3, 0xbf, 0xe201, // MOVE.B #3,DDRA
                0x4e71, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, 4), expected);
        assert!(!machine.memory.overlay);
        assert_eq!(machine.memory.cia.get_mut().cia_a.ddra, 3);
    }
}

#[test]
fn a1200_cia_timer_writes_rephase_the_next_transfer() {
    // CIA-B timer A low and high strobes at ticks 28 and 76.
    // CLR.W DDRB uses the new reference and finishes at 116.
    let clocks = rom_steps(
        &[
            0x13fc, 0x44, 0xbf, 0xd400, 0x13fc, 0x41, 0xbf, 0xd500, 0x4279, 0xbf, 0xd200, 0x4e71,
            0x4e72, 0x2700,
        ],
        4,
    );
    assert_eq!(clocks, [33, 48, 28, 0]);
}

#[test]
fn a1200_cia_word_strobes_select_one_lane_after_a_missed_edge() {
    // The first request at tick 21 just missed the edge at tick 20.
    let mut machine = rom_machine(
        0x102,
        &[
            0x33fc, 0x1234, 0xbf, 0xe200, 0x33fc, 0x5678, 0xbf, 0xd200, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(rom_durations(&mut machine, 3), [51, 40, 0]);
    let cia = machine.memory.cia.get_mut();
    assert_eq!((cia.cia_a.ddra, cia.cia_b.ddra), (0x34, 0x56));
}

#[test]
fn a1200_cia_request_on_vsync_uses_the_new_reference() {
    // FS-UAE CIA_vsync_prehandler / cia_wait_pre. CLR takes six
    // ticks to issue. A request on the E-edge incurs no extra wait.
    let mut machine = rom_machine(0x102, &[0x4239, 0xbf, 0xe001, 0x4e71, 0x4e72, 0x2700]);
    machine.chipset.vpos = 311;
    machine.cpu_lead = CYCLES_PER_LINE - 3;
    assert_eq!(rom_durations(&mut machine, 1), [26]);
}

#[test]
fn a1200_cia_b_drive_select_is_visible_at_the_write_strobe() {
    let mut machine = rom_machine(0x100, &[0x13fc, 0x77, 0xbf, 0xd100, 0x4e71, 0x4e72, 0x2700]);
    assert_eq!(rom_durations(&mut machine, 1), [33]);
    // The bus has completed, but retirement has not dispatched the log.
    assert_eq!(machine.floppy.selected, 0xe);
    assert!(!machine.memory.cia_b_prb_dirty);
}

// FS-UAE 3.2.35 `CPUEMU_21`, PAL A1200. Both alignments hit refresh
// slot 3. NOP can consume the write's internal clocks without advancing
// the bus unless it needs another program fetch.
#[test]
fn a1200_gayle_store_waits_for_refresh_and_overlaps_rom_fetches() {
    for (start, op, expected) in [
        (0x100, 0x13fc, [23, 3, 4, 3, 1]),
        (0x102, 0x13fc, [25, 0, 6, 1, 3]),
        (0x102, 0x33fc, [25, 0, 6, 1, 3]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                op, 0x12, 0xda, 0x8000, // MOVE.B or MOVE.W #imm,abs.L
                0x4e71, 0x43f9, 0x40, 0, // NOP / LEA abs.L,A1
                0x7201, 0x7401, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, 5), expected);
    }
}

#[test]
fn a1200_gayle_store_waits_three_ticks_for_a_free_slot() {
    // FS-UAE 3.2.35 PAL A1200. Six NOPs put the store at tick 21.
    // Request 33, grant 36, strobe 40, completion 42, as in slot 6.
    let mut machine = rom_machine(
        0x102,
        &[
            0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x13fc, 0x12, 0xda, 0x8000, 0x4e71,
            0x43f9, 0x40, 0, 0x7201, 0x7401, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 11),
        [1, 3, 1, 3, 1, 3, 21, 0, 6, 1, 3]
    );
}

#[test]
fn a1200_gayle_store_after_branch_uses_first_free_colour_clock() {
    let clocks = rom_steps(
        &[
            0x7001, 0x6606, 0x4e71, 0x4e71, 0x4e71, // MOVEQ, BNE.S
            0x13fc, 8, 0xda, 0xa000, // MOVE.B #8,INTENA (Gayle)
            0x4e71, 0x43f9, 0x40, 0, 0x7201, 0x7401, 0x4e72, 0x2700,
        ],
        7,
    );
    // Request at tick 30, grant 32, strobe 36, completion 38.
    assert_eq!(clocks, [2, 9, 20, 0, 6, 1, 3]);
}

#[test]
fn a1200_gayle_consecutive_writes_share_only_internal_clocks() {
    let clocks = rom_steps(
        &[
            0x13fc, 0x12, 0xda, 0x8000, 0x13fc, 3, 0xda, 0xb000, 0x4e71, 0x4e71, 0x4e72, 0x2700,
        ],
        4,
    );
    assert_eq!(clocks, [23, 20, 3, 0]);
}

#[test]
fn a1200_gayle_decodes_clear_destinations_after_a_write() {
    // FS-UAE cia.cpp isgaylenocia rejects both unselected pages.
    // CLR.B still fetches its address, but there is no CIA wait.
    let mut machine = rom_machine(
        0x102,
        &[
            0x13fc, 0x12, 0xda, 0x8000, 0x4239, 0xbf, 0xa001, 0x4239, 0xbf, 0xa201, 0x4e71, 0x4e72,
            0x2700,
        ],
    );
    assert_eq!(rom_durations(&mut machine, 3), [25, 4, 8]);
    assert_eq!(machine.memory.gayle_status, 0x12);

    let mut machine = rom_machine(
        0x102,
        &[
            0x13fc, 0x12, 0xda, 0xb000, 0x4279, 0xda, 0x8000, 0x4279, 0xda, 0xb000, 0x4e71, 0x4e72,
            0x2700,
        ],
    );
    assert_eq!(rom_durations(&mut machine, 4), [25, 12, 16, 0]);
    assert_eq!(machine.memory.gayle_config, 0);
}

#[test]
fn a1200_gayle_only_the_first_refill_can_overlap_a_store() {
    let mut machine = rom_machine(
        0x102,
        &[
            0x13fc, 0x18, 0xda, 0xb000, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e72,
            0x2700,
        ],
    );
    assert_eq!(rom_durations(&mut machine, 7), [25, 0, 3, 0, 3, 1, 3]);
}

// FS-UAE 3.2.35 `CPUEMU_21`, A1200 PAL. Both alignments request
// INTENA at CPU tick 24. Only the second collides with refresh.
#[test]
fn a1200_custom_stores_arbitrate_after_displacement_fetch() {
    for (start, expected) in [
        (0x100, [7, 4, 12, 12, 12, 12, 16, 12, 16, 2, 2, 11]),
        (0x102, [5, 4, 16, 12, 12, 16, 12, 16, 12, 3, 2, 9]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x49f9, 0xdf, 0xf000, // LEA custom,A4
                0x303c, 0x7fff, // MOVE.W #$7fff,D0
                0x3940, 0x9a, 0x3940, 0x9c, 0x3940, 0x96, // INTENA, INTREQ, DMACON
                0x397c, 0x174, 0x32, 0x397c, 0x200, 0x100, // COPCON, BPLCON0
                0x397c, 0, 0x110, 0x397c, 0x111, 0x180, // BPL1DAT, COLOR00
                0x303c, 0xf00, 0x4685, 0x6600, 4, 0x307c, 8, 0x323c, 1, 0x4e71,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.memory.read_custom_reg(custom::COLOR00), 0x111);
    }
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

#[test]
fn a1200_rom_last_half_clock_precedes_hsync() {
    let mut machine = rom_machine(
        0x100,
        &[0x7002, 0x7201, 0x5282, 0x51c8, 0xfffc, 0x51c9, 0xfff8],
    );
    let mut samples = alloc::vec::Vec::new();
    for _ in 0..4 {
        machine.run_scanline_observed(&mut |m, clocks| samples.push((clocks, m.chipset.vpos)));
    }
    // Both whole timestamps fall on a line boundary. Only the first
    // dispatch has actually crossed HSYNC in the FS-UAE capture.
    assert_eq!(samples[331], (908, 2));
    assert_eq!(samples.last(), Some(&(1816, 3)));
    assert_eq!(samples.len(), 662);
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
fn a1200_unmapped_expansion_write_uses_fast_bus_before_chip_store() {
    // A3 points immediately beyond the 2 MiB Chip RAM window.
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x267c, 0x20, 0, 0x2680, 0x2089,
            0x2f02, // MOVEA / MOVE.L twice / push D2
            0x41f8, 0x400, 0x240a, 0x0802, 3, 0x6704, 0x41f8, 0x1000, 0x43fa, 0x104, 0x200b,
            0x2208, 0x9081, 0x323c, 0x303, 0x74f6, 0x241f, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(
        rom_durations(&mut machine, 18),
        [33, 40, 3, 6, 9, 12, 3, 0, 5, 9, 4, 1, 3, 1, 4, 3, 11, 3]
    );
    assert_eq!(machine.cpu.dar[15], 0x8000);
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

// FS-UAE debug.uae selects 68ec020 and cpu_24bit_addressing=true.
// The high byte survives in A0. NOT.L reads and writes physical zero.
#[test]
fn a1200_masks_bus_addresses_without_truncating_address_registers() {
    for (start, expected) in [
        (0x100, [33, 40, 0, 6, 8, 20, 8, 12, 0, 7, 3, 1]),
        (0x102, [31, 40, 3, 4, 14, 17, 11, 9, 0, 6, 1, 3]),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x95ca, 0x207c, 0x800,
                0, // A2=0, A0=$08000000
                0x2412, 0x4690, 0x2212,
                0x2482, // save via A2, NOT via A0, read and restore via A2
                0xb282, 0x6602, 0x7000, 0x7601, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        let actual = rom_durations(&mut machine, expected.len());
        assert_eq!(machine.cpu.dar[8], 0x0800_0000);
        assert_eq!(machine.cpu.dar[1], u32::MAX);
        assert_eq!(machine.memory.read_long(0), 0);
        assert_eq!(machine.cpu.dar[3], 1);
        assert_eq!(actual, expected);
    }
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
fn a1200_rom_data_reads_use_the_bus_even_with_instruction_cache_enabled() {
    let ticks = rom_steps(
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x7009, 0x4e7b, 2, 0x307c, 0x2000,
            0x43fa, 0, 0x3219, 0xb27c, 0xffff, 0x6702, 0x313c, 0x1234, 0x5c80, 0x4e71, 0x4e72,
            0x2700,
        ],
        12,
    );
    assert_eq!(ticks, [33, 40, 0, 3, 4, 4, 9, 4, 6, 12, 3, 0]);
}

// FS-UAE 3.2.35 cia.cpp clock_wget, rtc=none. The $DC page
// floats even though the adjacent Gayle registers drive zero.
#[test]
fn a1200_empty_clock_port_samples_the_prefetch_bus() {
    for (start, value, ticks) in [(0x100, 0x7201, [7, 8]), (0x102, 0x6602, [5, 12])] {
        let mut machine = rom_machine(
            start,
            &[
                0x207c, 0xdc, 0x1c, // MOVEA.L #$DC001C,A0
                0x3010, 0x7201, 0x6602, 0x7401, 0x7601, 0x4e72, 0x2700,
            ],
        );
        let actual = rom_durations(&mut machine, 2);
        assert_eq!(machine.cpu.dar[0], value);
        assert_eq!(actual, ticks);
    }
}

// FS-UAE 3.2.35 custom.cpp DENISEID and VPOSR, PAL, line zero.
#[test]
fn a1200_identifies_lisa_and_alice_through_custom_reads() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x3079, 0xdf, 0xf07c, // MOVEA.W DENISEID,A0
            0x3039, 0xdf, 0xf004, // MOVE.W VPOSR,D0
            0x7201, 0x7401, 0x4e72, 0x2700,
        ],
    );
    machine.sync_readable_regs();
    assert_eq!(rom_durations(&mut machine, 2), [18, 17]);
    assert_eq!(machine.cpu.dar[8], 0xf8);
    assert_eq!(machine.cpu.dar[0], 0x2300);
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
fn a1200_displacement_probes_use_chip_slots_even_when_unmapped() {
    assert_eq!(
        rom_steps(
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f8, 0x1000, 0xd1fc, 0xc0,
                0, // ADDA.L #$C00000,A0
                0x317c, 0xa000, 0x9a, 0x4a68, 0x1c, 0xb268, 0x9a, 0x41f8, 0x1000, 0x4aa8, 2,
                0xb228, 3, // split TST.L, then CMP.B
                0x7401, 0x4e72, 0x2700,
            ],
            11
        ),
        [33, 40, 3, 6, 17, 11, 12, 5, 19, 12, 2]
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

// Both alignments of a synthetic ROM in FS-UAE 3.2.35 CPUEMU_21.
// Remove the overlay via CIA-A before accessing Chip RAM. Durations
// include the two writes and end immediately before STOP.
fn chip_program<const N: usize>(code: &[u16], expected: [[u32; N]; 2]) {
    let mut words = alloc::vec![0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201];
    words.extend_from_slice(code);
    words.extend_from_slice(&[0x4e72, 0x2700]);
    for (start, ticks) in [0x100, 0x102].into_iter().zip(expected) {
        let mut machine = rom_machine(start, &words);
        assert_eq!(rom_durations(&mut machine, N), ticks, "start ${start:X}");
        assert_eq!(
            machine.cpu.pc,
            0x00f8_0000 + start + 2 * u32::try_from(words.len() - 2).unwrap()
        );
    }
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

// CPUEMU_21 op_0839. CIA-B output and CIA-A input share one
// E-clock. Each loop has a write, a bit test, and another write.
#[test]
fn a1200_cia_bit_test_waits_between_drive_select_writes() {
    chip_program(
        &[
            0x41f9, 0xbf, 0xd100, 0x7202, 0x76ff, 0x7000, 0xe388, 0x1083, 0x0839, 5, 0xbf, 0xe001,
            0x10bc, 0xff, 0x51c9, 0xfff0, 0x7601,
        ],
        [
            [
                33, 40, 3, 3, 1, 3, 3, 27, 45, 35, 7, 33, 45, 35, 7, 33, 45, 35, 6, 1,
            ],
            [
                31, 40, 6, 1, 3, 1, 4, 25, 42, 38, 9, 31, 42, 38, 9, 31, 42, 38, 7, 3,
            ],
        ],
    );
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

// CPUEMU_21 op_13c0, op_4a39 and op_1039. A cached loop polling
// CIA-A TOD and timer A high still spends four E-clocks per iteration.
#[test]
fn a1200_cached_cia_timer_poll_waits_for_both_byte_reads() {
    chip_program(
        &[
            0x7009, 0x4e7b, 2, 0x13fc, 8, 0xbf, 0xee01, // enable cache, one-shot
            0x70ff, 0x13c0, 0xbf, 0xe401, 0x13c0, 0xbf, 0xe501, 0x7202, 0x4a39, 0xbf, 0xe801,
            0x6702, 0x7401, 0x1039, 0xbf, 0xe501, 0x4a00, 0x51c9, 0xffec, 0x7601,
        ],
        [
            [
                33, 40, 0, 3, 37, 3, 45, 48, 0, 28, 8, 32, 2, 8, 30, 6, 34, 2, 8, 30, 6, 34, 2, 10,
                1,
            ],
            [
                31, 40, 3, 6, 51, 0, 48, 48, 3, 45, 7, 33, 2, 8, 30, 6, 34, 2, 8, 30, 6, 34, 2, 9,
                3,
            ],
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
fn a1200_cia_control_read_and_write_each_wait_for_an_e_clock() {
    chip_program(
        &[
            0x0239, 0x7f, 0xbf, 0xef01, // ANDI.B #$7F,CRB
            0x41f9, 0xbf, 0xe001, 0x0228, 0x7f, 0xf00, 0x0028, 0x80, 0xf00, 0x4e71,
        ],
        [[33, 40, 80, 3, 65, 68, 3], [31, 40, 80, 6, 82, 68, 0]],
    );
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

// FS-UAE newcpu.cpp mem_access_delay_long_read_ce020. Even aligned
// longwords on the 16-bit custom bus need two separate data strobes.
#[test]
fn a1200_long_beam_read_samples_vhposr_on_the_second_slot() {
    for (start, expected, low) in [
        (0x100, [33, 40, 3, 4, 33, 22, 7, 3, 6, 24, 3], 0x25),
        (0x102, [31, 40, 6, 4, 30, 25, 6, 4, 6, 24, 2], 0x24),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f9, 0xbf, 0xd100, 0x103c, 0x7f,
                0x1080, 0x2039, 0xdf, 0xf004, // MOVE.L VPOSR,D0
                0x0280, 0, 0xffff, 0x4840, 0xe080, // ANDI / SWAP / ASR
                0x2239, 0xdf, 0xf004, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.cpu.dar[0], low << 8);
        assert_eq!(machine.cpu.dar[1], 0x2300_0000 + low + 10);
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

#[test]
fn a1200_external_sync_holds_the_beam_at_the_bplcon0_strobe() {
    for (start, held, live) in [(0x100, 0x1a, 0x2c), (0x102, 0x19, 0x29)] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x33fc, 2, 0xdf, 0xf100, 0x3039,
                0xdf, 0xf006, 0x3239, 0xdf, 0xf006, 0x33fc, 0, 0xdf, 0xf100, 0x3439, 0xdf, 0xf006,
                0x4e71, 0x4e72, 0x2700,
            ],
        );
        machine.run_scanline();
        assert_eq!(&machine.cpu.dar[..3], &[held, held, live]);
    }
}

// Rewriting TALO rephases the bus, but the timer continues counting
// from reset. FS-UAE cia.cpp keeps the remainder in div10.
#[test]
fn a1200_cia_timer_edges_are_independent_of_latch_write_phase() {
    for start in [0x100, 0x102] {
        for (extra, expected) in [(0, 0xff), (1, 0xfe), (2, 0xff)] {
            let mut words = alloc::vec![
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 8, 0xbf, 0xee01, 0x70ff,
            ];
            for _ in 0..=extra {
                words.extend_from_slice(&[0x13c0, 0xbf, 0xe401]);
            }
            words.extend_from_slice(&[
                0x13c0, 0xbf, 0xe501, 0x1039, 0xbf, 0xe401, 0x1239, 0xbf, 0xe401, 0x1439, 0xbf,
                0xe401, 0x4e71, 0x4e72, 0x2700,
            ]);
            let mut machine = rom_machine(start, &words);
            machine.run_scanline();
            assert_eq!(
                &machine.cpu.dar[..3],
                &[u32::MAX, expected, expected - 2],
                "start {start:x}, extra {extra}"
            );
        }
    }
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
fn a1200_pc_indexed_long_copy_fetches_the_destination_after_reading_rom() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x217b, 6, 12, 0x7203, 0x7401, 0x4e71,
        ],
        [[33, 40, 3, 0, 23, 0, 3, 0], [31, 40, 3, 3, 20, 3, 0, 3]],
    );
}

#[test]
fn a1200_copper_restart_waits_for_a_dma_slot_before_loading_cop1lc() {
    for (start, second) in [(0x100, 10), (0x102, 11)] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xffff, 0xfffe,
                0x1000, // Copper end marker
                0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8280, 0xdf, 0xf096, 0x2f0e, 0x7000, 0x7201,
                0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        let mut trace = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, _| trace.push(m.copper.pc));
        assert_eq!(&trace[..6], &[0; 6]);
        assert!(
            trace[6..second].iter().all(|&pc| pc == 0x1002),
            "{trace:x?}"
        );
        assert_eq!(trace[second], 0x1004);
    }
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
fn a1200_displaced_not_reads_irc_before_the_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x4628, 0x0003, 0x4668, 0x0004, 0x46a8, 0x0006, 0x4e71,
        ],
        [[33, 40, 3, 19, 20, 28, 0], [31, 40, 3, 19, 20, 28, 3]],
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

// FS-UAE custom.cpp DMACONR samples BBUSY and BZERO on reads.
// A subsequent DMACON write only retains the control bits.
#[test]
fn a1200_dmaconr_samples_blitter_status_on_word_and_byte_reads() {
    for start in [0x100, 0x102] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x33fc, 0x8240, 0xdf, 0xf096,
                0x33fc, 0x0100, 0xdf, 0xf040, 0x33fc, 0x41, 0xdf, 0xf058, 0x4e71, 0x4e71, 0x4e71,
                0x4e71, 0x4e71, 0x4e71, 0x3039, 0xdf, 0xf002, 0x33fc, 0x8020, 0xdf, 0xf096, 0x1239,
                0xdf, 0xf002, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        let mut samples = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, _| samples.push(m.chipset.dmacon));
        assert_eq!(&machine.cpu.dar[..2], &[0x2240, 0x22]);
        assert_eq!(&samples[11..15], &[0x240, 0x2240, 0x260, 0x2260]);
    }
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

// FS-UAE 3.2.35 decide_blitter_line. MUL.L lets the first dot
// complete before MOVEM tries the write slot of a subsequent dot.
#[test]
fn a1200_single_dot_lines_release_suppressed_destination_slots() {
    for (start, reset, full, single) in [(0x100, 7, 23, 19), (0x102, 9, 18, 14)] {
        for (con1, expected) in [(0x51, full), (0x53, single)] {
            let mut machine = rom_machine(
                start,
                &[
                    0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f9, 0xdf, 0xf000, 0x317c,
                    0x8240, 0x96, 0x217c, 0x0b6a, con1, 0x40, 0x317c, 0xfffc, 0x52, 0x317c, 0x302,
                    0x58, 0x4c01, 0, 0x4e71, 0x4e71, 0x4cd7, 0x1, 0x4e71, 0x4e72, 0x2700,
                ],
            );
            let mut ticks = alloc::vec::Vec::new();
            machine.run_scanline_observed(&mut |m, t| {
                ticks.push(t * 2 + reset - u64::from(m.cpu_clock.phase));
            });
            assert_eq!(
                ticks[11] - ticks[10],
                expected,
                "start {start:x}, BLTCON1 {con1:x}"
            );
        }
    }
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
fn a1200_absolute_dynamic_bit_test_samples_cia_and_chip_ram() {
    chip_program(
        &[
            0x7206, 0x0339, 0x00bf, 0xe001, 0x6602, 0x7000, 0x41f9, 0x00df, 0xf000, 0x3028, 0x0016,
            0x0139, 0x0000, 0x1000, 0x4e71,
        ],
        [
            [33, 40, 0, 40, 6, 5, 11, 16, 0],
            [31, 40, 3, 37, 7, 7, 11, 17, 3],
        ],
    );
}

// FS-UAE inputdevice.cpp cap_check. Drive both unused port pins
// high, release them, drive P9 low, then release it again.
#[test]
fn a1200_floating_pot_pins_retain_their_levels_independently() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f9, 0xdf, 0xf000, 0x317c, 0xff00,
            0x34, 0x3028, 0x16, 0x317c, 0x0f00, 0x34, 0x3228, 0x16, 0x317c, 0x8f00, 0x34, 0x3428,
            0x16, 0x317c, 0x0f00, 0x34, 0x3628, 0x16, 0x4e72, 0x2700,
        ],
    );
    machine.run_scanline();
    assert_eq!(&machine.cpu.dar[..4], &[0x5500, 0x5500, 0x1500, 0x1500]);
    machine.run_scanline();
    assert_eq!(machine.memory.read_custom_reg(custom::POTGOR), 0x1500);
}

#[test]
fn a1200_register_scc_overlaps_the_following_shift() {
    chip_program(
        &[0xb441, 0x5fc3, 0xe048, 0x4880, 0x50c0, 0xe048, 0x4e71],
        [[33, 40, 0, 3, 0, 4, 2, 4, 2], [31, 40, 3, 0, 4, 4, 3, 3, 3]],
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
fn a1200_indirect_long_compare_reads_before_irc() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x0c90, 0x1234, 0x5678, 0x6602, 0x7000, 0x4e71,
        ],
        [[33, 40, 3, 15, 7, 3], [31, 40, 3, 15, 8, 1]],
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
fn a1200_immediate_byte_or_before_indirect_store() {
    chip_program(
        &[0x41f8, 0x1000, 0x0001, 0x0054, 0x1081, 0x4e71],
        [[33, 40, 3, 3, 8, 3], [31, 40, 3, 4, 11, 0]],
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
fn a1200_displaced_byte_copy_fetches_absolute_destination_after_read() {
    chip_program(
        &[0x47f8, 0x1000, 0x13eb, 0x0061, 0x00bf, 0xd100, 0x4e71],
        [[33, 40, 3, 37, 0], [31, 40, 3, 57, 3]],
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

#[test]
fn a1200_pc_relative_long_copy_fetches_destination_after_source() {
    chip_program(
        &[0x47f8, 0x1000, 0x277a, 0xfffc, 0x0004, 0x4e71],
        [[33, 40, 3, 15, 3], [31, 40, 3, 19, 0]],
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

// FS-UAE disk.cpp DISK_update accounts for the time before select
// even with DF0 stopped. At the first HSYNC only the remaining part
// of the line has moved the disk. Measure both reset alignments.
#[test]
fn a1200_disk_register_strobes_split_the_motor_start_line() {
    for (access, residual) in [
        (&[0x33fc, 0x4000, 0xdf, 0xf024][..], [537, 793]), // DSKLEN
        (&[0x33fc, 0x4000, 0xdf, 0xf07e][..], [537, 793]), // DSKSYNC
        (&[0x3039, 0xdf, 0xf01a][..], [793, 1049]),        // DSKBYTR
    ] {
        for (start, ticks) in [0x100, 0x102].into_iter().zip(residual) {
            let mut words = alloc::vec![
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 0xff, 0xbf, 0xd100,
            ];
            words.extend_from_slice(access);
            words.extend_from_slice(&[
                0x13fc, 0x7f, 0xbf, 0xd100, 0x13fc, 0x77, 0xbf, 0xd100, 0x4e71, 0x4e72, 0x2700,
            ]);
            let mut machine = rom_machine(start, &words);
            machine.mount_boot_floppy(0, alloc::vec![0;901_120]);
            machine.run_scanline();
            let drive = &machine.floppy.drives[0];
            assert_eq!(
                (drive.mfm_pos, drive.bit_ticks),
                (27, ticks),
                "{access:x?} at {start:x}"
            );
        }
    }
}

// FS-UAE custom.cpp events_dmal_hsync reserves slots 9 and 11
// for two buffered words. A request in the second half of slot 9
// must wait even though the FIFO drains at the start of the slot.
#[test]
fn a1200_cpu_cannot_reuse_the_slot_of_a_drained_disk_word() {
    let transfer = |reading, late| {
        let opcode = if late { 0x4e75 } else { 0x3010 };
        let mut machine = rom_machine(0x102, &[opcode, 0x4e71, 0x4e72, 0x2700]);
        machine.memory.overlay = false;
        machine.cpu.dar[8] = 0x1000;
        machine.dispatch_register_write(custom::DMACON, 0x8210);
        if reading {
            machine.mount_boot_floppy(0, alloc::vec![0;901_120]);
            let disk = &mut machine.floppy;
            disk.selected = 0xe;
            disk.drives[0].motor = true;
            disk.write_dsklen(0x8002, 0);
            disk.write_dsklen(0x8002, 0);
            for v in 0..2 {
                disk.rotate(crate::events::LINE_CLOCKS, v, true, false);
            }
            assert!(disk.disk_slot(9) && disk.disk_slot(11));
        }
        let mut line = playfield::BitplaneLine::new();
        // A MOVE requests the slot mid-instruction. An RTS can start
        // in that same slot after the previous instruction drained it.
        let start = if late {
            // Match the alignment after a three-longword reset refill.
            machine.cpu_clock.origin = 1;
            machine.cpu_clock.phase = 1;
            machine.cpu.dar[15] = 0x2000;
            machine.memory.chip_ram_mut()[0x2000..0x2004]
                .copy_from_slice(&0x00f8_0104_u32.to_be_bytes());
            machine
                .split_bus()
                .1
                .advance_devices(&mut line, RESET_FETCH_CLOCKS, 0..19, [0, 1]);
            assert_eq!(machine.floppy.dskpt, if reading { 2 } else { 0 });
            19
        } else {
            18
        };
        let phase = machine.cpu_clock.phase;
        let (elapsed, _) = machine.run_cpu_step(
            &mut line,
            RESET_FETCH_CLOCKS + u64::from(start),
            CYCLES_PER_LINE - start,
        );
        elapsed * 2 + machine.cpu_clock.phase - phase
    };
    for late in [false, true] {
        assert_eq!(
            transfer(true, late),
            transfer(false, late) + 4,
            "late={late}"
        );
    }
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
fn a1200_brief_indexed_clear_fetches_irc_before_the_write() {
    chip_program(
        &[
            0x41f8, 0x1000, 0x7002, 0x4230, 0x0002, 0x4270, 0x0002, 0x42b0, 0x0002, 0x4e71,
        ],
        [[33, 40, 3, 0, 11, 12, 12, 3], [31, 40, 3, 3, 12, 12, 12, 0]],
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
        chip_program(
            &[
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
            ],
            expected,
        );
    }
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

// FS-UAE cia.cpp RethinkICRA. Timer B underflows at tick 340.
// ICRA asserts PORTS at tick 370. SWAP puts a dispatch just before
// that edge without changing the timer programming or the bus phase.
#[test]
fn a1200_cia_request_waits_for_the_second_half_of_the_base_clock() {
    for (op, expected) in [
        (0x4e71, [(367, false), (370, true)]),
        (0x4843, [(369, false), (372, true)]),
    ] {
        let mut words = alloc::vec![
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 0x82, 0xbf, 0xed01, 0x13fc, 2,
            0xbf, 0xe601, 0x13fc, 0, 0xbf, 0xe701, 0x13fc, 0x19, 0xbf, 0xef01,
        ];
        words.extend(core::iter::repeat_n(0x4e71, 56));
        words.push(op);
        words.extend(core::iter::repeat_n(0x4e71, 15));
        words.extend_from_slice(&[0x4e72, 0x2700]);
        let mut machine = rom_machine(0x100, &words);
        let mut samples = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, t| {
            samples.push((
                t * 2 + 7 - u64::from(m.cpu_clock.phase),
                m.chipset.intreq & custom::INT_PORTS != 0,
            ));
        });
        assert_eq!(&samples[63..65], &expected);
    }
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
fn a1200_absolute_and_synchronizes_with_the_cia_before_bset() {
    chip_program(
        &[
            0x21fc, 0x7002, 0xc039, 0x1000, 0x21fc, 0x00bf, 0xe001, 0x1004, 0x21fc, 0x1940, 0x0004,
            0x1008, 0x21fc, 0x08f9, 0x0001, 0x100c, 0x21fc, 0x00bf, 0xe001, 0x1010, 0x21fc, 0x4e71,
            0x4e75, 0x1014, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 3, 3, 3, 27, 8, 43, 17, 82, 0, 15, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 3, 4, 4, 25, 8, 39, 17, 82, 0, 13, 3,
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

// FS-UAE 3.2.35 AUDxPER and audio_dmal. A 68020 data strobe can
// precede the next Paula byte edge by a quarter of a colour clock.
// The second half of the transfer then crosses the reload.
#[test]
fn a1200_audio_period_reload_observes_the_write_before_hsync() {
    for (counter, at_hsync, next_slot) in [(2, 338, 337), (3, 335, 334), (4, 1, 335)] {
        let mut m = Emulator::new(MemoryConfig::a1200());
        m.memory.overlay = false;
        m.cpu.pc = 0x100;
        m.cpu.cacr = m68k::CACR_EI;
        m.memory.instruction_cache.tags[..4].copy_from_slice(&[0x101, 0x105, 0x109, 0x10d]);
        m.memory.chip_ram_mut()[0x100..0x104].copy_from_slice(&[0x39, 0x41, 0, 6]); // MOVE.W D1,(6,A4)
        m.cpu.dar[1] = 335;
        m.cpu.dar[12] = 0x00df_f0a0;
        m.cpu_clock.origin = 1;
        m.cpu_clock.phase = 1;
        let ch = &mut m.audio.channels[0];
        ch.phase = crate::audio::AudioPhase::Playing(0);
        ch.period = 339;
        ch.period_counter = counter;
        ch.high_byte = true;
        ch.dma_enabled = true;
        let mut line = playfield::BitplaneLine::new();
        let (elapsed, _) = m.run_cpu_step(&mut line, RESET_FETCH_CLOCKS + 448, 6);
        m.dispatch_guest_writes();
        assert_eq!(elapsed, 6);
        assert_eq!(m.audio.channels[0].period, 335);
        assert_eq!(
            m.audio.channels[0].period_counter, at_hsync,
            "counter={counter}"
        );
        m.split_bus().1.advance_devices(
            &mut line,
            RESET_FETCH_CLOCKS + u64::from(CYCLES_PER_LINE),
            CYCLES_PER_LINE..CYCLES_PER_LINE + 2,
            [0, 0],
        );
        assert_eq!(
            m.audio.channels[0].period_counter, next_slot,
            "counter={counter}"
        );
    }
}
