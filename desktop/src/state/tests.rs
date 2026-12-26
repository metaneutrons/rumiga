// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;
use rumiga_core::{emulator::Emulator, memory::MemoryConfig};

#[test]
fn v1_stock_image_has_a_stable_wire_layout() {
    let image = encode_state(Emulator::new(MemoryConfig::a500()).suspend().state()).unwrap();
    let (body, crc) = image.split_last_chunk::<4>().unwrap();
    assert_eq!(&body[..10], b"RUMIGAST\x01\x00");
    assert_eq!(u32::from_le_bytes(*crc), 2_052_732_031);
}

#[test]
fn v1_preserves_an_explicit_zero_diwhigh_latch() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    assert_eq!(machine.playfield.bplcon3, 0x0c00);
    machine.playfield.diwhigh_written = true;
    machine.playfield.diwstop = 0x0281;
    let paused = machine.suspend();
    let image = encode_state(paused.state()).unwrap();
    let loaded = decode_state(&image).unwrap();
    assert!(loaded.state().playfield.diwhigh_written);
    assert_eq!(loaded.state().playfield.bplcon3, 0x0c00);
    assert_eq!(loaded.state().playfield.display_window().3, 2);
}

#[test]
fn a_valid_checksum_does_not_replace_device_validation() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.chip_ram.pop();
    let malformed = encode(machine.suspend().state()).unwrap();
    assert!(matches!(
        decode_state(&malformed),
        Err(StateError::InvalidState(rumiga_core::state::StateError(
            "memory configuration"
        )))
    ));
}

#[test]
fn the_payload_must_contain_exactly_one_machine() {
    let mut image = encode(Emulator::new(MemoryConfig::a500()).suspend().state()).unwrap();
    image.truncate(image.len() - CRC_SIZE);
    image.push(0xc0);
    let len = u32::try_from(image.len() - HEADER).unwrap();
    image[LENGTH_OFFSET..HEADER].copy_from_slice(&len.to_le_bytes());
    image.extend_from_slice(&crc32fast::hash(&image).to_le_bytes());
    assert_eq!(decode(&image).err(), Some(StateError::InvalidPayload));
}

#[test]
fn corrupted_or_incompatible_images_leave_the_original_resumable() {
    let stopped = Emulator::new(MemoryConfig::a500()).suspend();
    let mut image = encode_state(stopped.state()).unwrap();
    for size in [0, 7, 8, 9, 10, 13, 14, 17, image.len() - 1] {
        assert!(decode_state(&image[..size]).is_err());
    }
    image.push(0);
    assert!(matches!(decode_state(&image), Err(StateError::Damaged)));
    image.pop();
    image[99] ^= 0x80;
    assert!(matches!(decode_state(&image), Err(StateError::Damaged)));
    image[8] = 2;
    assert!(matches!(
        decode_state(&image),
        Err(StateError::UnsupportedVersion(2))
    ));
    image[0] = 0;
    assert!(matches!(
        decode_state(&image),
        Err(StateError::InvalidHeader)
    ));
    assert!(stopped.resume().memory.overlay);
}

