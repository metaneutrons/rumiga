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
