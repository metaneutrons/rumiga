// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! FS-UAE 3.2.35, cycle-exact A500/512K PAL. Measured with the dispatch
//! probe in scripts/fsuae on this synthetic ROM. All times are relative
//! to the first instruction after the two reset prefetches.

use rumiga_core::{custom, emulator::Emulator, memory::MemoryConfig, video::VideoStandard};

fn machine(code: &[u16]) -> Emulator {
    boot(vec![0; 256 * 1024], code)
}

fn boot(rom: Vec<u8>, code: &[u16]) -> Emulator {
    boot_standard(rom, code, VideoStandard::Pal)
}

fn boot_standard(mut rom: Vec<u8>, code: &[u16], video_standard: VideoStandard) -> Emulator {
    let words = [4, 0, 0xfc, 8]
        .into_iter()
        .chain(code.iter().copied())
        .chain([0x60fe]);
    for (out, word) in rom.as_chunks_mut::<2>().0.iter_mut().zip(words) {
        out.copy_from_slice(&word.to_be_bytes());
    }
    let mut machine = Emulator::new(MemoryConfig {
        video_standard,
        ..MemoryConfig::a500()
    });
    machine.load_rom(&rom);
    machine
}

// FS-UAE 3.2.35 cold reset trace and CIA_reset. The 68000 has
// already fetched the instruction pair at the first dispatch.
#[test]
fn reset_exposes_the_prefetched_opcode_and_cia_toggle_mode() {
    let mut emu = machine(&[
        0x0239, 0x7f, 0xbf, 0xdf00, // ANDI.B #$7f,CIAB_CRB
        0x4e71,
    ]);
    assert_eq!(emu.cpu.get_sr(), 0x2700);
    assert_eq!(emu.cpu.prefetch_count, 2);
    assert_eq!(emu.cpu.prefetch_queue, [0x0239, 0x7f]);
    emu.step_instruction();
    assert_eq!(emu.cpu.get_sr() & 4, 0);
    let cia = emu.memory.cia.borrow();
    for chip in [&cia.cia_a, &cia.cia_b] {
        assert_eq!((chip.cra, chip.crb), (4, 4));
    }
}

// FS-UAE 3.2.35 WriteCIAA, CIAA_tod_handler and ciaa_checkalarm.
#[test]
fn tod_starts_on_low_write_and_latches_even_a_masked_alarm() {
    let mut cia = rumiga_core::cia::CiaState::new();
    cia.tick_tod();
    assert_eq!(cia.tod, [0; 3]);
    cia.write(8, 0);
    assert!(!cia.irq_pending());
    assert_eq!(cia.read(13), 4);
    assert_eq!(cia.read(13), 0);
    cia.write(15, 0x80);
    cia.write(8, 1);
    cia.write(15, 0);
    cia.write(13, 0x84);
    cia.tick_tod();
    assert!(cia.irq_pending());
    assert_eq!(cia.read(13), 0x84);
    cia.write(10, 0);
    cia.tick_tod();
    assert_eq!(cia.tod[0], 1);
    cia.write(8, 2);
    cia.tick_tod();
    assert_eq!(cia.tod[0], 3);
}

// FS-UAE 3.2.35 dispatch trace. Both MOVE.Bs start on line 4 and
// retire on line 5. One extra NOP moves the data cycle past VSYNC.
#[test]
fn cia_a_tod_changes_between_bus_reads_straddling_pal_sync_end() {
    for (nops, first, value) in [(2, 2276, 1), (3, 2286, 2)] {
        let read = [0x1039, 0xbf, 0xe801]; // MOVE.B CIAA_TODLO,D0
        let mut code = vec![0x13fc, 1, 0xbf, 0xe801]; // start TOD at 1
        code.extend(read.repeat(74));
        code.extend(vec![0x4e71; nops]);
        code.extend(read.repeat(2));
        code.extend([0x4e72, 0x2700]);
        let mut emu = machine(&code);
        let mut samples = Vec::new();
        emu.run_frame_observed(|emu, clock| {
            if clock >= 2270 {
                samples.push((clock, emu.cpu.dar[0]));
            }
        });
        assert_eq!(samples, [(first, value), (first + 30, 2)]);
        assert_eq!(emu.memory.cia.borrow().cia_a.tod[0], 2);
    }
}

// Source: FS-UAE custom.cpp hsync_handler_post and include/custom.h.
#[test]
fn stopped_cpu_clocks_tod_at_sync_end_once_per_field() {
    for (standard, line) in [(VideoStandard::Pal, 5), (VideoStandard::Ntsc, 6)] {
        let code = [0x13fc, 1, 0xbf, 0xe801, 0x4e72, 0x2700];
        let mut emu = boot_standard(vec![0; 256 * 1024], &code, standard);
        for _ in 0..line {
            emu.run_scanline();
        }
        assert_eq!(emu.memory.cia.borrow().cia_a.tod[0], 1);
        let mut emu = Emulator::restore(emu.suspend().snapshot()).unwrap();
        emu.run_scanline();
        assert_eq!(emu.memory.cia.borrow().cia_a.tod[0], 2);
        emu.run_frame();
        assert_eq!(emu.memory.cia.borrow().cia_a.tod[0], 3);
    }
}

#[test]
fn external_sync_without_a_source_suppresses_cia_a_tod() {
    let mut emu = machine(&[
        0x13fc, 1, 0xbf, 0xe801, // start TOD
        0x33fc, 2, 0xdf, 0xf100, // BPLCON0.ERSY
        0x4e72, 0x2700,
    ]);
    emu.run_frame();
    assert_eq!(emu.memory.cia.borrow().cia_a.tod[0], 1);
}

fn timer_probe() -> Emulator {
    let mut code = vec![0x4e71; 3];
    for (reg, value) in [(2, 3), (0, 2), (4, 2), (5, 0), (13, 0x81), (14, 9)] {
        // MOVE.B #value,CIA-A register. Start timer A in one-shot mode.
        code.extend([0x13fc, value, 0xbf, 0xe001 + (reg << 8)]);
    }
    code.extend([0x4e71; 24]);
    for reg in [13, 4, 14] {
        code.extend([0x1039, 0xbf, 0xe001 + (reg << 8)]); // MOVE.B reg,D0
    }
    code.extend([0x33fc, custom::INT_PORTS, 0xdf, 0xf09c]); // clear INTREQ
    code.extend([0x4e71; 5]);
    machine(&code)
}

// FS-UAE 3.2.35 CIA_vsync_prehandler reschedules ev_cia at the
// field boundary, exactly when the data transfer starts here.
#[test]
fn cia_access_on_the_field_boundary_uses_the_new_e_clock_phase() {
    let mut code = vec![0x4e71; 35_410];
    code.extend([0x1039, 0xbf, 0xe801, 0x4e71]); // MOVE.B CIAA_TODLO,D0
    let mut emu = machine(&code);
    let mut samples = Vec::new();
    for _ in 0..2 {
        emu.run_frame_observed(|_, time| {
            if (141_640..141_670).contains(&time) {
                samples.push(time);
            }
        });
    }
    assert_eq!(samples, [141_640, 141_662, 141_666]);
}

