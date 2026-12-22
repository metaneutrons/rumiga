// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use m68k::AddressBus;
use rumiga_core::{MachineController, MachineStatus, emulator::Emulator, memory::MemoryConfig};

#[test]
fn stopped_is_empty_and_start_never_replaces_a_session() {
    let mut controller = MachineController::new();
    assert_eq!(controller.status(), MachineStatus::Stopped);
    assert!(controller.running_mut().is_none());
    assert!(controller.suspended().is_none());
    assert!(controller.resume().is_none());
    assert!(controller.suspend().is_none());
    assert!(controller.stop().is_none());

    let fresh = controller.start(MemoryConfig::a500()).unwrap();
    fresh.memory.chip_ram[7] = 42;
    assert_eq!(controller.status(), MachineStatus::Running);
    assert!(controller.suspended().is_none());
    assert!(controller.start(MemoryConfig::a1200()).is_none());
    assert_eq!(controller.resume().unwrap().memory.chip_ram[7], 42);

    let paused = controller.suspend().unwrap();
    let ptr = paused.state().memory.chip_ram.as_ptr();
    assert_eq!(controller.status(), MachineStatus::Suspended);
    assert!(controller.running_mut().is_none());
    assert!(controller.start(MemoryConfig::a1200()).is_none());
    let again = controller.suspend().unwrap();
    assert_eq!(again.state().memory.chip_ram.as_ptr(), ptr);

    let detached = controller.stop().unwrap();
    assert_eq!(controller.status(), MachineStatus::Stopped);
    assert!(controller.resume().is_none());
    let fresh = controller.start(MemoryConfig::a500()).unwrap();
    assert_eq!(fresh.memory.chip_ram[7], 0);
    assert_eq!(detached.state().memory.chip_ram[7], 42);
    assert_eq!(detached.state().memory.chip_ram.as_ptr(), ptr);
}

fn counter() -> Emulator {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.overlay = false;
    machine.cpu.pc = 0x1000;
    // ADDQ.L #1,D0 / BRA.S back to ADDQ
    machine.memory.write_long(0x1000, 0x5280_60fc);
    machine
}

#[test]
fn suspension_and_stop_preserve_the_exact_execution_boundary() {
    let mut reference = counter();
    let mut controller = MachineController::from(counter());
    let machine = controller.running_mut().unwrap();
    let ram = machine.memory.chip_ram.as_ptr();
    machine.step_instruction();
    reference.step_instruction();
    for _ in 0..3 {
        let state = controller.suspend().unwrap().state();
        assert_eq!(state.cpu.pc, reference.cpu.pc);
        assert_eq!(state.total_cycles, reference.total_cycles);
        assert_eq!(state.memory.chip_ram.as_ptr(), ram);
        assert!(controller.running_mut().is_none());
        let machine = controller.resume().unwrap();
        assert_eq!(machine.memory.chip_ram.as_ptr(), ram);
        machine.run_scanline();
        reference.run_scanline();
        assert_eq!(machine.state_digest(), reference.state_digest());
    }

    let detached = controller.stop().unwrap();
    assert_eq!(controller.status(), MachineStatus::Stopped);
    assert!(controller.running_mut().is_none());
    assert!(controller.suspended().is_none());
    assert_eq!(detached.state().memory.chip_ram.as_ptr(), ram);
    let mut next = MachineController::from(detached);
    assert_eq!(next.status(), MachineStatus::Suspended);
    assert!(next.running_mut().is_none());
    let machine = next.resume().unwrap();
    machine.run_frame();
    reference.run_frame();
    assert_eq!(machine.state_digest(), reference.state_digest());
    assert_eq!(machine.framebuffer(), reference.framebuffer());
}

// Source comparison only: WinUAE ab97b12f, disk.cpp drive_eject,
// drive_insert and drive_step, A500 DD drive with motor on. Rumiga uses
// the deterministic base spin-up delay without WinUAE's random jitter.
#[test]
fn eject_removes_media_and_signals_a_change_without_unplugging_the_drive() {
    let mut machine = counter();
    machine.insert_floppy(0, vec![0; 901_120]);
    let drive = &mut machine.floppy.drives[0];
    drive.dirty = true;
    drive.cyl = 3;
    drive.motor = true;
    drive.dskready = true;
    drive.disk_changed = false;
    drive.mfm_track.push(0x4489);
    drive.mfm_pos = 12;
    let original = drive.data.as_ref().unwrap().as_ptr();
    machine.floppy.selected = 0x0e;
    machine.update_disk_status();
    assert_eq!(machine.memory.disk_status & 0x24, 0x04);

    let image = machine.eject_floppy(0).unwrap();
    assert!(!machine.floppy.has_disk());
    assert_eq!(image.as_ptr(), original);
    assert_eq!(machine.memory.disk_status & 0x24, 0x20);
    let drive = &machine.floppy.drives[0];
    assert!(drive.motor && drive.disk_changed && !drive.dskready && !drive.dirty);
    assert_eq!(drive.cyl, 3);
    assert_eq!(drive.mfm_track, [] as [u16; 0]);
    assert_eq!(drive.mfm_pos, 0);
    assert!(machine.eject_floppy(0).is_none());
    assert!(machine.eject_floppy(4).is_none());
    machine.insert_floppy(0, image);
    assert!(machine.floppy.drives[0].dskready_up_time > 0);
    machine.floppy.disk_select(0x70);
    machine.floppy.disk_select(0x71);
    assert!(!machine.floppy.drives[0].disk_changed);
}

#[test]
fn disk_change_drops_partial_writes_only_for_the_selected_drive() {
    use rumiga_core::floppy::{DskDmaState, FloppyController};
    let mut controller = FloppyController::new();
    controller.insert_disk(0, vec![1; 512]);
    controller.insert_disk(1, vec![2; 512]);
    controller.selected = 0x0e;
    controller.write_dsklen(0xc004, 0);
    controller.write_dsklen(0xc004, 0);
    let mut ram = [0x44, 0x89, 0x12, 0x34, 0x56, 0x78, 0, 0];
    assert!(controller.disk_dma_cycle(&mut ram));
    let _ = controller.eject_disk(1);
    assert_eq!(controller.write_buffer, [0x4489]);
    let _ = controller.eject_disk(0);
    assert_eq!(controller.write_buffer, [] as [u16; 0]);
    assert!(controller.disk_dma_cycle(&mut ram));
    controller.insert_disk(0, vec![3; 512]);
    assert_eq!(controller.write_buffer, [] as [u16; 0]);
    assert_eq!(controller.dma_state, DskDmaState::Write);
    assert_eq!(controller.dsk_length, 2);
    assert!(!controller.pending_blk_irq);
}

// FS-UAE 3.2.35 drive_reset / drive_step, DISK_select and CIAB port B.
#[test]
fn boot_media_and_hot_swap_have_different_change_latches() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.mount_boot_floppy(0, vec![0; 901_120]);
    machine.floppy.disk_select(0xf7);
    machine.update_disk_status();
    assert_eq!(machine.memory.disk_status & 0x3c, 0x2c);
    let disk = machine.eject_floppy(0).unwrap();
    machine.insert_floppy(0, disk);
    assert_eq!(machine.memory.disk_status & 4, 0);
    machine.floppy.disk_select(0xf6);
    machine.floppy.disk_select(0xf7);
    machine.update_disk_status();
    assert_eq!(machine.memory.disk_status & 4, 4);
}

#[test]
fn drive_select_does_not_enable_cia_flag_interrupts() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.write_byte(0x00bf_d100, 0x77);
    assert_eq!(machine.memory.cia.borrow().cia_b.icr_mask & 0x10, 0);
}