// V1 includes exact extended registers and the instruction prefetch queue.
#[test]
fn v1_populated_images_survive_restore_and_continued_execution() {
    use rumiga_core::{network::MacAddress, replay::InputRecorder};
    // The field edge falls six base clocks into an E-clock. V1 keeps
    // the native CIA phase so the A1200 can also represent odd ticks.
    for (config, expected_phase, expected_crc) in [
        (MemoryConfig::a500(), 6, 2_576_670_492_u32),
        (MemoryConfig::a1200(), 12, 3_580_606_346_u32),
    ] {
        let aga = config.aga;
        let mut machine = Emulator::new(config);
        // The V1 fixture stores an explicit zero PF2 offset. The AGA
        // reset value is covered by the separate window latch test.
        if aga {
            machine.dispatch_register_write(rumiga_core::custom::BPLCON3, 0);
        }
        machine.enable_a2065(MacAddress::A2065_COMPATIBLE_DEFAULT);
        let mut input = InputRecorder::new();
        input.mouse_move(0, 3, 5);
        input.key(3, 42, true);
        machine.attach_input_replay(input.finish().unwrap());
        machine.start_input_recording();
        machine.mouse_button(true, false);
        machine.insert_hdf(vec![3; 1024]);
        machine.insert_floppy(0, vec![7; 901_120]);
        machine.run_frame();
        // With no ROM, the address error vector is odd. Upstream
        // 5b9d1f0 halts on this double fault instead of stacking again.
        assert!(machine.cpu.is_halted());
        // Even a halted guest sees the first VERTB latched in INTREQ.
        assert_ne!(machine.chipset.intreq & rumiga_core::custom::INT_VERTB, 0);
        machine.key_event(14, true);
        machine.mouse_move(21, 3);
        machine.cpu.fpr[4] = m68k::fpu::FloatX80::from_extended(0x7fff, 0xc000_0000_0000_1234);
        let paused = machine.suspend();
        assert_eq!(paused.state().memory.cia.bus_phase, expected_phase);
        if paused.state().memory.config.cpu_type == m68k::CpuType::M68EC020 {
            assert_eq!(paused.state().cpu.address_mask, 0x00ff_ffff);
            assert!(!paused.state().cpu.fpu_present);
            assert!(paused.state().chipset.aga);
        }
        let image = encode_state(paused.state()).unwrap();
        assert_eq!(
            image.split_last_chunk::<4>().unwrap().1,
            &expected_crc.to_le_bytes()
        );
        let loaded = decode_state(&image).unwrap();
        assert!(encode_state(loaded.state()).unwrap() == image);
        let mut restored = loaded.resume();
        let mut original = paused.resume();
        for _ in 0..3 {
            original.run_frame();
            restored.run_frame();
        }
        assert!(restored.replay_exhausted());
        assert!(
            encode_state(original.suspend().state()).unwrap()
                == encode_state(restored.suspend().state()).unwrap()
        );
    }
}

// MC68000UM, instruction prefetch. The word at PC has already been fetched
// when the host pauses after NOP. A later write must not replace that word.
#[test]
fn resume_executes_the_prefetched_word_even_if_ram_changed() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.overlay = false;
    machine.cpu.pc = 0x100;
    machine.memory.chip_ram_mut()[0x100..0x104].copy_from_slice(&[0x4e, 0x71, 0x70, 5]);
    machine.step_instruction();
    assert_eq!(machine.cpu.prefetch_queue[0], 0x7005);
    machine.memory.chip_ram_mut()[0x103] = 7;
    let bytes = encode_state(machine.suspend().state()).unwrap();
    let mut restored = decode_state(&bytes).unwrap().resume();
    restored.step_instruction();
    assert_eq!(restored.cpu.dar[0], 5);
    assert_eq!(restored.memory.chip_ram[0x103], 7);
}

#[test]
fn a_valid_crc_cannot_admit_an_invalid_cpu_queue_or_cache_index() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.cpu.prefetch_count = 3;
    let paused = machine.suspend();
    assert!(matches!(
        decode_state(&encode(paused.state()).unwrap()),
        Err(StateError::InvalidState(rumiga_core::state::StateError(
            "CPU"
        )))
    ));
    let mut machine = paused.resume();
    machine.cpu.prefetch_count = 0;
    machine.cpu.atc_030.mru = 22;
    assert!(encode_state(machine.suspend().state()).is_err());
}

#[test]
fn a1200_reset_prefetch_survives_the_v1_round_trip() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    let mut rom = vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x8000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00f8_0102_u32.to_be_bytes());
    rom[0x102..0x10a].copy_from_slice(&[0x70, 1, 0x72, 2, 0x4e, 0x72, 0x27, 0]);
    machine.load_rom(&rom);
    let paused = machine.suspend();
    let clock = paused.state().cpu_timing.clock;
    assert_eq!((clock.origin, clock.overlap), (1, 1));
    assert_eq!(
        paused.state().cpu_timing.instruction_cache.held,
        0x00f8_0108
    );
    let bytes = encode_state(paused.state()).unwrap();
    let restored = decode_state(&bytes).unwrap();
    assert_eq!(restored.state().cpu_timing.clock, clock);
    let mut original = paused.resume();
    let mut restored = restored.resume();
    original.run_scanline();
    restored.run_scanline();
    assert_eq!(restored.state_digest(), original.state_digest());
}