#[test]
fn cia_transfers_follow_e_clock_phase_and_timer_rescheduling() {
    let mut clocks = Vec::new();
    timer_probe().run_frame_observed(|_, time| {
        if clocks.len() < 38 {
            clocks.push(time);
        }
    });
    assert_eq!(&clocks[..10], &[0, 4, 8, 12, 46, 76, 106, 140, 174, 204]);
    assert_eq!(&clocks[33..], &[300, 326, 356, 386, 406]);
}

#[test]
fn timer_interrupt_becomes_visible_within_the_line_and_survives_icr_read() {
    let mut samples = Vec::new();
    timer_probe().run_frame_observed(|emu, time| {
        if samples.len() < 38 {
            samples.push((time, emu.chipset.intreq, emu.cpu.dar[0]));
        }
    });
    let ports = custom::INT_PORTS;
    let first = samples.iter().find(|row| row.1 & ports != 0).unwrap();
    assert_eq!(first.0, 260);
    // Ignore unrelated keyboard serial data. The timer flag and IR must
    // both be readable, and acknowledging the CIA leaves Paula latched.
    assert_eq!(samples[34].2 & 0x81, 0x81);
    assert_eq!(samples[35].2, 2);
    assert_eq!(samples[36].2, 8);
    assert_ne!(samples[36].1 & ports, 0);
    assert_eq!(samples[37].1 & ports, 0);
}

#[test]
fn vblank_request_follows_the_start_of_line_zero() {
    let mut machine = machine(&[0x4e71, 0x4e71, 0x33fc, custom::INT_VERTB, 0xdf, 0xf09c]);
    let mut requests = Vec::new();
    machine.run_frame_observed(|emu, _| {
        if requests.len() < 4 {
            requests.push(emu.chipset.intreq & custom::INT_VERTB);
        }
    });
    assert_eq!(requests, [0, custom::INT_VERTB, custom::INT_VERTB, 0]);
    assert_eq!(machine.chipset.intreq & custom::INT_VERTB, 0);
}

#[test]
fn stopped_cpu_keeps_fractional_e_clocks_across_lines() {
    let mut machine = machine(&[0x4e72, 0x2700]); // STOP
    machine.memory.cia.borrow_mut().cia_b.cra = 1;
    for _ in 0..5 {
        machine.run_scanline();
    }
    assert_eq!(machine.memory.cia.borrow().cia_b.timer_a, 0xffff - 227);
}

// FS-UAE CIA_vsync_prehandler calls CIA_handler on the field boundary.
// 35412 NOPs reach the exact end of a short PAL field with no overrun.
#[test]
fn vsync_reschedules_bus_access_without_restarting_the_timers() {
    let mut code = vec![0x4e71; 35_412];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    let mut emu = machine(&code);
    emu.memory.cia.borrow_mut().cia_b.cra = 1;
    emu.run_frame();
    let mut emu = Emulator::restore(emu.suspend().snapshot()).unwrap();
    let mut clocks = Vec::new();
    emu.run_frame_observed(|e, time| {
        if clocks.len() < 3 {
            clocks.push((time, e.memory.cia.borrow().cia_b.timer_a));
        }
    });
    assert_eq!(
        clocks,
        [(141_648, 51_370), (141_682, 51_366), (141_712, 51_363)]
    );
}

// FS-UAE 3.2.35 src/custom.cpp INT_PROCESSING_DELAY = 3 colour clocks.
// With CIA-A's level-2 vector installed, the first handler dispatch is
// clock 426 in the probe, 418 clocks after the first instruction.
#[test]
fn cia_a_wakes_stop_and_reaches_the_handler_before_hsync() {
    let code = [
        0x4e71, 0x4e71, 0x4e71, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf,
        0xe001, // release overlay
        0x23fc, 0xfc, 0x0200, 0, 0x68, // level 2 vector
        0x33fc, 0xc008, 0xdf, 0xf09a, // INTENA master and PORTS
        0x13fc, 8, 0xbf, 0xe401, 0x13fc, 0, 0xbf, 0xe501, // latch
        0x13fc, 0x81, 0xbf, 0xed01, 0x13fc, 9, 0xbf, 0xee01, // IRQ and start
        0x4e72, 0x2000, 0x60fe,
    ];
    let mut rom = vec![0; 256 * 1024];
    // FS-UAE reads the vector number from $FFFFF5 in the ROM on IACK.
    rom[0x3fff5] = 26;
    rom[0x200..0x204].copy_from_slice(&[0x72, 3, 0x60, 0xfe]);
    let mut machine = boot(rom, &code);
    let mut entry = None;
    machine.run_frame_observed(|e, clock| {
        if e.cpu.pc == 0xfc_0200 {
            entry.get_or_insert_with(|| (clock, e.cpu.get_sr(), e.chipset.intreq));
        }
    });
    assert_eq!(
        entry,
        Some((418, 0x2200, custom::INT_VERTB | custom::INT_PORTS))
    );
    assert_eq!(machine.cpu.dar[1], 3);
}

// FS-UAE custom.cpp reserves the final strobe and refresh slots 1, 3,
// and 5. A long transfer may cross the line after the first word.
#[test]
fn chip_ram_strobe_stalls_only_the_contending_word() {
    let mut code = vec![0x4e71; 3];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    code.extend([0x4e71; 93]);
    // MOVE.L D0,(A0) then two MOVE.L (A0),D1 and another write.
    code.extend([0x2080, 0x2210, 0x2210, 0x2080]);
    let mut clocks = Vec::new();
    machine(&code).run_frame_observed(|_, time| {
        if clocks.len() < 103 {
            clocks.push(time);
        }
    });
    assert_eq!(&clocks[98..], &[448, 462, 474, 486, 498]);
}

// FS-UAE custom.cpp: the CPU sees the beam on each VPOSR/VHPOSR bus
// transfer. Read across two line boundaries, including HPOS zero.
#[test]
fn refresh_arbitrates_custom_registers_and_beam_reads_sample_the_data_cycle() {
    let mut code = vec![0x4e71; 3];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    code.extend([0x4e71; 92]);
    code.extend([0x33fc, 0x4000, 0xdf, 0xf09a]);
    for _ in 0..26 {
        code.extend([0x2039, 0xdf, 0xf004]);
    }
    let mut samples = Vec::new();
    machine(&code).run_frame_observed(|e, time| {
        if samples.len() < 125 {
            samples.push((time, e.cpu.dar[0]));
        }
    });
    assert_eq!(&samples[97..100], &[(444, 0), (466, 0), (486, 0x111)]);
    assert_eq!(
        &samples[119..122],
        &[(886, 0x1d9), (906, 0x100), (928, 0x20b)]
    );
}

#[test]
fn invalid_clock_phases_fail_before_restore() {
    let state = machine(&[]).suspend().snapshot();
    let mut invalid = state.clone();
    invalid.memory.cia.bus_phase = 10;
    assert!(Emulator::restore(invalid).is_err());
    // 21 base clocks until IPL. A 68000 cannot stop on a half clock.
    let mut valid = state.clone();
    valid.memory.cia.cia_a.irq_delay = 42;
    assert!(Emulator::restore(valid).is_ok());
    for ticks in [41, 44] {
        let mut invalid = state.clone();
        invalid.memory.cia.cia_a.irq_delay = ticks;
        assert!(Emulator::restore(invalid).is_err());
    }
    let mut invalid = state;
    invalid.memory.cia.cia_b.start_delay[0] = 4;
    assert!(Emulator::restore(invalid).is_err());
}

