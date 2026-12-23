// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Compare restoration to the same uninterrupted machine, including state
//! outside the deterministic regression digests.

use m68k::AddressBus;
use rumiga_core::emulator::{Emulator, StateError};
use rumiga_core::events::EventType;
use rumiga_core::memory::MemoryConfig;
use rumiga_core::network::MacAddress;
use rumiga_core::replay::InputRecorder;
use rumiga_core::video::VideoStandard;

fn running_machine() -> Emulator {
    let mut machine = Emulator::new(MemoryConfig {
        slow_ram_size: 512 * 1024,
        fast_ram_size: 1024 * 1024,
        video_standard: VideoStandard::Ntsc,
        ..MemoryConfig::a500()
    });
    machine.memory.overlay = false;
    machine.cpu.pc = 0x1000;
    // ADDQ.L #1,D0 / BRA.S back to ADDQ
    machine.memory.write_long(0x1000, 0x5280_60fc);
    machine.memory.write_word(0x0020_0000, 0x1234);
    machine.memory.write_word(0x00c0_0000, 0x5678);
    machine
}

fn restore(machine: Emulator) -> (Emulator, Emulator) {
    let stopped = machine.suspend();
    let restored = Emulator::restore(stopped.snapshot()).unwrap();
    (stopped.resume(), restored)
}

fn assert_same_observations(first: &Emulator, second: &Emulator) {
    assert_eq!(first.state_digest(), second.state_digest());
    assert_eq!(first.media_digest(), second.media_digest());
    assert_eq!(first.framebuffer(), second.framebuffer());
}

#[test]
fn owning_a_snapshot_transfers_memory_and_copying_it_is_independent() {
    let machine = running_machine();
    let ptr = machine.memory.chip_ram.as_ptr();
    let paused = machine.suspend();
    assert_eq!(paused.state().memory.chip_ram.as_ptr(), ptr);
    let mut copy = paused.snapshot();
    copy.memory.chip_ram[7] = 42;
    assert_eq!(paused.state().memory.chip_ram[7], 0);
    let restored = Emulator::restore(paused.into_state()).unwrap();
    assert_eq!(restored.memory.chip_ram.as_ptr(), ptr);
    assert_eq!(Emulator::restore(copy).unwrap().memory.chip_ram[7], 42);
}

#[test]
fn invalid_device_state_is_rejected_before_execution() {
    let paused = running_machine().suspend();
    let mut state = paused.snapshot();
    state.memory.chip_ram.pop();
    assert!(matches!(
        Emulator::restore(state),
        Err(StateError("memory configuration"))
    ));
    let mut state = paused.snapshot();
    state.floppy.drives[2].id_shift_count = 32;
    assert!(matches!(
        Emulator::restore(state),
        Err(StateError("disk controller"))
    ));
    let mut state = paused.snapshot();
    state.memory.a2065.ram.clear();
    assert!(matches!(Emulator::restore(state), Err(StateError("A2065"))));
    assert_eq!(paused.resume().cpu.pc, 0x1000);
}

#[test]
fn restored_cpu_timing_must_fit_the_machine_clock() {
    for (config, divisor, colour, max_overlap) in [
        (MemoryConfig::a500(), 1, 1, 0),
        (MemoryConfig::a1200(), 2, 4, 227 * 4),
    ] {
        let mut state = Emulator::new(config).suspend().into_state();
        state.cpu_timing.clock.phase = divisor - 1;
        state.cpu_timing.clock.origin = colour - 1;
        state.cpu_timing.clock.overlap = max_overlap;
        state.cpu_timing.clock.data_overlap = max_overlap != 0;
        state.validate().unwrap();
        state.cpu_timing.clock.origin = colour;
        assert_eq!(state.validate(), Err(StateError("CPU")));
        state.cpu_timing.clock.origin = 0;
        state.cpu_timing.clock.overlap = max_overlap + 1;
        assert_eq!(state.validate(), Err(StateError("CPU")));
        state.cpu_timing.clock.overlap = 0;
        state.cpu_timing.clock.data_overlap = true;
        assert_eq!(state.validate(), Err(StateError("CPU")));
        state.cpu_timing.clock.data_overlap = false;
        state.cpu_timing.clock.phase = divisor;
        assert!(matches!(Emulator::restore(state), Err(StateError("CPU"))));
    }
}

