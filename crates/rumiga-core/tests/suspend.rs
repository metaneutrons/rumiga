// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Compare restoration to the same uninterrupted machine, including state
//! outside the deterministic regression digests.

#![cfg(feature = "std")]

use m68k::AddressBus;
use rumiga_core::emulator::{Emulator, StateError, SuspendedMachine};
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
    let image = stopped.to_bytes().unwrap();
    let restored = SuspendedMachine::from_bytes(&image).unwrap();
    assert!(
        image == restored.to_bytes().unwrap(),
        "non-canonical round trip"
    );
    (stopped.resume(), restored.resume())
}

#[test]
fn instruction_boundary_preserves_pending_writes_and_device_state() {
    let mut machine = running_machine();
    machine.step_instruction();
    machine.cpu.fpr[2] = f64::from_bits(0x7ff8_0000_0000_1234);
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
    assert_eq!(copy.cpu.fpr[2].to_bits(), 0x7ff8_0000_0000_1234);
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
    assert!(original.suspend().to_bytes().unwrap() == copy.suspend().to_bytes().unwrap());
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
    assert!(original.suspend().to_bytes().unwrap() == copy.suspend().to_bytes().unwrap());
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
    assert!(original.suspend().to_bytes().unwrap() == committed.suspend().to_bytes().unwrap());
}

#[test]
fn corrupted_or_incompatible_images_leave_the_original_resumable() {
    let stopped = running_machine().suspend();
    let mut image = stopped.to_bytes().unwrap();
    for size in [0, 7, 8, 9, 10, 13, 14, 17, image.len() - 1] {
        assert!(SuspendedMachine::from_bytes(&image[..size]).is_err());
    }
    image.push(0);
    assert!(matches!(
        SuspendedMachine::from_bytes(&image),
        Err(StateError::Damaged)
    ));
    image.pop();
    image[99] ^= 0x80;
    assert!(matches!(
        SuspendedMachine::from_bytes(&image),
        Err(StateError::Damaged)
    ));
    image[8] = 2;
    assert!(matches!(
        SuspendedMachine::from_bytes(&image),
        Err(StateError::UnsupportedVersion(2))
    ));
    image[0] = 0;
    assert!(matches!(
        SuspendedMachine::from_bytes(&image),
        Err(StateError::InvalidHeader)
    ));
    assert_eq!(stopped.resume().cpu.pc, 0x1000);
}