// FS-UAE 3.2.35 CPUEMU_13 JSR absolute long, WinUAE ab97b12f
// op_4eb9_13_ff. At HPOS 3 the order of target fetch and stack write
// determines whether the stack collides with the refresh at HPOS 5.
#[test]
fn jsr_fetches_the_first_target_word_before_accessing_the_chip_stack() {
    let mut rom = vec![0; 256 * 1024];
    rom[0x200..0x204].copy_from_slice(&[0x4e, 0x71, 0x60, 0xfe]);
    let mut code = vec![0x4e71; 3];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    code.extend([0x4e71; 96]);
    code.extend([0x4eb9, 0xfc, 0x0200]);
    let mut samples = Vec::new();
    boot(rom, &code).run_frame_observed(|e, clock| {
        if samples.len() < 103 {
            samples.push((clock, e.cpu.pc, e.cpu.dar[15]));
        }
    });
    assert_eq!(
        &samples[101..],
        &[(460, 0xfc_00de, 0x40000), (480, 0xfc_0200, 0x3fffc)]
    );
}

// FS-UAE 3.2.35 src/custom.cpp BPLCON0, issyncstopped, GETHPOS/GETVPOS.
// No external genlock source. The live raster crosses a line while
// VHPOSR holds the value from the ERSY write.
#[test]
fn external_sync_without_a_source_holds_beam_readback_until_released() {
    let mut code = vec![0x4e71; 3];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    code.extend([0x4e71; 5]);
    code.extend([0x33fc, 0x0102, 0xdf, 0xf100, 0x3039, 0xdf, 0xf006]);
    code.extend([0x4e71; 130]);
    code.extend([
        0x3039, 0xdf, 0xf006, 0x33fc, 0, 0xdf, 0xf100, 0x3039, 0xdf, 0xf006,
    ]);
    let mut emu = machine(&code);
    emu.run_scanline();
    assert_eq!(emu.cpu.dar[0], 0x3b);
    let mut emu = Emulator::restore(emu.suspend().snapshot()).unwrap();
    let mut reads = Vec::new();
    emu.run_frame_observed(|e, clock| {
        if clock == 668 || clock == 704 {
            reads.push(e.cpu.dar[0]);
        }
    });
    assert_eq!(reads, [0x3b, 0x17e]);
}

fn masked_vblank_program() -> (Vec<u8>, Vec<u16>) {
    let mut rom = vec![0; 256 * 1024];
    rom[0x3fff7] = 27; // level 3 IACK
    rom[0x30000..0x30004].copy_from_slice(&[0x72, 3, 0x60, 0xfe]);
    let mut code = vec![0x4e71; 3];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    code.extend([
        0x23fc, 0xff, 0, 0, 0x6c, // vector 27
        0x33fc, 0x20, 0xdf, 0xf09c, 0x33fc, 0xc020, 0xdf, 0xf09a,
    ]);
    (rom, code)
}

fn vblank_program() -> (Vec<u8>, Vec<u16>) {
    let (rom, mut code) = masked_vblank_program();
    code.extend([0x46fc, 0x2000, 0x6002, 0x4e71]);
    (rom, code)
}

// FS-UAE 3.2.35 op_20c0_13 samples IPL after both writes. The strobe
// delays the first word to line 0, placing the final prefetch at +8.
#[test]
fn move_long_can_take_vertb_before_the_next_instruction_across_field_wrap() {
    let (rom, mut code) = vblank_program();
    code.extend(vec![0x4e71; 35_369]);
    code.extend([0x20c1, 0x7401]); // MOVE.L D1,(A0)+ then MOVEQ #1,D2
    let mut emu = boot(rom, &code);
    emu.run_frame();
    // The raster boundary precedes VERTB despite the CPU overrun.
    assert_eq!(emu.chipset.intreq & custom::INT_VERTB, 0);
    let mut emu = Emulator::restore(emu.suspend().snapshot()).unwrap();
    let mut first = None;
    emu.run_frame_observed(|e, t| {
        first.get_or_insert((t, e.cpu.pc, e.cpu.dar[2], e.chipset.intreq));
    });
    assert_eq!(first, Some((141_704, 0xff_0000, 0, custom::INT_VERTB)));
}

fn enable_vblank_copper(code: &mut Vec<u16>) {
    write_copper_list(code, &[(0x180, 0xabc), (0x182, 0x333), (0xffff, 0xfffe)]);
    code.extend([0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8280, 0xdf, 0xf096]);
}

// FS-UAE 3.2.35 do_specialties polls STOP every four CPU clocks.
// The two alignments see VERTB at +10 and +8. Only the former puts
// the first stack write on Copper slot 8 after the six idle clocks.
#[test]
fn stop_preserves_poll_phase_and_arbitrates_the_wake_frame() {
    for (copper, shift, expected) in [
        (false, false, 141_702),
        (false, true, 141_700),
        (true, false, 141_704),
        (true, true, 141_700),
    ] {
        let (rom, mut code) = vblank_program();
        if copper {
            enable_vblank_copper(&mut code);
        }
        if shift {
            code.extend([0x6002, 0x4e71]); // BRA.S costs ten clocks
        }
        code.extend([0x4e72, 0x2000]);
        let return_pc = 0xfc_0008 + 2 * u32::try_from(code.len()).unwrap();
        let mut emu = boot(rom, &code);
        emu.run_frame();
        assert!(emu.cpu.is_stopped());
        assert_eq!(emu.chipset.intreq & custom::INT_VERTB, 0);
        let mut emu = Emulator::restore(emu.suspend().snapshot()).unwrap();
        let mut entry = None;
        emu.run_frame_observed(|e, t| {
            if e.cpu.pc == 0xff_0000 {
                entry = Some((t, e.cpu.get_sr(), e.cpu.sp()));
            }
        });
        assert_eq!(
            entry,
            Some((expected, 0x2300, 0x3fffa)),
            "copper={copper} shift={shift}"
        );
        assert_eq!(
            &emu.memory.chip_ram()[0x3fffc..0x40000],
            &return_pc.to_be_bytes()
        );
    }
}

// FS-UAE op_4e72_13 spends eight clocks before the first poll,
// including when STOP itself unmasks an already pending interrupt.
#[test]
fn stop_unmasking_pending_vertb_polls_after_eight_clocks() {
    let (rom, mut code) = masked_vblank_program();
    code.extend([0x33fc, 0x8020, 0xdf, 0xf09c, 0x4e71, 0x4e71, 0x4e71]);
    code.extend([0x4e72, 0x2000]);
    let mut samples = Vec::new();
    boot(rom, &code).run_frame_observed(|e, t| {
        if t >= 176 && samples.len() < 2 && !e.cpu.is_stopped() {
            samples.push((t, e.cpu.pc));
        }
    });
    assert_eq!(samples, [(176, 0xfc_0046), (228, 0xff_0000)]);
}