fn a1200_store_across_hsync(code: &[u8]) -> Emulator {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    let mut rom = vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x8000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00f8_0100_u32.to_be_bytes());
    for pair in rom[0x100..0x480].as_chunks_mut::<2>().0 {
        *pair = 0x4e71_u16.to_be_bytes();
    }
    rom[0x480..0x480 + code.len()].copy_from_slice(code);
    machine.load_rom(&rom);
    machine.run_scanline();
    machine
}

#[test]
fn a1200_pending_paula_write_survives_the_v1_round_trip() {
    let machine = a1200_store_across_hsync(&[
        0x33, 0xfc, 0xc0, 0x10, 0, 0xdf, 0xf0, 0x9a, // MOVE.W #$C010,INTENA
        0x4e, 0x72, 0x27, 0,
    ]);
    let paused = machine.suspend();
    let writes = paused.state().chipset.ipl_writes;
    assert_eq!(writes[0].1, 0x4010);
    let bytes = encode_state(paused.state()).unwrap();
    let restored = decode_state(&bytes).unwrap();
    assert_eq!(restored.state().chipset.ipl_writes, writes);
    let mut original = paused.resume();
    let mut restored = restored.resume();
    original.run_scanline();
    restored.run_scanline();
    assert_eq!(restored.state_digest(), original.state_digest());
    assert_eq!(
        restored.suspend().state().chipset.ipl_writes,
        [(0, 0, 0); 2]
    );
}

// FS-UAE 3.2.35 PAL A1200. After 448 NOPs the store crosses HSYNC
// at CPU tick 915. The write strobe is at 920 and release at 922.
#[test]
fn a1200_gayle_overlap_survives_the_v1_round_trip() {
    let machine = a1200_store_across_hsync(&[
        0x13, 0xfc, 0, 0x12, 0, 0xda, 0x80, 0, 0x4e, 0x71, 0x4e, 0x71, 0x4e, 0x71, 0x4e, 0x72,
        0x27, 0,
    ]);
    let paused = machine.suspend();
    let clock = paused.state().cpu_timing.clock;
    assert!(clock.data_overlap);
    assert_eq!((clock.origin, clock.phase, clock.overlap), (3, 1, 7));
    let bytes = encode_state(paused.state()).unwrap();
    let mut restored = decode_state(&bytes).unwrap().resume();
    let mut original = paused.resume();
    let mut samples = Vec::new();
    restored.run_frame_observed(|_, time| samples.push(time));
    assert_eq!(samples, [458, 459, 459, 461]);
    original.run_frame();
    assert_eq!(restored.state_digest(), original.state_digest());
}

// FS-UAE 3.2.35 A1200 PAL. A timer write across HSYNC moves the
// E-clock reference to tick 928. The next write strobes at tick 976.
#[test]
fn a1200_cia_phase_survives_the_v1_round_trip() {
    let machine = a1200_store_across_hsync(&[
        0x13, 0xfc, 0, 0x12, 0, 0xbf, 0xe4, 1, 0x13, 0xfc, 0, 0x23, 0, 0xbf, 0xe5, 1, 0x4e, 0x71,
        0x4e, 0x72, 0x27, 0,
    ]);
    let paused = machine.suspend();
    assert_eq!(paused.state().memory.cia.bus_phase, 17);
    assert_eq!(paused.state().memory.cia.timer_phase, 9);
    let bytes = encode_state(paused.state()).unwrap();
    let mut restored = decode_state(&bytes).unwrap().resume();
    let mut samples = Vec::new();
    restored.run_frame_observed(|_, time| samples.push(time));
    assert_eq!(samples, [467, 491, 492]);
    let mut original = paused.resume();
    original.run_frame();
    assert_eq!(restored.state_digest(), original.state_digest());
}

// FS-UAE 3.2.35 CPUEMU_21. The three MOVEQs take 3, 1 and 2 CPU
// ticks. After 129 seven-tick branches the CPU has run for 909 ticks,
// one more than a PAL line. The next step must retain that half clock.
#[test]
fn a1200_half_clock_survives_the_v1_round_trip() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    let mut rom = vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x8000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00f8_0100_u32.to_be_bytes());
    rom[0x100..0x108].copy_from_slice(&[0x70, 0, 0x70, 0, 0x70, 0, 0x60, 0xfe]);
    machine.load_rom(&rom);
    machine.run_scanline();
    let paused = machine.suspend();
    assert_eq!(paused.state().cpu_lead, 0);
    assert_eq!(paused.state().cpu_timing.clock.phase, 1);
    let bytes = encode_state(paused.state()).unwrap();
    let mut restored = decode_state(&bytes).unwrap().resume();
    let mut original = paused.resume();
    assert_eq!(restored.state_digest(), original.state_digest());
    original.run_scanline();
    restored.run_scanline();
    assert_eq!(restored.state_digest(), original.state_digest());
    assert_eq!(restored.suspend().state().cpu_timing.clock.phase, 1);
}

