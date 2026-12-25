// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

type Load = fn(u32, &[u16]) -> Emulator;

// FS-UAE 3.2.35 `CPUEMU_21`, A1200 PAL. These MOVE instructions
// sample the undriven bus first at even addresses and then at odd ones.
// Code in ROM reads zero, WinUAE 07491870 memory.cpp dummy_get_safe.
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
        let words = [
            0x207c, high, low, // MOVEA.L #address,A0
            0x3010, 0x3210, 0x3410, // MOVE.W (A0),D0/D1/D2
            0x2610, 0x1810, // MOVE.L (A0),D3 / MOVE.B (A0),D4
            0x5288, 0x1a10, 0x3c10, // ADDQ.L #1,A0 / MOVE.B and MOVE.W
            0x7e02, 0x4e72, 0x2700,
        ];
        for (load, expected) in [(ram_machine as Load, expected), (rom_machine, [0; 7])] {
            let mut machine = load(start, &words);
            machine.run_scanline();
            assert_eq!(machine.cpu.dar[7], 2);
            assert_eq!(&machine.cpu.dar[..7], &expected);
        }
    }
}

#[test]
fn a1200_open_bus_compare_uses_the_prefetched_word() {
    for (start, sample) in [(0x100, 0x7201), (0x102, 0x6602)] {
        let words = [
            0x207c, 0x00f0, 0x0000, // MOVEA.L #$F00000,A0
            0x0c50, 0x1234, // CMPI.W #$1234,(A0)
            0x6602, 0x7201, 0x7401, 0x4e72, 0x2700,
        ];
        // From ROM, 0 - $1234 borrows.
        for (load, flags) in [(ram_machine as Load, 0x2700), (rom_machine, 0x2709)] {
            let mut machine = load(start, &words);
            machine.step_instruction();
            machine.step_instruction();
            assert_eq!(machine.memory.data_bus, sample);
            assert_eq!(machine.cpu.get_sr(), flags);
        }
    }
}

// get_long_ce020_prefetch preserves the bus sample from the
// first extension word even when the second crosses a longword.
#[test]
fn a1200_open_bus_long_extension_preserves_first_sample() {
    let words = [
        0x3039, 0x00f0, 0x0000, 0x3239, 0x00f0, 0x0000, 0x3439, 0x00f0, 0x0000, 0x7601, 0x4e72,
        0x2700,
    ];
    for (load, expected) in [(ram_machine as Load, [0, 0x3439, 0]), (rom_machine, [0; 3])] {
        let mut machine = load(0x100, &words);
        machine.run_scanline();
        assert_eq!(machine.cpu.dar[3], 1);
        assert_eq!(&machine.cpu.dar[..3], &expected);
    }
}

// WinUAE 07491870 expansion.cpp expamem_init_clear_zero. The empty
// configuration window reads ones on a 68020, whoever executes.
#[test]
fn a1200_empty_autoconfig_window_reads_ones() {
    let words = [
        0x3039, 0x00e8, 0x0000, 0x1239, 0x00e8, 0xffff, 0x3439, 0x00e9, 0x0000, 0x7601, 0x4e72,
        0x2700,
    ];
    for load in [ram_machine as Load, rom_machine] {
        let mut machine = load(0x100, &words);
        machine.run_scanline();
        assert_eq!(machine.cpu.dar[3], 1);
        assert_eq!(&machine.cpu.dar[..2], &[0xffff, 0xff]);
        assert_ne!(machine.cpu.dar[2], 0xffff);
    }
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
// From ROM it reads zero, WinUAE 07491870 cia.cpp clock_bget.
#[test]
fn a1200_empty_clock_port_samples_the_prefetch_bus() {
    for (start, value, ticks) in [(0x100, 0x7201, [7, 8]), (0x102, 0x6602, [5, 12])] {
        let words = [
            0x207c, 0xdc, 0x1c, // MOVEA.L #$DC001C,A0
            0x3010, 0x7201, 0x6602, 0x7401, 0x7601, 0x4e72, 0x2700,
        ];
        let mut machine = ram_machine(start, &words);
        machine.step_instruction();
        machine.step_instruction();
        assert_eq!(machine.cpu.dar[0], value);
        let mut machine = rom_machine(start, &words);
        machine.cpu.dar[0] = 0xffff;
        assert_eq!(rom_durations(&mut machine, 2), ticks);
        assert_eq!(machine.cpu.dar[0], 0);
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