// Return the first handler clock and the MOVEQ marker in D2.
fn vblank_entry(rom: Vec<u8>, code: &[u16]) -> Option<(u64, u32)> {
    let mut emu = boot(rom, code);
    emu.run_frame();
    let mut entry = None;
    emu.run_frame_observed(|e, t| {
        if e.cpu.pc == 0xff_0000 {
            entry.get_or_insert((t, e.cpu.dar[2]));
        }
    });
    entry
}

// FS-UAE 3.2.35 op_6700_13 and op_6701_13 retain the previous
// IPL on fallthrough. MOVEQ #1,D0 clears Z at line zero, four clocks
// before the branch. MOVEQ #1,D2 marks execution before IRQ entry.
#[test]
fn untaken_branches_retain_the_previous_ipl_until_a_poll() {
    for (branch, clock, marker) in [
        (&[0x6700, 4][..], 141_712, 1),     // BEQ.W
        (&[0x6702], 141_708, 1),            // BEQ.S
        (&[0x6700, 4, 0x6702], 141_720, 1), // two consecutive fallthroughs
        (&[0x6600, 4, 0x4e71], 141_706, 0), // taken BNE.W
        (&[0x67ff], 141_704, 0),            // op_67ff_13 polls even on fallthrough
    ] {
        let (rom, mut code) = vblank_program();
        code.extend(vec![0x4e71; 35_367]);
        code.extend([0x6002, 0x4e71, 0x7001]);
        code.extend_from_slice(branch);
        code.push(0x7401);
        let entry = vblank_entry(rom, &code);
        assert_eq!(entry, Some((clock, marker)), "branch {branch:04x?}");
    }
}

// FS-UAE 3.2.35 op_10c0_13 and op_30c0_13 poll after the store,
// before the final prefetch. IPL3 is visible eight clocks into line 0.
// MOVEQ #1,D2 marks whether the next instruction ran before entry.
#[test]
fn postincrement_store_polls_after_chip_bus_contention() {
    for (opcode, padding, copper, expected) in [
        (0x10c1, 35_369, false, (141_704, 1)), // prefetch at +4
        (0x10c1, 35_370, false, (141_704, 0)), // refresh delays it to +8
        (0x30c1, 35_370, false, (141_704, 0)), // MOVE.W D1,(A0)+
        (0x10c1, 35_338, true, (141_714, 0)),  // Copper restart delays it to +18
    ] {
        let (rom, mut code) = vblank_program();
        if copper {
            enable_vblank_copper(&mut code);
        }
        code.extend(vec![0x4e71; padding]);
        code.extend([opcode, 0x7401]);
        assert_eq!(
            vblank_entry(rom, &code),
            Some(expected),
            "{opcode:04x} after {padding} NOPs"
        );
    }
}

// FS-UAE 3.2.35 op_1100_13 and op_3100_13 sample IPL twice.
// The prefetch at +6 misses IPL3. The write at +10 sees it.
#[test]
fn predecrement_store_polls_again_after_prefetch() {
    for opcode in [0x1f01, 0x3f01] {
        let (rom, mut code) = vblank_program();
        code.extend(vec![0x4e71; 35_371]);
        code.extend([opcode, 0x7401]);
        let (_, marker) = vblank_entry(rom, &code).expect("entered VERTB");
        assert_eq!(marker, 0, "opcode {opcode:04x}");
    }
}

// FS-UAE 3.2.35 op_42a8_13, op_2080_13, op_5168_13 and op_20d8_13
// poll the last transfer. D2 stays zero if that poll catches VERTB.
// An expired DBF (op_51c8_13) keeps the old IPL through both refills.
#[test]
fn memory_and_loop_exit_polls_straddle_vertb() {
    for (padding, ops, expected) in [
        (35_366, &[0x42a8, 0x1000][..], (141_704, 0)), // CLR.L $1000(A0)
        (35_369, &[0x2081][..], (141_704, 0)),         // MOVE.L D1,(A0)
        (35_367, &[0x5168, 0x1000][..], (141_704, 1)), // SUBQ.W #8,$1000(A0)
        (35_368, &[0x5168, 0x1000][..], (141_704, 0)), // final write sees IPL
        (35_366, &[0x22d8][..], (141_704, 1)),         // MOVE.L (A0)+,(A1)+
        (35_367, &[0x22d8][..], (141_704, 0)),         // final prefetch sees IPL
        (35_369, &[0x7200, 0x51c9, 0xfffc][..], (141_712, 1)), // expired DBF
        (35_367, &[0x4aa8, 0x1000][..], (141_704, 1)), // TST.L, just before IPL
        (35_368, &[0x4aa8, 0x1000][..], (141_704, 0)), // final prefetch sees IPL
    ] {
        let (rom, mut code) = vblank_program();
        code.extend(vec![0x4e71; padding]);
        code.extend_from_slice(ops);
        code.push(0x7401);
        assert_eq!(
            vblank_entry(rom, &code),
            Some(expected),
            "{ops:x?} after {padding}"
        );
    }
}

// The FS-UAE field callback can precede the INTENA data strobe of
// an instruction already in flight. Its next dispatch sees the new mask.
#[test]
fn vsync_samples_intena_before_a_spilled_write() {
    let (rom, mut code) = vblank_program();
    code.extend(vec![0x4e71; 35_368]);
    code.extend([0x33fc, 0x4000, 0xdf, 0xf09a]);
    let mut machine = boot(rom, &code);
    let sample = machine.run_frame_observed(|_, _| {});
    assert_eq!(sample.intena, 0x4020);
    assert_eq!(machine.chipset.intena, 0x20);
}

// FS-UAE 3.2.35 op_2108_13 and op_2100_13 poll again between
// the two writes. At line zero IPL3 reaches the pins at clock +8.
// MOVEQ #1,D2 marks whether the next instruction ran before entry.
#[test]
fn move_long_predecrement_samples_vertb_between_stack_writes() {
    for (opcode, padding, marker) in [
        (0x2f0a, 35_367, 0), // MOVE.L A2,-(A7)
        (0x2f02, 35_367, 0), // MOVE.L D2,-(A7)
        (0x3f02, 35_367, 1), // MOVE.W has no second write
        (0x2f0a, 35_366, 1), // second write four clocks too early
    ] {
        let (rom, mut code) = vblank_program();
        code.extend(vec![0x4e71; padding]);
        code.extend([0x6002, 0x4e71, opcode, 0x7401]);
        let entry = vblank_entry(rom, &code);
        assert_eq!(
            entry,
            Some((141_704, marker)),
            "opcode {opcode:04x}, padding {padding}"
        );
    }
}

#[test]
fn clearing_vertb_in_a_spilling_instruction_does_not_repeat_the_edge() {
    let (rom, mut code) = vblank_program();
    code.extend(vec![0x4e71; 35_369]);
    code.extend([0x33fc, custom::INT_VERTB, 0xdf, 0xf09c]);
    let mut emu = boot(rom, &code);
    emu.run_frame();
    emu.run_scanline();
    assert_eq!(emu.chipset.intreq & custom::INT_VERTB, 0);
}

