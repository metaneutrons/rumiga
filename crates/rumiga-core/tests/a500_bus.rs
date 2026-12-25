// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! FS-UAE 3.2.35, A500/512K PAL OCS, accuracy 1, empty expansion slots.
//! `src/memory.cpp` (`map_banks`, `dummy_get_safe`) and `src/newcpu.cpp`
//! (`mem_access_delay_*`). `WinUAE` ab97b12f agrees on the custom banks.
//! Code in ROM reads zero from empty space, `WinUAE` 07491870
//! `memory.cpp` `dummy_get_safe`. See evidence/README.md.

use m68k::AddressBus;
use rumiga_core::{
    custom,
    emulator::Emulator,
    memory::{AmigaMemory, MemoryConfig},
    network::MacAddress,
};

#[test]
fn custom_mirrors_share_registers_and_dispatch_once() {
    let mut m = AmigaMemory::new(MemoryConfig::a500());
    for base in [
        0xc0_0000, 0xc3_f000, 0xd7_fe00, 0xde_0000, 0xdf_0200, 0xdf_fe00,
    ] {
        m.write_word(base + 0x9a, 0x8012);
        assert_eq!(m.read_word(0xdf_f01c), 0x12);
        assert_eq!(m.read_word(base + 0x1c), 0x12);
        assert_eq!(m.read_byte(base + 0x1d), 0x12);
        assert_eq!(
            m.drain_reg_writes().collect::<Vec<_>>(),
            [(custom::INTENA, 0x8012)]
        );
        m.write_word(0xdf_f09a, 0x12);
        assert_eq!(m.read_word(base + 0x1c), 0);
        m.drain_reg_writes().for_each(drop);
        m.write_byte(base + 0x180, 0x0a);
        m.write_byte(base + 0x181, 0xbc);
        assert_eq!(m.drain_reg_writes().collect::<Vec<_>>(), [(0x180, 0xabc)]);
    }
}

#[test]
fn slow_ram_and_gayle_have_priority_over_mirrors() {
    let mut m = AmigaMemory::new(MemoryConfig {
        slow_ram_size: 512 * 1024,
        ..MemoryConfig::a500()
    });
    m.write_word(0xc7_fe9a, 0x8123);
    assert_eq!(m.read_word(0xc7_fe9a), 0x8123);
    assert_eq!(m.read_word(0xdf_f01c), 0);
    m.write_word(0xc8_009a, 0x8040);
    assert_eq!(m.read_word(0xdf_f01c), 0x40);
    for config in [MemoryConfig::a600(), MemoryConfig::a1200()] {
        let mut m = AmigaMemory::new(config);
        for base in [0xc0_0000, 0xd8_0000, 0xde_0000] {
            m.write_word(base + 0x9a, 0x8010);
        }
        assert_eq!(m.read_word(0xdf_f01c), 0);
        assert_eq!(m.drain_reg_writes().count(), 0);
    }
}

#[test]
fn floating_bus_follows_word_and_byte_transfers() {
    let mut m = AmigaMemory::new(MemoryConfig::a500());
    m.overlay = false;
    m.write_long(0x100, 0x1234_abcd);
    assert_eq!(m.read_long(0x20_0000), 0xabcd_abcd);
    assert_eq!(m.read_word(0x100), 0x1234);
    assert_eq!(m.read_byte(0xf0_0001), 0x34);
    assert_eq!(m.read_word(0xf0_0000), 0x3434);
    m.write_byte(0x100, 0x97);
    assert_eq!(m.read_word(0xf0_0000), 0x9797);
    let mut later = AmigaMemory::new(MemoryConfig::a1200());
    later.write_word(0x100, 0x1234);
    assert_eq!(later.read_word(0xf0_0000), 0xffff);
}

#[test]
fn empty_zorro_slot_floats_until_a_board_responds() {
    let mut m = AmigaMemory::new(MemoryConfig::a500());
    m.write_word(0x100, 0x1234);
    assert_eq!(m.read_byte(0xe8_0002), 0x12);
    m.enable_a2065(MacAddress::A2065_COMPATIBLE_DEFAULT);
    assert_eq!(m.read_byte(0xe8_0002), 0x10);
    m.write_byte(0xe8_0048, 0xea);
    m.write_word(0x100, 0xabcd);
    assert_eq!(m.read_byte(0xe8_0002), 0xab);
}

#[test]
fn prefetch_drives_an_unclaimed_data_read() {
    let mut e = Emulator::new(MemoryConfig::a500());
    e.memory.overlay = false;
    e.cpu.pc = 0x100;
    e.cpu.dar[8] = 0xf0_0000;
    // MOVE.W (A0),D0 followed by two distinct instruction words.
    e.memory.write_long(0x100, 0x3010_7403);
    e.memory.write_word(0x104, 0x4e71);
    e.cpu.full_prefetch(&mut e.memory);
    e.step_instruction();
    assert_eq!(e.cpu.dar[0], 0x7403);
}

// The overlay, the $E0 mirror and the ROM itself count as ROM code.
// The same instruction in Chip RAM samples the prefetched word.
#[test]
fn rom_code_reads_zero_from_empty_space() {
    let program = [0x30, 0x10, 0x74, 0x03, 0x4e, 0x71]; // MOVE.W (A0),D0
    let mut rom = vec![0; 256 * 1024];
    rom[0x100..0x106].copy_from_slice(&program);
    for (pc, overlay, expected) in [
        (0x00_0100, true, 0),
        (0xe0_0100, false, 0),
        (0xfc_0100, false, 0),
        (0x00_0100, false, 0x7403),
    ] {
        for address in [0x20_0000, 0xe8_0000, 0xf0_0000] {
            let mut machine = Emulator::new(MemoryConfig::a500());
            machine.load_rom(&rom);
            machine.memory.chip_ram[0x100..0x106].copy_from_slice(&program);
            machine.memory.overlay = overlay;
            machine.cpu.pc = pc;
            machine.cpu.dar[0] = 0xffff;
            machine.cpu.dar[8] = address;
            machine.cpu.full_prefetch(&mut machine.memory);
            machine.step_instruction();
            assert_eq!(machine.cpu.dar[0], expected, "${pc:X} ${address:X}");
        }
    }
}

// An empty slot reflects the word actually fetched, including the byte
// lane selected by the effective address. The instruction stream uses an
// arbitrary displacement and arbitrary following opcode.
#[test]
fn empty_slot_returns_the_prefetched_high_byte() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.overlay = false;
    machine.cpu.pc = 0x100;
    machine.cpu.dar[8] = 0xe8_0000;
    machine.memory.write_long(0x100, 0x1228_0006); // MOVE.B 6(A0),D1
    machine.memory.write_word(0x104, 0x7601); // MOVEQ #1,D3
    machine.cpu.full_prefetch(&mut machine.memory);
    machine.step_instruction();
    assert_eq!(machine.cpu.dar[1], 0x76);
}

#[test]
fn long_access_crossing_the_end_of_slow_ram_decodes_each_word() {
    let mut memory = AmigaMemory::new(MemoryConfig {
        slow_ram_size: 512 * 1024,
        ..MemoryConfig::a500()
    });
    memory.write_long(0xc7_fffe, 0x1234_abcd);
    assert_eq!(memory.read_word(0xc7_fffe), 0x1234);
    assert_eq!(memory.drain_reg_writes().collect::<Vec<_>>(), [(0, 0xabcd)]);
}