#[test]
fn translation_and_pipeline_state_survive_a_host_round_trip() {
    for model in [m68k::CpuType::M68030, m68k::CpuType::M68040] {
        let mut config = MemoryConfig::a1200();
        config.cpu_type = model;
        let mut emu = Emulator::new(config);
        let cpu = &mut emu.cpu;
        cpu.atc_030.insert(1, 0x34, 12, 0x12000, false);
        cpu.atc.insert(7, true, 0x5000, false, false);
        cpu.instruction_atc.insert(7, true, 0x9000, true, false);
        cpu.instruction_atc.insert(23, true, 0xa000, false, false);
        cpu.mmu_read_override = Some((4, 17));
        cpu.mmu_write_suppress = Some(8);
        cpu.pending_fault_wdata = 42;
        cpu.fpu_040.frame = m68k::fpu::Fpu040Frame::Busy;
        cpu.fpu_040.longs[23] = 77;
        cpu.timing_ext.pipeline_040.fpu_registers[7] = 27;
        cpu.timing_ext.overlap_tail = 2;
        cpu.timing_ext.write_held = 1;
        let paused = emu.suspend();
        let image = encode_state(paused.state()).unwrap();
        let restored = decode_state(&image).unwrap();
        let cpu = &restored.state().cpu;
        assert_eq!(cpu.atc_030, paused.state().cpu.atc_030);
        assert_eq!(cpu.atc.lookup(7, true, false), Some(0x5000));
        assert_eq!(cpu.instruction_atc.lookup(7, true, false), Some(0x9000));
        assert_eq!(cpu.instruction_atc.lookup(7, true, true), None);
        assert_eq!(cpu.instruction_atc.lookup(23, true, false), Some(0xa000));
        assert_eq!(cpu.atc.victim, 1);
        assert_eq!(cpu.instruction_atc.victim, 2);
        assert_eq!(cpu.mmu_read_override, Some((4, 17)));
        assert_eq!(cpu.mmu_write_suppress, Some(8));
        assert_eq!(cpu.pending_fault_wdata, 42);
        assert_eq!(cpu.fpu_040, paused.state().cpu.fpu_040);
        assert_eq!(
            cpu.timing_ext.pipeline_040,
            paused.state().cpu.timing_ext.pipeline_040
        );
        assert_eq!(cpu.timing_ext.overlap_tail, 2);
        assert_eq!(cpu.timing_ext.write_held, 1);
    }
}

#[test]
fn host_round_trip_preserves_bus_value_and_scanline_overrun() {
    use m68k::AddressBus;
    let mut machine = Emulator::new(MemoryConfig::a500());
    let mut rom = vec![0; 256 * 1024];
    // Run BRA.S * in ROM so refresh slots do not alter the overrun.
    rom[..10].copy_from_slice(&[0, 4, 0, 0, 0, 0xfc, 0, 8, 0x60, 0xfe]);
    machine.load_rom(&rom);
    machine.run_scanline();
    machine.dispatch_register_write(rumiga_core::custom::VPOSW, 0x8000);
    machine.memory.write_word(0x200, 0x5678);
    let bytes = encode_state(machine.suspend().state()).unwrap();
    let mut restored = decode_state(&bytes).unwrap().resume();
    assert_eq!(restored.memory.read_word(0xf0_0000), 0x5678);
    assert_eq!(restored.chipset.vposr(), 0x8000);
    let mut first = None;
    restored.run_frame_observed(|_, clocks| {
        first.get_or_insert(clocks);
    });
    assert_eq!(first, Some(460));
}