// FS-UAE 3.2.35 custom.cpp send_interrupt(5) and INT_PROCESSING_DELAY.
// First line-0 instruction starts at +2. MOVEA at +2 (or +6 with
// another NOP) cannot see IPL3 yet. CMPM polls after the delay.
#[test]
fn vblank_reaches_ipl_during_the_instruction_after_the_first_short_transfer() {
    for padding in [0_u32, 1] {
        let (rom, mut code) = vblank_program();
        code.extend(vec![0x4e71; 35_370 + padding as usize]);
        code.extend([0x2241, 0xb308, 0x4e71]);
        let mut emu = boot(rom, &code);
        emu.run_frame();
        let mut entry = None;
        emu.run_frame_observed(|e, clock| {
            if e.cpu.pc == 0xff_0000 {
                entry.get_or_insert_with(|| (clock, e.cpu.get_sr()));
            }
        });
        assert_eq!(entry, Some((141_712 + u64::from(padding) * 4, 0x2304)));
    }
}

#[test]
fn first_instruction_can_observe_or_acknowledge_vertb_after_its_edge() {
    // The INTREQR data transfer occurs after the VERTB edge at clock 2.
    let mut read = machine(&[0x3039, 0xdf, 0xf01e]);
    read.run_scanline();
    assert_eq!(read.cpu.dar[0], u32::from(custom::INT_VERTB));
    let mut clear = machine(&[0x33fc, custom::INT_VERTB, 0xdf, 0xf09c]);
    clear.run_scanline();
    assert_eq!(clear.chipset.intreq & custom::INT_VERTB, 0);
}

// FS-UAE 3.2.35 cia.cpp: check_keyboard, WriteCIAA and CIA_vsync_prehandler.
// The power-up byte is already pending when the guest unmasks SP.
#[test]
fn keyboard_startup_waits_for_each_cra_handshake_before_sending_keys() {
    use m68k::AddressBus;
    let mut emu = machine(&[]);
    emu.key_event(0x10, true);
    emu.run_scanline();
    assert_eq!(emu.memory.read_byte(0x00bf_ec01), 0);
    emu.memory.write_byte(0x00bf_ed01, 0x88);
    emu.run_scanline();
    assert_ne!(emu.chipset.intreq & custom::INT_PORTS, 0);
    assert_eq!(emu.memory.read_byte(0x00bf_ed01), 0x88);
    for expected in [4, 2, 0xdf] {
        emu.memory.write_byte(0x00bf_ee01, 0x40);
        for _ in 0..16 {
            emu.run_scanline();
        }
        assert_eq!(emu.memory.read_byte(0x00bf_ed01), 0);
        emu = Emulator::restore(emu.suspend().snapshot()).unwrap();
        emu.memory.write_byte(0x00bf_ee01, 0);
        for _ in 0..16 {
            emu.run_scanline();
        }
        assert_eq!(emu.memory.read_byte(0x00bf_ec01), expected);
        assert_eq!(emu.memory.read_byte(0x00bf_ed01), 0x88);
    }
}

#[test]
fn unacknowledged_serial_byte_is_retried_after_64_fields() {
    use m68k::AddressBus;
    let mut emu = machine(&[0x4e72, 0x2700]);
    emu.run_frame();
    assert_eq!(emu.memory.read_byte(0x00bf_ed01), 8);
    for _ in 1..63 {
        emu.run_frame();
    }
    assert_eq!(emu.memory.read_byte(0x00bf_ed01), 0);
    emu.run_frame();
    assert_eq!(emu.memory.read_byte(0x00bf_ed01), 8);
}

fn blitter_program(control: u16) -> Vec<u16> {
    let mut code = vec![0x4e71; 3];
    code.extend([0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001]);
    code.extend([0x33fc, 0x8240, 0xdf, 0xf096, 0x33fc, control, 0xdf, 0xf040]);
    code
}

// FS-UAE 3.2.35 blit_cycle_diagram_finald. MOVE.W D0,(A0) writes
// BLTSIZE before its last prefetch. The two reads hit idle and D.
#[test]
fn blitter_final_write_contends_after_busy_clears() {
    let mut code = blitter_program(0x03ea);
    code.extend([0x207c, 0xdf, 0xf058, 0x7043, 0x3080]);
    code.extend([0x6002, 0x4e71, 0x4e71, 0x4e71, 0x2211, 0x3080]);
    code.extend([0x4e71; 5]);
    code.extend([0x3411, 0x4e71]);
    let mut reads = Vec::new();
    machine(&code).run_frame_observed(|e, t| {
        if (158..=170).contains(&t) || (198..=208).contains(&t) {
            reads.push((t, e.blitter.busy));
        }
    });
    assert_eq!(
        reads,
        [(158, false), (170, false), (198, false), (208, false)]
    );
}

#[test]
fn pending_final_destination_survives_suspend_at_hsync() {
    let mut code = blitter_program(0x03ff); // constant ones, three C-to-D words
    code.extend([0x207c, 0xdf, 0xf058, 0x7043]);
    code.extend([0x4e71; 71]);
    code.extend([0x6002, 0x4e71, 0x3080]);
    code.extend([0x4e71; 9]);
    let mut emu = machine(&code);
    emu.run_scanline();
    assert_eq!(&emu.memory.chip_ram()[..6], &[255, 255, 255, 255, 0, 0]);
    let state = emu.suspend().snapshot();
    assert!(!state.blitter.busy);
    assert_eq!(state.blitter.pending_d, Some((4, 0xffff)));
    let mut invalid = state.clone();
    invalid.blitter.word_clocks = 0;
    assert!(Emulator::restore(invalid).is_err());
    let mut emu = Emulator::restore(state).unwrap();
    emu.run_scanline();
    assert_eq!(&emu.memory.chip_ram()[..6], &[255; 6]);
    assert!(emu.suspend().snapshot().blitter.pending_d.is_none());
}

// FS-UAE 3.2.35 dma_cycle and decide_blitter. Shift the BCD blit
// by two slots while keeping the JSR at clock 440. Only the first
// alignment stalls an idle blitter phase on the end-of-line strobe.
#[test]
fn area_blit_idle_stall_does_not_count_towards_a_forced_cpu_slot() {
    for (padding, expected) in [(0, 474), (1, 466)] {
        let mut code = blitter_program(0x071a);
        code.extend([0x207c, 0xdf, 0xf058, 0x7040]); // BLTSIZE, one row of 64 words
        code.extend(vec![0x4e71; padding]);
        code.push(0x3080);
        code.extend(vec![0x4e71; 75 - padding]);
        code.extend([0x4eb9, 0xfc, 0x0200]); // JSR $FC0200
        code.resize((0x200 - 8) / 2, 0x4e71);
        code.push(0x4e71);
        let mut calls = Vec::new();
        machine(&code).run_frame_observed(|e, t| {
            if matches!(e.cpu.pc, 0xfc_00ce | 0xfc_0200) {
                calls.push((t, e.cpu.dar[15]));
            }
        });
        assert_eq!(calls, [(440, 0x40000), (expected, 0x3fffc)]);
    }
}

