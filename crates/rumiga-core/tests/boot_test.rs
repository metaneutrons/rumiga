// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Integration tests that measure emulator behavior with real Kickstart images.

use rumiga_core::MachineController;
use rumiga_core::emulator::Emulator;
use rumiga_core::memory::MemoryConfig;
mod support;
use support::read_media;

#[test]
#[ignore = "requires a local Kickstart 1.3 ROM"]
fn kickstart_13_advances_cpu_after_five_frames() {
    let rom = read_media("RUMIGA_A500_KICK13_ROM", "kick.a500.34.005.rom");
    assert_eq!(rom.len(), 256 * 1024, "ROM must be 256KB");

    let mut emu = Emulator::new(MemoryConfig::a500());
    emu.load_rom(&rom);

    let reset_pc = emu.cpu.pc;
    for _ in 0..5 {
        emu.run_frame();
    }

    assert_ne!(emu.cpu.pc, reset_pc);
    assert!(
        emu.total_cycles > 500_000,
        "Expected >500k cycles after five PAL frames, got {}",
        emu.total_cycles
    );
}

#[test]
#[ignore = "requires a local Kickstart 1.3 ROM"]
fn kickstart_13_reset_pc_points_into_loaded_rom_and_cpu_executes() {
    let rom = read_media("RUMIGA_A500_KICK13_ROM", "kick.a500.34.005.rom");
    assert_eq!(rom.len(), 256 * 1024, "ROM must be 256KB");

    let mut emu = Emulator::new(MemoryConfig::a500());
    emu.load_rom(&rom);

    // The reset PC occupies bytes 4–7 in the ROM image.
    let pc = u32::from_be_bytes([rom[4], rom[5], rom[6], rom[7]]);
    assert!(
        (0x00FC_0000..0x0100_0000).contains(&pc),
        "Reset PC should point into the 256KB ROM mapping, got 0x{pc:08X}"
    );
    assert_eq!(emu.cpu.pc, pc, "CPU should load the ROM reset PC");

    emu.run_frame();
    assert!(
        emu.total_cycles > 0,
        "CPU should execute instructions after loading the reset PC"
    );
}

#[test]
#[ignore = "requires a local Kickstart 1.3 ROM"]
fn kickstart_13_framebuffer_has_nonzero_pixels_after_100_frames() {
    let rom = read_media("RUMIGA_A500_KICK13_ROM", "kick.a500.34.005.rom");
    assert_eq!(rom.len(), 256 * 1024, "ROM must be 256KB");
    let mut emu = Emulator::new(MemoryConfig::a500());
    emu.load_rom(&rom);

    for _ in 0..100 {
        emu.run_frame();
    }

    let fb = emu.framebuffer();
    let non_zero = fb.iter().filter(|&&p| p != 0).count();
    println!(
        "After 100 frames: {} cycles, {}/{} non-zero pixels",
        emu.total_cycles,
        non_zero,
        fb.len()
    );

    assert!(
        non_zero > 0,
        "Expected at least one nonzero framebuffer pixel after 100 frames"
    );
}

#[test]
#[ignore = "requires a local Kickstart 1.3 ROM"]
fn kickstart_13_executes_for_150_frames_without_panicking() {
    let rom = read_media("RUMIGA_A500_KICK13_ROM", "kick.a500.34.005.rom");
    assert_eq!(rom.len(), 256 * 1024, "ROM must be 256KB");
    let reset_pc = u32::from_be_bytes([rom[4], rom[5], rom[6], rom[7]]);
    let mut emu = Emulator::new(MemoryConfig::a500());
    emu.load_rom(&rom);

    for _ in 0..150 {
        emu.run_frame();
    }

    assert!(
        emu.total_cycles > 10_000_000,
        "Expected >10M cycles, got {}",
        emu.total_cycles
    );

    let pc = emu.cpu.pc;
    assert!(
        pc != reset_pc || emu.cpu.is_stopped(),
        "Expected CPU to leave its reset PC or stop after 150 frames, PC=${pc:08X}"
    );

    println!(
        "After 150 frames: PC=${:08X} cycles={} stopped={}",
        pc,
        emu.total_cycles,
        emu.cpu.is_stopped()
    );
}