#[test]
fn restored_paula_writes_must_be_pending_and_ordered() {
    let mut state = Emulator::new(MemoryConfig::a1200()).suspend().into_state();
    let empty = (0, 0, 0);
    let recent = (26, 0x4010, 0);
    let older = (18, 0, 0x10);
    state.chipset.ipl_writes = [recent, older];
    state.validate().unwrap();
    for invalid in [
        [empty, older],
        [older, recent],
        [recent, recent],
        [(16, 1, 0), empty],
        [(29, 0, 1), empty],
        [(0, 1, 0), empty],
        [(18, 1, 1), empty],
        [(18, 0, 0), empty],
        [(18, 0x8000, 0), empty],
    ] {
        state.chipset.ipl_writes = invalid;
        assert_eq!(state.validate(), Err(StateError("Paula interrupt")));
    }
    let mut state = Emulator::new(MemoryConfig::a500()).suspend().into_state();
    state.chipset.ipl_writes = [recent, empty];
    assert_eq!(state.validate(), Err(StateError("Paula interrupt")));
}

#[test]
fn restored_cia_phase_must_fit_one_e_clock() {
    for (config, period) in [(MemoryConfig::a500(), 10), (MemoryConfig::a1200(), 20)] {
        let mut state = Emulator::new(config).suspend().into_state();
        state.memory.cia.bus_phase = period - 1;
        state.validate().unwrap();
        state.memory.cia.timer_phase = if period == 10 { 1 } else { period };
        assert_eq!(state.validate(), Err(StateError("CIA timing")));
        state.memory.cia.timer_phase = 0;
        state.memory.cia.bus_phase = period;
        assert!(matches!(
            Emulator::restore(state),
            Err(StateError("CIA timing"))
        ));
    }
}

#[test]
fn instruction_boundary_preserves_pending_writes_and_device_state() {
    let mut machine = running_machine();
    machine.step_instruction();
    machine.cpu.fpr[2] = m68k::fpu::FloatX80::from_extended(0x7fff, 0xc000_0000_0000_1234);
    machine.audio.filter_state_l = -0.0;
    machine.memory.cia.borrow_mut().cia_b.tod_latch = [7, 8, 9];
    machine.memory.dskbytr.set(0x84a4);
    machine.framebuffer[22] = 0xffff;
    machine.sprites.sprites[6].armed = true;
    machine.audio.channels[1].period_counter = 13;
    machine.events.advance(32);
    machine.events.schedule(EventType::Copper, 7);
    machine.enable_a2065(MacAddress::A2065_COMPATIBLE_DEFAULT);
    machine
        .memory
        .a2065
        .borrow_mut()
        .queue_receive_frame(vec![1; 64]);
    machine.memory.write_word(0x00df_f180, 0x0abc);
    let (mut original, mut copy) = restore(machine);
    assert_eq!(copy.cpu.dar[0], 1);
    assert_eq!(copy.memory.read_word(0x0020_0000), 0x1234);
    assert_eq!(copy.memory.read_word(0x00c0_0000), 0x5678);
    assert_eq!(
        copy.cpu.fpr[2].to_extended(),
        (0x7fff, 0xc000_0000_0000_1234)
    );
    assert_eq!(copy.audio.filter_state_l.to_bits(), (-0.0_f32).to_bits());
    assert_eq!(copy.memory.dskbytr.get(), 0x84a4);
    assert_eq!(copy.memory.cia.borrow().cia_b.tod_latch, [7, 8, 9]);
    assert!(copy.memory.a2065.borrow().status().enabled);
    assert!(copy.sprites.sprites[6].armed);
    assert_eq!(copy.framebuffer[22], 0xffff);
    for m in [&mut original, &mut copy] {
        m.events.advance(7);
        assert!(m.events.check_and_fire().contains(EventType::Copper));
        m.run_scanline();
        assert_eq!(m.chipset.color[0], 0x0abc);
    }
    assert_same_observations(&original, &copy);
}