// FS-UAE 3.2.35 decide_blitter_line and dma_cycle. Refresh and
// the CPU grant after three waits both displace the line sequencer.
#[test]
fn line_blit_stalls_on_refresh_and_the_forced_cpu_slot() {
    let mut code = blitter_program(0x0bca);
    code.extend([0x33fc, 1, 0xdf, 0xf042, 0x207c, 0xdf, 0xf058, 0x303c, 0x802]);
    code.extend([0x4e71; 50]);
    code.push(0x3080);
    code.extend([0x4e71; 23]);
    code.extend([0x3211, 0x4e71, 0x4e71, 0x4e71, 0x3411, 0x4e71]);
    let mut clocks = Vec::new();
    machine(&code).run_frame_observed(|_, t| {
        if (456..=490).contains(&t) {
            clocks.push(t);
        }
    });
    assert_eq!(clocks, [456, 470, 474, 478, 482, 490]);
}

// FS-UAE 3.2.35, uncontended ROM instruction stream. A pending A->D
// starts on DMA enable. A new BLTSIZE pays the two startup slots.
#[test]
fn blitter_requests_follow_dma_start_and_channel_cost() {
    let mut code = vec![];
    for (offset, value, nops) in [
        (0x40, 0x09f0, 0),
        (0x58, 0x48, 0),
        (0x96, 0x8240, 15),
        (0x9c, 0x40, 0),
        (0x58, 0x48, 14),
        (0x9c, 0x40, 0),
        (0x40, 0, 0),
        (0x58, 0x41, 7),
    ] {
        code.extend([0x33fc, value, 0xdf, 0xf000 + offset]);
        code.extend(vec![0x4e71; nops]);
    }
    let mut starts = Vec::new();
    let mut previous = false;
    machine(&code).run_frame_observed(|e, clock| {
        let blit = e.chipset.intreq & custom::INT_BLIT != 0;
        if blit && !previous {
            starts.push(clock);
        }
        previous = blit;
    });
    assert_eq!(starts, [96, 200, 288]);
}

// FS-UAE 3.2.35 custom.cpp COP_start_delay, COP_read1 and COP_read2.
// Each NOP takes four clocks. The fourth MOVE raises COPER at clock 268.
#[test]
fn copper_fetches_alternate_slots_and_signals_inside_the_scanline() {
    let mut code = copper_program();
    code.extend([0x4e71; 18]);
    let mut samples = Vec::new();
    machine(&code).run_frame_observed(|e, clock| {
        if (236..=280).contains(&clock) {
            samples.push((clock, e.copper.pc, e.chipset.intreq & custom::INT_COPER));
        }
    });
    let expected: Vec<_> = (0_u32..12)
        .map(|i| {
            (
                236 + 4 * u64::from(i),
                0x1000 + 2 * i.min(10),
                if i >= 8 { 0x10 } else { 0 },
            )
        })
        .collect();
    assert_eq!(samples, expected);
}

fn write_chip_pairs(code: &mut Vec<u16>, base: u16, words: &[(u16, u16)]) {
    for (i, &(high, low)) in words.iter().enumerate() {
        let address = base + 4 * u16::try_from(i).unwrap();
        code.extend([0x23fc, high, low, 0, address]);
    }
}

fn write_copper_list(code: &mut Vec<u16>, list: &[(u16, u16)]) {
    write_chip_pairs(code, 0x1000, list);
}

fn copper_program() -> Vec<u16> {
    copper_rom(&[
        (0x180, 0xf00),
        (0x182, 0xf0),
        (0x184, 0xf),
        (0x9c, 0x8010),
        (0xffff, 0xfffe),
    ])
}

fn copper_rom(list: &[(u16, u16)]) -> Vec<u16> {
    let mut code = vec![0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001];
    write_copper_list(&mut code, list);
    code.extend([0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8280, 0xdf, 0xf096]);
    code
}

// FS-UAE 3.2.35 compute_spcflag_copper and COP_start_delay.
// A DMACON write in chip RAM races its own final prefetch. An even
// data slot leaves the prefetch free. An odd slot gives the vertical
// restart the bus first, so the CPU waits one colour clock.
#[test]
fn copper_restart_arbitrates_the_dmacon_prefetch() {
    for (prior, enable, start) in [
        (0, 0x8280, 282),
        (0x8080, 0x8200, 302),
        (0x8200, 0x8080, 302),
    ] {
        for (shift, elapsed, pc) in [(false, 20, 0x1000), (true, 22, 0x1002)] {
            let mut code = vec![0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001];
            write_copper_list(
                &mut code,
                &[(0x180, 0xf00), (0x182, 0xf0), (0xffff, 0xfffe)],
            );
            // MOVE.W #enable,DMACON followed by two NOPs and BRA.S -2.
            write_chip_pairs(
                &mut code,
                0x2000,
                &[
                    (0x33fc, enable),
                    (0xdf, 0xf096),
                    (0x4e71, 0x4e71),
                    (0x60fe, 0x4e71),
                ],
            );
            code.extend([0x33fc, 0x1000, 0xdf, 0xf082]);
            if prior != 0 {
                code.extend([0x33fc, prior, 0xdf, 0xf096]);
            }
            if shift {
                code.extend([0x6002, 0x4e71]); // shift by ten clocks
            }
            code.extend([0x4ef8, 0x2000]);
            let mut samples = Vec::new();
            machine(&code).run_frame_observed(|e, clock| {
                if matches!(e.cpu.pc, 0x2000 | 0x2008 | 0x200a) {
                    samples.push((clock, e.copper.pc));
                }
            });
            let begin = start + if shift { 10 } else { 0 };
            assert_eq!(
                samples,
                [
                    (begin, 0),
                    (begin + elapsed, pc),
                    (begin + elapsed + 4, pc + 2)
                ],
                "prior={prior:04x} enable={enable:04x} shift={shift}"
            );
        }
    }
}

// FS-UAE 3.2.35 PAL dispatch trace. MOVE.L starts at clock 448.
// Its first data word waits for the strobe and uses slot 0 on line 1.
// When WAIT releases at slot 0, Copper and refresh occupy slots 2..=6.
#[test]
fn copper_wait_across_hsync_arbitrates_the_second_word_of_a_long_read() {
    let color = (custom::COLOR00, 0xabc);
    let disable = (custom::DMACON, custom::DMA_COPPER);
    for (wait, action, end, pc, irq) in [
        (0x0101, color, 476, 0x100e, custom::INT_COPER),
        (0x0101, disable, 474, 0x1008, 0),
        (0x0105, color, 466, 0x1006, 0),
        (0x0201, color, 466, 0x1004, 0),
    ] {
        let mut code = copper_rom(&[
            (wait, 0xfffe),
            action,
            (custom::INTREQ, 0x8010),
            (0xffff, 0xfffe),
            (0xffff, 0xfffe),
        ]);
        code.extend([0x4e71; 53]);
        code.extend([0x2038, 0x1000, 0x4e71]); // MOVE.L ($1000).W,D0
        let mut samples = Vec::new();
        machine(&code).run_frame_observed(|e, clock| {
            if clock >= 448 && samples.len() < 2 {
                samples.push((
                    clock,
                    e.copper.pc,
                    e.chipset.intreq & custom::INT_COPER,
                    e.cpu.dar[0],
                ));
            }
        });
        assert_eq!(
            samples,
            [
                (448, 0x1004, 0, 0),
                (end, pc, irq, u32::from(wait) << 16 | 0xfffe)
            ]
        );
    }
}