#[test]
#[ignore = "requires a local Kickstart 1.3 ROM"]
fn kickstart_13_observes_two_or_more_configured_display_planes() {
    let rom = read_media("RUMIGA_A500_KICK13_ROM", "kick.a500.34.005.rom");
    assert_eq!(rom.len(), 256 * 1024, "ROM must be 256KB");
    let mut emu = Emulator::new(MemoryConfig::a500());
    emu.load_rom(&rom);

    let mut max_planes: usize = 0;
    let mut frame_of_maximum: usize = 0;

    for frame in 0..1000 {
        emu.run_frame();
        let planes = emu
            .early_video_scanlines
            .iter()
            .map(|line| line.num_planes)
            .max()
            .unwrap_or(0);
        if planes > max_planes {
            max_planes = planes;
            frame_of_maximum = frame;
        }
    }

    println!(
        "Max configured bitplanes observed: {max_planes} at frame {frame_of_maximum} \
         (total_cycles={})",
        emu.total_cycles
    );

    assert!(
        max_planes >= 2,
        "Expected at least two configured display planes during 1000 frames, observed {max_planes}"
    );
}

#[test]
#[ignore = "requires a local A1200 Kickstart 3.1 ROM"]
fn kickstart_31_a1200_executes_for_155_frames() {
    let rom = read_media("RUMIGA_A1200_ROM", "kick.a1200.40.068.rom");
    assert_eq!(
        rom.len(),
        512 * 1024,
        "A1200 Kickstart 3.1 ROM must be 512KB"
    );
    let reset_pc = u32::from_be_bytes([rom[4], rom[5], rom[6], rom[7]]);
    assert!(
        (0x00F8_0000..0x0100_0000).contains(&reset_pc),
        "A1200 reset PC should point into the 512KB ROM mapping, got 0x{reset_pc:08X}"
    );

    let mut emu = Emulator::new(MemoryConfig::a1200());
    emu.load_rom(&rom);
    assert_eq!(emu.cpu.pc, reset_pc, "CPU should load the ROM reset PC");

    for _ in 0..5 {
        emu.run_frame();
    }

    assert!(
        emu.total_cycles > 500_000,
        "Expected >500k cycles after 5 frames in A1200 mode, got {}",
        emu.total_cycles
    );

    // Continue running to measure CPU progress over 150 more PAL frames.
    for _ in 0..150 {
        emu.run_frame();
    }

    assert!(
        emu.total_cycles > 10_000_000,
        "Expected >10M cycles, got {}",
        emu.total_cycles
    );

    let current_pc = emu.cpu.pc;
    assert!(
        current_pc != reset_pc || emu.cpu.is_stopped(),
        "Expected CPU to leave its reset PC or stop after 155 frames, PC=0x{current_pc:08X}"
    );

    println!(
        "A1200 after 155 frames: PC=0x{:08X} cycles={} stopped={}",
        current_pc,
        emu.total_cycles,
        emu.cpu.is_stopped()
    );
}