#[test]
fn input_replay_and_recording_continue_with_queue_history() {
    let mut machine = running_machine();
    let mut input = InputRecorder::new();
    input.mouse_move(0, 5, 6);
    input.mouse_move(2, 1, 2);
    machine.attach_input_replay(input.finish().unwrap());
    machine.start_input_recording();
    machine.run_frame();
    machine.mouse_button(true, false);
    machine.mouse_move(-9, 4);
    for key in 0..18 {
        let _ = machine.key_event(key, true);
    }
    let (mut original, mut copy) = restore(machine);
    assert_eq!(copy.frames_run(), 1);
    assert_eq!(copy.key_queue_depth(), 16);
    assert_eq!(copy.key_queue_high_water(), 16);
    assert_eq!(copy.key_events_dropped(), 2);
    assert!(!copy.replay_exhausted());
    for m in [&mut original, &mut copy] {
        m.mouse_button(true, false);
        m.run_frame();
        m.run_frame();
        assert!(m.replay_exhausted());
    }
    assert_eq!(
        original.finish_input_recording(),
        copy.finish_input_recording()
    );
    assert_same_observations(&original, &copy);
}

#[test]
fn partial_ide_sector_and_floppy_dma_resume_without_original_files() {
    let mut machine = Emulator::new(MemoryConfig::a1200());
    machine.insert_hdf(vec![0x88; 1024]);
    machine.insert_floppy(0, vec![0x42; 901_120]);
    machine.floppy.drives[0].dirty = true;
    machine.floppy.disk_select(0x74);
    machine.floppy.write_dsklen(0x8004, 0);
    machine.floppy.write_dsklen(0x8004, 0);
    assert!(machine.floppy.disk_dma_cycle(&mut machine.memory.chip_ram));
    {
        let mut ide = machine.memory.ide.borrow_mut();
        ide.select = 0x40;
        ide.sector = 1;
        ide.nsector = 1;
        ide.write_command(0x30);
        ide.write_data_word(0xabcd);
    }
    let (mut original, mut copy) = restore(machine);
    assert!(copy.floppy_dirty(0));
    assert_eq!(copy.floppy.dsk_length, 3);
    assert_eq!(copy.extract_floppy(0).unwrap()[7], 0x42);
    for m in [&mut original, &mut copy] {
        for _ in 0..3 {
            assert!(m.floppy.disk_dma_cycle(&mut m.memory.chip_ram));
        }
        assert!(m.floppy.pending_blk_irq);
        let mut ide = m.memory.ide.borrow_mut();
        assert_eq!(ide.data_index, 2);
        for _ in 2..512 {
            ide.write_register(0, false, 0x55);
        }
        assert!(ide.pending_irq && ide.hdf_dirty);
        assert_eq!(
            &ide.disk_data.as_ref().unwrap()[511..515],
            &[0x88, 0xab, 0xcd, 0x55]
        );
    }
    let (_, committed) = restore(copy);
    assert!(committed.hdf_dirty());
    assert_eq!(committed.extract_hdf(), original.extract_hdf());
    assert_same_observations(&original, &committed);
}

#[test]
fn instruction_cache_lines_must_match_their_index_and_machine() {
    let mut state = Emulator::new(MemoryConfig::a1200()).suspend().into_state();
    let tag = 0x00f8_0101;
    state.cpu_timing.instruction_cache.tags[0] = tag;
    state.validate().unwrap();
    state.cpu_timing.instruction_cache.tags[1] = tag;
    assert_eq!(state.validate(), Err(StateError("CPU")));
    state.cpu_timing.instruction_cache.tags[1] = 0x1005;
    state.validate().unwrap();
    state.cpu_timing.instruction_cache.tags[1] = 0x0020_0005;
    assert_eq!(state.validate(), Err(StateError("CPU")));
    state.cpu_timing.instruction_cache.tags[1] = u32::MAX;
    state.cpu_timing.instruction_cache.held = 0x00f8_0102;
    assert_eq!(state.validate(), Err(StateError("CPU")));
    let mut state = Emulator::new(MemoryConfig::a500()).suspend().into_state();
    state.cpu_timing.instruction_cache.held = 0x00fc_0100;
    assert_eq!(state.validate(), Err(StateError("CPU")));
}