#[test]
fn copper_fetch_makes_chip_ram_read_wait_one_colour_clock() {
    let mut code = copper_program();
    code.extend([0x3039, 0, 0x1000, 0x4e71]);
    let mut read = None;
    machine(&code).run_frame_observed(|e, clock| {
        if e.cpu.dar[0] == 0x180 {
            read.get_or_insert((clock, e.copper.pc));
        }
    });
    assert_eq!(read, Some((254, 0x100a)));
}

// FS-UAE custom.cpp dma_cycle, BLIT_NASTY=4. An eight-word A->D copy
// holds the chip bus for three slots before the CPU wins a DMACONR read.
#[test]
fn active_blitter_yields_the_fourth_slot_to_a_waiting_cpu() {
    let mut code = vec![];
    for (offset, value, read) in [
        (0x40, 0x9f0, false),
        (0x58, 0x48, true),
        (0x96, 0x8040, true),
        (0x96, 0x8200, false),
    ] {
        code.extend([0x33fc, value, 0xdf, 0xf000 + offset]);
        if read {
            code.extend([0x3039, 0xdf, 2]);
        }
    }
    code.extend([0x4e71, 0x4e71, 0x3039, 0xdf, 2]);
    code.extend([0x4e71; 9]);
    code.extend([0x3039, 0xdf, 2]);
    let mut seen = Vec::new();
    let mut irq = None;
    machine(&code).run_frame_observed(|e, t| {
        if e.chipset.intreq & custom::INT_BLIT != 0 {
            irq.get_or_insert(t);
        }
        let status = e.cpu.dar[0];
        if seen.last().is_none_or(|&(_, v)| v != status) {
            seen.push((t, status));
        }
    });
    assert_eq!(
        seen,
        [
            (0, 0),
            (56, 0x6000),
            (92, 0x6040),
            (142, 0x6240),
            (194, 0x2240)
        ]
    );
    assert_eq!(irq, Some(150));
}

// FS-UAE 3.2.35 src/custom.cpp create_cycle_diagram_table and dma_cycle.
// ROM fetches stay off the chip bus. Repeated MOVE.W $1000,D0 probes
// the six-plane lores, four-plane hires and two-plane lores fetch slots.
#[test]
fn bitplane_fetches_delay_chip_access_but_let_the_cpu_run_outside_ddf() {
    let mut code = display_program(0x6200, 0x8300);
    code.extend([0x4e71; 3150]);
    for mode in [0x6200, 0xc200, 0x2200] {
        code.extend([0x33fc, mode, 0xdf, 0xf100]);
        for _ in 0..58 {
            code.extend([0x3039, 0, 0x1000]);
        }
        code.push(0x4e71);
    }
    let mut times = Vec::new();
    machine(&code).run_frame_observed(|_, time| {
        if times.len() <= 3338 {
            times.push(time);
        }
    });
    for (index, clock) in [
        (3159, 12796),
        (3161, 12828),
        (3162, 12848),
        (3190, 13302),
        (3219, 13764),
        (3220, 14060),
        (3229, 14514),
        (3279, 16858),
        (3338, 17794),
    ] {
        assert_eq!(times[index], clock, "dispatch {index}");
    }
}

fn display_program(mode: u16, dma: u16) -> Vec<u16> {
    let mut code = vec![0x13fc, 3, 0xbf, 0xe201, 0x13fc, 2, 0xbf, 0xe001];
    for (offset, value) in [
        (0x8e, 0x1a81),
        (0x90, 0x40c1),
        (0x92, 0x38),
        (0x94, 0xd0),
        (0x100, mode),
        (0x96, dma),
    ] {
        code.extend([0x33fc, value, 0xdf, 0xf000 + offset]);
    }
    code
}

// FS-UAE 3.2.35 src/blitter.cpp decide_blitter. Four hires planes
// occupy every colour clock from 56 through 215 on PAL line 28.
#[test]
fn hires_display_delays_blitter_even_when_cpu_only_reads_rom() {
    let mut code = display_program(0xc200, 0x8340);
    code.extend([0x33fc, 0x9f0, 0xdf, 0xf040]);
    code.extend([0x4e71; 3140]);
    code.extend([0x33fc, 0x50, 0xdf, 0xf058]);
    code.extend([0x4e71; 120]);
    let mut irq = None;
    machine(&code).run_frame_observed(|e, t| {
        if e.chipset.intreq & custom::INT_BLIT != 0 {
            irq.get_or_insert(t);
        }
    });
    assert_eq!(irq, Some(13_168));
}

// FS-UAE 3.2.35 src/custom.cpp update_copper. WAIT targets line 28,
// hpos 128. Four hires planes block the Copper through hpos 215.
#[test]
fn copper_resumes_after_the_last_hires_fetch() {
    let mut code = display_program(0xc200, 0x8300);
    write_copper_list(
        &mut code,
        &[(0x1c81, 0xfffe), (custom::INTREQ, 0x8010), (0xffff, 0xfffe)],
    );
    code.extend([0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8080, 0xdf, 0xf096]);
    code.extend([0x4e71; 3300]);
    let mut samples = Vec::new();
    machine(&code).run_frame_observed(|e, clock| {
        if (13_148..=13_156).contains(&clock) {
            samples.push((clock, e.copper.pc, e.chipset.intreq & custom::INT_COPER));
        }
    });
    assert_eq!(
        samples,
        [
            (13_148, 0x1004, 0),
            (13_152, 0x1006, 0),
            (13_156, 0x1008, 0x10)
        ]
    );
}

// FS-UAE 3.2.35 custom.cpp fetch and add_modulo, scalar path (SPEEDUP=0).
// The observer runs before the next instruction. Each NOP spans two slots.
#[test]
fn bitplane_pointers_and_data_follow_individual_ocs_slots() {
    for (mode, count, order) in [
        (0x6200, 6, [0, 4, 6, 2, 0, 3, 5, 1]),
        (0xc200, 4, [4, 2, 3, 1, 4, 2, 3, 1]),
    ] {
        let mut code = display_program(mode, 0x8300);
        code.extend([0x33fc, 6, 0xdf, 0xf108, 0x33fc, 0xfffc, 0xdf, 0xf10a]);
        for i in 0..count {
            let addr = 0x2000 + i * 0x100;
            code.extend([
                0x33fc,
                addr,
                0xdf,
                0xf0e2 + i * 4,
                0x33fc,
                0x1000 + i,
                0,
                addr,
            ]);
        }
        code.extend([0x4e71; 3300]);
        let mut samples = 0;
        machine(&code).run_frame_observed(|e, clock| {
            if e.chipset.vpos != 26 {
                return;
            }
            let h = usize::try_from((clock - 26 * 454) / 2).unwrap();
            if !(56..=216).contains(&h) {
                return;
            }
            samples += 1;
            for plane in 1..=count {
                let words = (0..h - 56).filter(|i| order[i % 8] == plane).count();
                let modulo = if words == (if count == 6 { 20 } else { 40 }) {
                    if plane % 2 == 1 { 6 } else { -4 }
                } else {
                    0
                };
                let start = 0x2000 + u32::from(plane - 1) * 0x100;
                let end = (start + 2 * u32::try_from(words).unwrap()).wrapping_add_signed(modulo);
                let idx = usize::from(plane - 1);
                assert_eq!(
                    e.playfield.bplpt[idx], end,
                    "{mode:x} hpos {h} plane {plane}"
                );
                if words == 1 {
                    assert_eq!(e.playfield.bpldat[idx], 0xfff + plane);
                }
            }
        });
        assert_eq!(samples, 81);
    }
}

