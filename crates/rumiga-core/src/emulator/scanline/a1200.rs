// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! FS-UAE 3.2.35 `CPUEMU_21`, A1200 PAL, synthetic ROMs.

use super::*;
use crate::memory::MemoryConfig;
use m68k::AddressBus;

mod addressing;
mod arithmetic;
mod branches;
mod bus;
mod interrupts;
mod operands;
mod peripherals;
mod prefetch;
mod transfers;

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

// The same reset, then the program runs from Chip RAM with the overlay off.
fn ram_machine(start: u32, words: &[u16]) -> Emulator {
    let target = 0x2000 + start;
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239,
            0xbf,
            0xe001,
            0x13fc,
            3,
            0xbf,
            0xe201,
            0x4ef9,
            0,
            u16::try_from(target).unwrap(), // JMP target
        ],
    );
    for (pair, word) in machine.memory.chip_ram[target as usize..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(words)
    {
        *pair = word.to_be_bytes();
    }
    for _ in 0..3 {
        machine.step_instruction();
    }
    assert_eq!(machine.cpu.pc, target);
    machine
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