#[test]
#[ignore = "requires local A1200 Kickstart 3.1.4 and Workbench HDF images"]
fn a1200_rom_and_hdf_issue_a_read_sector_command() {
    let rom = read_media("RUMIGA_A1200_KICK314_ROM", "kick.a1200.46.143.rom");
    let hdf_data = read_media("RUMIGA_A1200_HDF", "workbench-314.hdf");
    assert_eq!(
        rom.len(),
        512 * 1024,
        "A1200 Kickstart 3.1.4 ROM must be 512KB"
    );

    let mut emu = Emulator::new(MemoryConfig::a1200());
    emu.load_rom(&rom);
    emu.insert_hdf(hdf_data);

    // Stop once the IDE command log records a read-sector command, or after the frame limit.
    for _ in 0..2000 {
        emu.run_frame();
        // Check if we have issued a READ SECTORS command (0x20 or 0x21)
        let ide = emu.memory.ide.borrow();
        if ide.command_log.contains(&0x20) || ide.command_log.contains(&0x21) {
            println!(
                "SUCCESS: Reached READ SECTORS command: {:?}",
                ide.command_log
            );
            return;
        }
    }

    let ide = emu.memory.ide.borrow();
    panic!(
        "Failed to reach READ SECTORS.\n\
         IDE Status: 0x{:02X}\n\
         IDE Error: 0x{:02X}\n\
         IDE DevCon: 0x{:02X}\n\
         IDE Select: 0x{:02X}\n\
         IDE Pending IRQ: {}\n\
         IDE Data Index: {}/{}\n\
         IDE Data Direction: {:?}\n\
         Gayle IRQ: 0x{:02X}\n\
         Gayle IntEna: 0x{:02X}\n\
         Chipset IntReq: 0x{:04X}\n\
         Chipset IntEna: 0x{:04X}\n\
         CPU PC: 0x{:08X}\n\
         CPU SR: 0x{:04X}\n\
         CPU Stopped: {} (0x{:08X})\n\
         CIA-A CRA: 0x{:02X} ICR_Mask: 0x{:02X} ICR_Data: 0x{:02X} IR: {} TimerA: 0x{:04X} LatchA: 0x{:04X}\n\
         CIA-B CRA: 0x{:02X} ICR_Mask: 0x{:02X} ICR_Data: 0x{:02X} IR: {} TimerA: 0x{:04X} LatchA: 0x{:04X}\n\
         Command log: {:?}",
        ide.status,
        ide.error,
        ide.devcon,
        ide.select,
        ide.pending_irq,
        ide.data_index,
        ide.data_buffer.len(),
        ide.data_direction,
        emu.memory.gayle_irq,
        emu.memory.gayle_intena,
        emu.chipset.intreq,
        emu.chipset.intena,
        emu.cpu.pc,
        emu.cpu.get_sr(),
        emu.cpu.is_stopped(),
        emu.cpu.stopped,
        emu.memory.cia.borrow().cia_a.cra,
        emu.memory.cia.borrow().cia_a.icr_mask,
        emu.memory.cia.borrow().cia_a.icr_data,
        emu.memory.cia.borrow().cia_a.icr_ir,
        emu.memory.cia.borrow().cia_a.timer_a,
        emu.memory.cia.borrow().cia_a.timer_a_latch,
        emu.memory.cia.borrow().cia_b.cra,
        emu.memory.cia.borrow().cia_b.icr_mask,
        emu.memory.cia.borrow().cia_b.icr_data,
        emu.memory.cia.borrow().cia_b.icr_ir,
        emu.memory.cia.borrow().cia_b.timer_a,
        emu.memory.cia.borrow().cia_b.timer_a_latch,
        ide.command_log
    );
}

#[test]
#[ignore = "requires a local Kickstart 1.3 ROM"]
fn kickstart_mid_frame_restore_tracks_uninterrupted_execution() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.load_rom(&read_media(
        "RUMIGA_A500_KICK13_ROM",
        "kick.a500.34.005.rom",
    ));
    for _ in 0..100 {
        machine.run_frame();
    }
    for _ in 0..137 {
        machine.run_scanline();
    }
    let mut controller = MachineController::from(machine);
    let paused = controller.suspend().unwrap();
    let mut restored = Emulator::restore(paused.snapshot()).unwrap();
    let original = controller.resume().unwrap();
    assert_eq!(restored.chipset.vpos, 137);
    for line in 0..625 {
        original.run_scanline();
        restored.run_scanline();
        assert_eq!(original.cpu.pc, restored.cpu.pc, "PC at line {line}");
        assert_eq!(
            original.total_cycles, restored.total_cycles,
            "cycles at line {line}"
        );
        assert_eq!(
            original.chipset.intreq, restored.chipset.intreq,
            "IRQ at line {line}"
        );
    }
    assert_eq!(original.state_digest(), restored.state_digest());
    assert_eq!(original.media_digest(), restored.media_digest());
    assert_eq!(original.framebuffer(), restored.framebuffer());
}