// One NOP moves the CPU write from before to after the first fetch.
// The second MOVE redirects BPL1PT before the third word at hpos 79.
#[test]
fn bitplane_fetch_latches_chip_ram_before_a_later_cpu_store() {
    for (delay, first) in [(2915, 0), (2916, 0x8000)] {
        let mut code = display_program(0x1200, 0x8300);
        code.extend([
            0x33fc, 0x2000, 0xdf, 0xf0e2, 0x33fc, 0xfff, 0xdf, 0xf182, 0x33fc, 0x8000, 0, 0x2000,
            0x33fc, 0x4321, 0, 0x3000,
        ]);
        code.extend(vec![0x4e71; delay]);
        code.extend([0x33fc, 0, 0, 0x2000, 0x33fc, 0x3000, 0xdf, 0xf0e2]);
        code.extend([0x4e71; 240]);
        let mut emu = machine(&code);
        for _ in 0..27 {
            emu.run_scanline();
        }
        let line = emu.first_video_scanline.unwrap();
        assert_eq!(line.bplpt[0], 0x2000);
        assert_eq!(&line.bitplane_words[0][..3], &[first, 0, 0x4321]);
        assert_eq!(emu.playfield.bplpt[0], 0x3024);
        assert_eq!(emu.memory.chip_ram()[0x2000], 0);
        assert_eq!(emu.framebuffer()[74], if first == 0 { 0 } else { 0xffff });
    }
}

// FS-UAE custom.cpp BPLxPTL ignores a Copper pointer write immediately
// before that plane's DMA slot. WAIT for hpos 82 or 84 on PAL line 26.
#[test]
fn bitplane_copper_pointer_collision_preserves_the_fetch_address() {
    for (wait, fourth, end) in [(0x1a53, 0x4321, 0x3022), (0x1a55, 0, 0x2028)] {
        let mut code = display_program(0x1200, 0x8300);
        code.extend([
            0x33fc, 0x2000, 0xdf, 0xf0e2, 0x33fc, 0x8000, 0, 0x2000, 0x33fc, 0x4321, 0, 0x3000,
        ]);
        write_copper_list(
            &mut code,
            &[(wait, 0xfffe), (custom::BPL1PTL, 0x3000), (0xffff, 0xfffe)],
        );
        code.extend([0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8080, 0xdf, 0xf096]);
        code.extend([0x4e71; 3300]);
        let mut emu = machine(&code);
        for _ in 0..27 {
            emu.run_scanline();
        }
        let line = emu.first_video_scanline.unwrap();
        assert_eq!(&line.bitplane_words[0][..4], &[0x8000, 0, 0, fourth]);
        assert_eq!(emu.playfield.bplpt[0], end);
    }
}

// FS-UAE custom.cpp decide_line and one_fetch_cycle_0. A missed start
// comparator differs from resuming an already started fetch window.
#[test]
fn bitplane_dma_requires_a_start_match_and_delays_restart() {
    let mut late = display_program(0x1200, 0x8300);
    late.extend([0x33fc, 0x100, 0xdf, 0xf096, 0x33fc, 0x2000, 0xdf, 0xf0e2]);
    late.extend([0x4e71; 2943]);
    late.extend([0x33fc, 0x8100, 0xdf, 0xf096]);
    late.extend([0x4e71; 250]);
    let mut emu = machine(&late);
    for _ in 0..27 {
        emu.run_scanline();
    }
    assert_eq!(emu.playfield.bplpt[0], 0x2000);
    emu.run_scanline();
    assert_eq!(emu.playfield.bplpt[0], 0x2028);

    let mut resume = display_program(0x1200, 0x8300);
    resume.extend([0x33fc, 0x2000, 0xdf, 0xf0e2]);
    resume.extend([0x4e71; 2943]);
    resume.extend([0x33fc, 0x100, 0xdf, 0xf096]);
    resume.extend([0x4e71; 12]);
    resume.extend([0x33fc, 0x8100, 0xdf, 0xf096]);
    resume.extend([0x4e71; 250]);
    let mut emu = machine(&resume);
    // Plane one reads hpos 63..87 and 135..215 on line 26.
    for _ in 0..27 {
        emu.run_scanline();
    }
    assert_eq!(emu.playfield.bplpt[0], 0x201e);
}

// FS-UAE custom.cpp BPL1MOD and add_modulo: the write at hpos 214
// misses the adder for the fetch at 215, but is visible on the next line.
#[test]
fn bitplane_last_fetch_uses_the_preceding_modulo() {
    let mut emu = copper_fetch_write(0x1ad5, custom::BPL1MOD, 6);
    assert_eq!(emu.playfield.bplpt[0], 0x202a);
    emu.run_scanline();
    assert_eq!(emu.playfield.bplpt[0], 0x2058);
}

// FS-UAE custom.cpp decide_line (OCS DDF enable toggle) and
// one_fetch_cycle_0 (hard stop). The last group ends at hpos 223.
#[test]
fn bitplane_hard_stop_completes_the_group_and_applies_modulo() {
    for (start, stop, ends) in [(0, 0, [58, 58, 116]), (0x38, 0xd8, [44, 88, 132])] {
        let mut code = display_program(0x1200, 0x8300);
        code.extend([
            0x33fc, start, 0xdf, 0xf092, 0x33fc, stop, 0xdf, 0xf094, 0x33fc, 2, 0xdf, 0xf108,
        ]);
        code.extend([0x4e71; 3300]);
        let mut emu = machine(&code);
        for _ in 0..26 {
            emu.run_scanline();
        }
        for end in ends {
            emu.run_scanline();
            assert_eq!(emu.playfield.bplpt[0], end);
        }
    }
}

// FS-UAE custom.cpp DDFSTOP. Once the new stop position is behind
// the comparator, fetching continues to the hardware limit.
#[test]
fn bitplane_stop_can_change_before_the_comparator_matches() {
    for (stop, end) in [(0x80, 0x2016), (0x40, 0x202c)] {
        let emu = copper_fetch_write(0x1a51, custom::DDFSTOP, stop);
        assert_eq!(emu.playfield.bplpt[0], end);
    }
}

fn copper_fetch_write(wait: u16, register: u16, value: u16) -> Emulator {
    let mut code = display_program(0x1200, 0x8300);
    code.extend([
        0x33fc, 0x2000, 0xdf, 0xf0e2, 0x33fc, 2, 0xdf, 0xf108, 0x33fc, 0x8000, 0, 0x2000, 0x33fc,
        0x4321, 0, 0x3000,
    ]);
    write_copper_list(
        &mut code,
        &[(wait, 0xfffe), (register, value), (0xffff, 0xfffe)],
    );
    code.extend([0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8080, 0xdf, 0xf096]);
    code.extend([0x4e71; 3300]);
    let mut emu = machine(&code);
    for _ in 0..27 {
        emu.run_scanline();
    }
    emu
}