#[test]
fn v1_restores_pending_cia_edges_before_the_next_instruction() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    let mut rom = vec![0; 256 * 1024];
    rom[..10].copy_from_slice(&[0, 4, 0, 0, 0, 0xfc, 0, 8, 0x60, 0xfe]);
    machine.load_rom(&rom);
    let cia = machine.memory.cia.get_mut();
    cia.bus_phase = 4;
    cia.cia_a.write(8, 12);
    cia.cia_a.write(0xe, 1);
    cia.cia_b.write(0xd, 0x90);
    cia.cia_b.set_flag();
    let paused = machine.suspend();
    let mut restored = decode_state(&encode_state(paused.state()).unwrap())
        .unwrap()
        .resume();
    let mut original = paused.resume();
    assert!(restored.memory.cia.borrow().cia_a.tod_running);
    assert_eq!(restored.state_digest(), original.state_digest());
    let mut first_request = None;
    restored.run_frame_observed(|e, clock| {
        if e.chipset.intreq & rumiga_core::custom::INT_EXTER != 0 {
            first_request.get_or_insert(clock);
        }
    });
    original.run_frame();
    assert_eq!(first_request, Some(20));
    assert_eq!(restored.state_digest(), original.state_digest());
}

#[test]
fn v1_preserves_blitter_writes_ahead_of_the_raster() {
    let mut state = Emulator::new(MemoryConfig::a1200()).suspend().into_state();
    state.cpu_lead = 908;
    state.blitter.spill_writes = vec![(0x100, 140, 0x1234), (0x100, 700, 0x5678)];
    let paused = decode_state(&encode_state(&state).unwrap()).unwrap();
    assert_eq!(
        paused.state().blitter.spill_writes,
        state.blitter.spill_writes
    );
    let mut machine = paused.resume();
    machine.run_scanline();
    let paused = machine.suspend();
    assert_eq!(
        paused.state().blitter.spill_writes,
        state.blitter.spill_writes
    );
    let mut machine = decode_state(&encode_state(paused.state()).unwrap())
        .unwrap()
        .resume();
    machine.run_scanline();
    assert_eq!(machine.suspend().state().blitter.spill_writes, []);

    for invalid in [(0x100, 140, 0), (0x100, 908, 0), (0x20_0000, 700, 0)] {
        state.blitter.spill_writes[1] = invalid;
        assert!(encode_state(&state).is_err());
    }
}

#[test]
fn v1_resumes_a_paused_blit_with_its_pending_destination_word() {
    use rumiga_core::custom;
    let mut machine = Emulator::new(MemoryConfig::a500());
    let mut rom = vec![0; 256 * 1024];
    rom[..12].copy_from_slice(&[0, 4, 0, 0, 0, 0xfc, 0, 8, 0x4e, 0x72, 0x27, 0]);
    machine.load_rom(&rom);
    let source: Vec<_> = (0..512_u16).map(|i| i.to_le_bytes()[0]).collect();
    machine.memory.chip_ram_mut()[0x1000..0x1200].copy_from_slice(&source);
    for (reg, value) in [
        (custom::DMACON, 0x8240),
        (custom::BLTCON0, 0x09f0),
        (custom::BLTAPTL, 0x1000),
        (custom::BLTDPTL, 0x2000),
        (custom::BLTSIZE, 4 << 6),
    ] {
        machine.dispatch_register_write(reg, value);
    }
    machine.run_scanline();
    assert!(machine.blitter.busy);
    assert!((0x1002..0x1200).contains(&machine.blitter.bltapt));
    machine.dispatch_register_write(custom::DMACON, 0x40);
    let state = machine.suspend().snapshot();
    assert!(state.blitter.pending_d.is_some());
    let mut restored = decode_state(&encode_state(&state).unwrap())
        .unwrap()
        .resume();
    restored.run_scanline();
    assert_eq!(restored.blitter.bltapt, state.blitter.bltapt);
    restored.dispatch_register_write(custom::DMACON, 0x8040);
    for _ in 0..2 {
        restored.run_scanline();
    }
    assert!(restored.blitter.done);
    assert_ne!(restored.chipset.intreq & custom::INT_BLIT, 0);
    assert_eq!(&restored.memory.chip_ram()[0x2000..0x2200], &source);
    let mut invalid = state;
    invalid.blitter.word_clocks = 0;
    assert!(encode_state(&invalid).is_err());
}

