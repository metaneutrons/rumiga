// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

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
fn a1200_cia_control_read_and_write_each_wait_for_an_e_clock() {
    chip_program(
        &[
            0x0239, 0x7f, 0xbf, 0xef01, // ANDI.B #$7F,CRB
            0x41f9, 0xbf, 0xe001, 0x0228, 0x7f, 0xf00, 0x0028, 0x80, 0xf00, 0x4e71,
        ],
        [[33, 40, 80, 3, 65, 68, 3], [31, 40, 80, 6, 82, 68, 0]],
    );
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
            prime_disk_dma(&mut machine);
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

fn prime_disk_dma(machine: &mut Emulator) {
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
