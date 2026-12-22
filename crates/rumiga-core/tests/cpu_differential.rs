// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Hermetic differential evidence for the active 68k core.
//!
//! The independent `m68000` workspace crate and frozen checkpoints cover
//! the 68000. The 68020 register test follows the processor manual.

use m68000::{M68000, cpu_details::Mc68000};
use rumiga_core::{emulator::Emulator, memory::MemoryConfig};

const ROM_BASE: u32 = 0x00FC_0000;
const INITIAL_SSP: u32 = 0x0007_FFFC;
const START_OFFSET: u32 = 8;

const PROGRAM: [u16; 5] = [
    0x7005, // MOVEQ #5,D0
    0x72FF, // MOVEQ #-1,D1
    0x5280, // ADDQ.L #1,D0
    0x4E71, // NOP
    0x60FE, // BRA.S *
];

#[derive(Debug)]
struct Checkpoint {
    pc_offset: u32,
    d0: u32,
    d1: u32,
    sr: u16,
}

const CHECKPOINTS: [Checkpoint; PROGRAM.len()] = [
    Checkpoint {
        pc_offset: 10,
        d0: 5,
        d1: 0,
        sr: 0x2700,
    },
    Checkpoint {
        pc_offset: 12,
        d0: 5,
        d1: u32::MAX,
        sr: 0x2708,
    },
    Checkpoint {
        pc_offset: 14,
        d0: 6,
        d1: u32::MAX,
        sr: 0x2700,
    },
    Checkpoint {
        pc_offset: 16,
        d0: 6,
        d1: u32::MAX,
        sr: 0x2700,
    },
    Checkpoint {
        pc_offset: 16,
        d0: 6,
        d1: u32::MAX,
        sr: 0x2700,
    },
];