// Suspend with one word still awaiting Paula's next line grant.
#[test]
fn v1_resumes_a_buffered_dd_read_without_replaying_the_track() {
    use rumiga_core::custom;
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.mount_boot_floppy(0, vec![0; 901_120]);
    machine.floppy.selected = 0xe;
    machine.floppy.drives[0].motor = true;
    machine.cpu.stopped = 1;
    machine.chipset.dmacon = 0x210;
    machine.floppy.write_dsklen(0x8002, 0);
    machine.floppy.write_dsklen(0x8002, 0);
    machine.run_scanline();
    machine.run_scanline();
    assert_eq!(machine.floppy.dskpt, 2);
    assert_eq!(machine.floppy.dsk_length, 0);
    let paused = machine.suspend();
    let mut restored = decode_state(&encode_state(paused.state()).unwrap())
        .unwrap()
        .resume();
    let mut original = paused.resume();
    for machine in [&mut original, &mut restored] {
        machine.run_scanline();
        assert_eq!(machine.floppy.dskpt, 4);
        assert_eq!(&machine.memory.chip_ram()[..4], &[0xaa; 4]);
        assert_ne!(machine.chipset.intreq & custom::INT_DSKBLK, 0);
    }
    assert!(
        encode_state(original.suspend().state()).unwrap()
            == encode_state(restored.suspend().state()).unwrap()
    );
}

#[test]
fn v1_preserves_active_audio_and_copper_interrupt_latches() {
    use rumiga_core::{audio::AudioPhase, custom};
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.dispatch_register_write(custom::AUD3LEN, 148);
    machine.dispatch_register_write(custom::AUD3PER, 199);
    machine.dispatch_register_write(custom::DMACON, 0x8208);
    machine.run_scanline();
    machine.run_scanline();
    machine.run_scanline();
    machine.copper.irq_mask = custom::INT_RBF;
    machine.copper.irq_delay = 4;
    let paused = machine.suspend();
    assert!(matches!(
        paused.state().audio.channels[3].phase,
        AudioPhase::Playing(_)
    ));
    assert_ne!(paused.state().audio.dma.grants, 0);
    let image = encode_state(paused.state()).unwrap();
    let loaded = decode_state(&image).unwrap();
    assert!(encode_state(loaded.state()).unwrap() == image);
    let mut original = paused.resume();
    let mut restored = loaded.resume();
    for _ in 0..4 {
        original.run_scanline();
        restored.run_scanline();
    }
    assert!(
        encode_state(original.suspend().state()).unwrap()
            == encode_state(restored.suspend().state()).unwrap()
    );
}

#[test]
fn v1_preserves_port_two_and_the_next_joystick_event() {
    use rumiga_core::{custom, replay::InputRecording};
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.joystick(2, true);
    machine.dispatch_register_write(custom::JOYTEST, 0);
    machine.attach_input_replay(
        InputRecording::parse("rumiga.input-recording.v1\n0 stick 0 0\n").unwrap(),
    );
    let bytes = encode_state(machine.suspend().state()).unwrap();
    let paused = decode_state(&bytes).unwrap();
    assert!(paused.state().memory.joystick_fire);
    let mut restored = paused.resume();
    assert_eq!(restored.memory.read_custom_reg(custom::JOY1DAT), 3);
    restored.run_frame();
    assert!(!restored.suspend().state().memory.joystick_fire);
}

#[test]
fn a1200_warm_instruction_cache_survives_the_v1_round_trip() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    let mut rom = vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x8000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00f8_0100_u32.to_be_bytes());
    // Enable and clear the instruction cache, then run a long DBF loop.
    rom[0x100..0x112].copy_from_slice(&[
        0x70, 9, 0x4e, 0x7b, 0, 2, 0x72, 0xff, 0x4e, 0x71, 0x51, 0xc9, 0xff, 0xfc, 0x4e, 0x72,
        0x27, 0,
    ]);
    machine.load_rom(&rom);
    machine.run_scanline();
    let paused = machine.suspend();
    let cache = &paused.state().cpu_timing.instruction_cache;
    assert_eq!(cache.tags[2], 0x00f8_0109);
    assert_eq!(cache.tags[3], 0x00f8_010d);
    let restored = decode_state(&encode_state(paused.state()).unwrap()).unwrap();
    assert_eq!(restored.state().cpu_timing, paused.state().cpu_timing);
    let mut original = paused.resume();
    let mut restored = restored.resume();
    original.run_scanline();
    restored.run_scanline();
    assert_eq!(restored.state_digest(), original.state_digest());
}