fn write_long(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn build_rumiga_rom() -> Vec<u8> {
    let mut rom = vec![0; 256 * 1024];
    write_long(&mut rom, 0, INITIAL_SSP);
    write_long(&mut rom, 4, ROM_BASE + START_OFFSET);

    for (index, opcode) in PROGRAM.into_iter().enumerate() {
        let offset = START_OFFSET as usize + index * 2;
        rom[offset..offset + 2].copy_from_slice(&opcode.to_be_bytes());
    }

    rom
}

fn build_reference_memory() -> Vec<u8> {
    let mut memory = vec![0; 64];
    write_long(&mut memory, 0, INITIAL_SSP);
    write_long(&mut memory, 4, START_OFFSET);

    for (index, opcode) in PROGRAM.into_iter().enumerate() {
        let offset = START_OFFSET as usize + index * 2;
        memory[offset..offset + 2].copy_from_slice(&opcode.to_be_bytes());
    }

    memory
}

#[test]
fn synthetic_boot_trace_matches_reference_and_frozen_checkpoints() {
    let mut rumiga = Emulator::new(MemoryConfig::a500());
    rumiga.load_rom(&build_rumiga_rom());

    let mut reference = M68000::<Mc68000>::new();
    let mut reference_memory = build_reference_memory();

    assert_eq!(rumiga.cpu.pc, ROM_BASE + START_OFFSET);
    assert_eq!(rumiga.cpu.dar[15], INITIAL_SSP);

    for (step, expected) in CHECKPOINTS.iter().enumerate() {
        rumiga.step_instruction();
        let reference_cycles = reference.interpreter(reference_memory.as_mut_slice());
        assert!(reference_cycles > 0, "reference stopped at step {step}");

        let rumiga_pc = rumiga
            .cpu
            .pc
            .checked_sub(ROM_BASE)
            .expect("Rumiga PC left the synthetic ROM");
        let reference_pc = reference.regs.pc.0;
        let reference_sr = u16::from(reference.regs.sr);
        let reference_data = reference.regs.d.map(|register| register.0);
        let reference_a7 = reference.regs.a(7);

        assert_eq!(rumiga_pc, expected.pc_offset, "Rumiga PC at step {step}");
        assert_eq!(
            reference_pc, expected.pc_offset,
            "reference PC at step {step}"
        );
        assert_eq!(rumiga.cpu.dar[0], expected.d0, "Rumiga D0 at step {step}");
        assert_eq!(
            reference.regs.d[0].0, expected.d0,
            "reference D0 at step {step}"
        );
        assert_eq!(rumiga.cpu.dar[1], expected.d1, "Rumiga D1 at step {step}");
        assert_eq!(
            reference.regs.d[1].0, expected.d1,
            "reference D1 at step {step}"
        );
        assert_eq!(rumiga.cpu.get_sr(), expected.sr, "Rumiga SR at step {step}");
        assert_eq!(reference_sr, expected.sr, "reference SR at step {step}");

        assert_eq!(rumiga_pc, reference_pc, "differential PC at step {step}");
        assert_eq!(
            rumiga.cpu.dar[..8],
            reference_data,
            "differential data registers at step {step}"
        );
        assert_eq!(
            rumiga.cpu.get_sr(),
            reference_sr,
            "differential SR at step {step}"
        );
        assert_eq!(rumiga.cpu.dar[15], INITIAL_SSP, "Rumiga A7 at step {step}");
        assert_eq!(reference_a7, INITIAL_SSP, "reference A7 at step {step}");
        assert_eq!(
            rumiga.cpu.dar[15], reference_a7,
            "differential A7 at step {step}"
        );
    }
}

/// Both cores execute from RAM with the same vector table. Compare every
/// register, the condition codes and every byte in the fixture after each
/// instruction, including the stack writes left behind by a pop.
fn compare_ram_program(words: &[u16]) -> Emulator {
    const START: usize = 0x100;
    let mut ram = vec![0_u8; 0x1000];
    write_long(&mut ram, 0, 0x1000);
    write_long(&mut ram, 4, u32::try_from(START).unwrap());
    for (dest, word) in ram[START..].as_chunks_mut::<2>().0.iter_mut().zip(words) {
        dest.copy_from_slice(&word.to_be_bytes());
    }

    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.overlay = false;
    machine.memory.chip_ram_mut()[..ram.len()].copy_from_slice(&ram);
    machine.cpu.reset(&mut machine.memory);
    let mut reference = M68000::<Mc68000>::new();
    let end = u32::try_from(START + words.len() * 2).unwrap();
    for _ in 0..words.len() {
        let pc = machine.cpu.pc;
        machine.step_instruction();
        let (cycles, exception) = reference.interpreter_exception(ram.as_mut_slice());
        assert_eq!(exception, None, "reference exception at {pc:#x}");
        assert!(cycles > 0);
        assert_eq!(machine.cpu.pc, reference.regs.pc.0, "PC after {pc:#x}");
        assert_eq!(
            machine.cpu.get_sr(),
            u16::from(reference.regs.sr),
            "SR after {pc:#x}"
        );
        for reg in 0..8_u8 {
            let i = usize::from(reg);
            assert_eq!(
                machine.cpu.dar[i], reference.regs.d[i].0,
                "D{reg} after {pc:#x}"
            );
            assert_eq!(
                machine.cpu.dar[i + 8],
                reference.regs.a(reg),
                "A{reg} after {pc:#x}"
            );
        }
        let diff = machine
            .memory
            .chip_ram()
            .iter()
            .zip(&ram)
            .position(|(a, b)| a != b);
        assert_eq!(diff, None, "first differing byte after {pc:#x}");
        if machine.cpu.pc == end {
            return machine;
        }
    }
    panic!("program did not reach {end:#x}");
}

#[test]
fn memory_addressing_and_stack_round_trip_match_reference() {
    let machine = compare_ram_program(&[
        0x7000, // MOVEQ #0,D0 sets a defined Z flag before MOVEA preserves it
        0x307c, 0x0200, // MOVEA.W #$200,A0
        0x203c, 0x8123, 0x4567, // MOVE.L #$81234567,D0
        0x20c0, // MOVE.L D0,(A0)+
        0x317c, 0xabcd, 0x0002, // MOVE.W #$abcd,2(A0)
        0x2220, // MOVE.L -(A0),D1
        0x3428, 0x0006, // MOVE.W 6(A0),D2
        0x2f01, // MOVE.L D1,-(A7)
        0x261f, // MOVE.L (A7)+,D3
        0x4850, // PEA (A0)
        0x225f, // MOVEA.L (A7)+,A1
        0x4e56, 0xfff8, // LINK A6,#-8
        0x4e5e, // UNLK A6
    ]);
    assert_eq!(machine.cpu.dar[3], 0x8123_4567);
    assert_eq!(machine.cpu.dar[9], 0x200);
    assert_eq!(machine.cpu.dar[15], 0x1000);
    assert_eq!(&machine.memory.chip_ram()[0x206..0x208], &[0xab, 0xcd]);
}

#[test]
fn arithmetic_bit_operations_and_flags_match_reference() {
    let machine = compare_ram_program(&[
        0x7007, 0x7203, // MOVEQ #7,D0 and MOVEQ #3,D1
        0xc0c1, // MULU.W D1,D0
        0x80c1, // DIVU.W D1,D0
        0xd081, // ADD.L D1,D0
        0x9081, // SUB.L D1,D0
        0xb081, // CMP.L D1,D0
        0x0280, 0x0000, 0x00ff, // ANDI.L #$ff,D0
        0x0040, 0x0080, // ORI.W #$80,D0
        0x0a00, 0x0080, // EORI.B #$80,D0
        0x0800, 0x0001, // BTST #1,D0
        0x08c0, 0x001f, // BSET #31,D0
        0x0840, 0x0000, // BCHG #0,D0
        0x0880, 0x001f, // BCLR #31,D0
        0xe388, 0xe288, // LSL.L #1,D0 and LSR.L #1,D0
        0xe398, 0xe298, // ROL.L #1,D0 and ROR.L #1,D0
        0x4480, // NEG.L D0
        0x4680, // NOT.L D0
        0x4840, 0x4840, // SWAP D0 twice
        0x4a80, // TST.L D0
    ]);
    assert_eq!(machine.cpu.dar[0], 5);
    assert_eq!(machine.cpu.get_sr() & 0x0f, 0);
}

#[test]
fn movem_preserves_sparse_register_order_and_sign_extends_words() {
    let machine = compare_ram_program(&[
        0x70ff, // MOVEQ #-1,D0
        0x7e42, // MOVEQ #$42,D7
        0x307c, 0x0200, // MOVEA.W #$200,A0
        0x4890, 0x0081, // MOVEM.W D0/D7,(A0)
        0x4c98, 0x0042, // MOVEM.W (A0)+,D1/D6
    ]);
    assert_eq!(
        &machine.memory.chip_ram()[0x200..0x204],
        &[0xff, 0xff, 0, 0x42]
    );
    assert_eq!(machine.cpu.dar[1], u32::MAX);
    assert_eq!(machine.cpu.dar[6], 0x42);
    assert_eq!(machine.cpu.dar[8], 0x204);
}

// M68020 User's Manual, section 4.3.1 (CACR).
// https://www.nxp.com/docs/en/reference-manual/M68020UM.pdf#page=51
// The first register divergence from m68k 0.1.5 in the A1200 boot trace
// was a MOVEC read after writing 0x0a09. Only E and F may read back.
#[test]
fn a1200_movec_reads_only_persistent_cache_control_bits() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    machine.memory.overlay = false;
    machine.cpu.set_sr(0x2700);
    machine.memory.chip_ram_mut()[0x100..0x108].copy_from_slice(&[
        0x4e, 0x7b, 0x00, 0x02, // MOVEC D0,CACR
        0x4e, 0x7a, 0x20, 0x02, // MOVEC CACR,D2
    ]);
    for (write, expected) in [(0x0a09, 1), (0xffff_ffff, 3), (0x0c, 0)] {
        machine.cpu.pc = 0x100;
        machine.cpu.dar[0] = write;
        machine.step_instruction();
        machine.step_instruction();
        assert_eq!(machine.cpu.pc, 0x108);
        assert_eq!(machine.cpu.dar[2], expected);
    }
}