#[test]
fn v1_rejects_an_invalid_right_edge_palette_index() {
    let mut state = Emulator::new(MemoryConfig::a1200()).suspend().into_state();
    state.playfield.right_edge[0] = 256;
    assert!(encode_state(&state).is_err());
}

#[test]
fn v1_preserves_pending_palette_indices_with_either_window_latch() {
    for (written, open) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        machine.playfield.diwhigh_written = written;
        machine.playfield.horizontal_open = open;
        machine.playfield.right_edge[..4].copy_from_slice(&[0, 1, 255, u16::MAX]);
        let paused = machine.suspend();
        let image = encode_state(paused.state()).unwrap();
        let restored = decode_state(&image).unwrap().resume();
        assert_eq!(restored.playfield.diwhigh_written, written);
        assert_eq!(restored.playfield.horizontal_open, open);
        assert_eq!(
            restored.playfield.right_edge,
            paused.state().playfield.right_edge
        );
    }
}

#[test]
fn v1_restores_collisions_and_loads_images_without_them() {
    let load = |machine: Emulator| {
        let image = encode_state(machine.suspend().state()).unwrap();
        (decode_state(&image).unwrap().resume(), image)
    };
    let (empty, image) = load(Emulator::new(MemoryConfig::a1200()));
    assert_eq!(
        empty.playfield.collisions,
        rumiga_core::playfield::Collisions::default()
    );
    for edge in [0, 1] {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        machine.playfield.right_edge[3] = edge;
        machine.playfield.collisions.data = 0x4201;
        machine.playfield.collisions.control = 0xf0c3;
        machine.playfield.collisions.control2 = 0x0041;
        let digest = machine.state_digest();
        let (restored, larger) = load(machine);
        assert!(larger.len() > image.len());
        assert_eq!(restored.playfield.collisions.data, 0x4201);
        assert_eq!(restored.state_digest(), digest);
    }
    let mut state = Emulator::new(MemoryConfig::a1200()).suspend().into_state();
    state.playfield.collisions.data = 0x8000;
    assert!(encode_state(&state).is_err());
}

// An AGA sprite wraps into the visible tail. The next line's Copper
// changes the sprite bank while this row is still being displayed.
#[test]
fn v1_restores_the_pending_sprite_source_before_a_bank_change() {
    use rumiga_core::custom;
    let mut machine = Emulator::new(MemoryConfig::a1200());
    let mut rom = vec![0; 512 * 1024];
    rom[4..8].copy_from_slice(&0x00f8_0100_u32.to_be_bytes());
    rom[0x100..0x104].copy_from_slice(&[0x4e, 0x72, 0x27, 0]);
    machine.load_rom(&rom);
    machine.chipset.vpos = machine.video_standard().first_visible_line();
    machine.memory.custom_regs[usize::from(custom::BPLCON0 / 2)] = 1;
    machine.playfield.bplcon3 = 2;
    machine.playfield.color_aga[17] = 0x00ff_0000;
    machine.playfield.color_aga[33] = 0x0000_ff00;
    let sprite = &mut machine.sprites.sprites[0];
    sprite.active = true;
    sprite.pos = 4;
    sprite.pt = 0x100;
    machine.memory.chip_ram_mut()[0x100..0x102].fill(0xff);
    machine.dispatch_register_write(custom::DMACON, 0x8220);
    machine.run_scanline();
    assert_eq!(machine.framebuffer()[750], 0xf800);
    let paused = machine.suspend();
    let mut restored = decode_state(&encode_state(paused.state()).unwrap())
        .unwrap()
        .resume();
    let mut original = paused.resume();
    for m in [&mut original, &mut restored] {
        m.memory.chip_ram_mut()[..8].copy_from_slice(&[1, 0x0c, 0, 0x21, 0xff, 0xff, 0xff, 0xfe]);
        m.dispatch_register_write(custom::DMACON, 0x8080);
        m.dispatch_register_write(custom::COPJMP1, 0);
        m.run_scanline();
        assert_eq!(m.framebuffer()[750], 0x07e0);
    }
    assert_eq!(original.framebuffer(), restored.framebuffer());
    assert_eq!(original.state_digest(), restored.state_digest());
}
