// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

#[test]
fn a1200_absolute_or_waits_for_both_cia_strobes() {
    chip_subroutine(
        &[0x7000, 0x8139, 0x00bf, 0xe001, 0x4e71, 0x4e75],
        [
            [33, 40, 14, 16, 16, 3, 3, 3, 27, 8, 70, 0, 15, 1],
            [31, 40, 18, 16, 16, 3, 4, 4, 25, 8, 66, 0, 13, 3],
        ],
    );
}

// FS-UAE custom.cpp send_intreq_do rechecks the CIA line three
// colour clocks after the write to INTREQ.
#[test]
fn a1200_intreq_clear_precedes_held_cia_reassertion() {
    let mut m = rom_machine(
        0x100,
        &[
            0x33fc,
            custom::INT_PORTS,
            0xdf,
            0xf09c,
            0x3039,
            0xdf,
            0xf01e,
            0x4e72,
            0x2700,
        ],
    );
    m.memory.cia.get_mut().cia_a.icr_ir = true;
    m.chipset.intreq = custom::INT_PORTS;
    let mut trace = alloc::vec::Vec::new();
    m.run_frame_observed(|e, _| {
        if e.cpu.stopped == 0 {
            trace.push(e.chipset.intreq & custom::INT_PORTS);
        }
    });
    assert_eq!(trace, [custom::INT_PORTS, 0, custom::INT_PORTS]);
}

#[test]
fn a1200_trap_frame_vector_and_handler() {
    let words = [
        0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0, 0x1002,
        0x80, // TRAP #0 vector
        0x21fc, 0x4e40, 0x4e71, 0x1000, 0x21fc, 0x4e72, 0x2700, 0x1004, 0x4ef8, 0x1000,
    ];
    for (start, expected) in [
        (0x100, [33, 40, 14, 16, 12, 16, 56, 0]),
        (0x102, [31, 40, 18, 16, 12, 16, 56, 0]),
    ] {
        let mut m = rom_machine(start, &words);
        assert_eq!(rom_durations(&mut m, 8), expected);
        assert_eq!(m.cpu.pc, 0x1004);
    }
}

// FS-UAE audio.cpp AUDxDAT counts a CPU write in states 2 and 3
// exactly like a DMA word, without moving the DMA pointer.
#[test]
fn a1200_audio_data_write_counts_during_playback() {
    let mut m = rom_machine(0x100, &[0x33fc, 0x1234, 0xdf, 0xf0aa, 0x4e71]);
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_AUD0;
    let ch = &mut m.audio.channels[0];
    ch.phase = crate::audio::AudioPhase::Playing(0);
    ch.dma_enabled = true;
    ch.len = 7;
    ch.len_counter = 1;
    ch.period_counter = 100;
    ch.ptr = 0x200;
    rom_durations(&mut m, 1);
    m.dispatch_guest_writes();
    let ch = &m.audio.channels[0];
    assert_eq!(
        (ch.dat, ch.ptr, ch.len_counter, ch.irq_pending),
        (0x1234, 0x200, 7, true)
    );
}

#[test]
fn a1200_cia_set_and_bit_change_count_all_strobes() {
    chip_subroutine(
        &[
            0x43f9, 0x00bf, 0xd100, 0x50d1, 0x1280, 0x50d1, 0x0891, 0x0003, 0x08d1, 0x0003, 0x4e71,
            0x4e75,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 3, 3, 3, 27, 16, 34, 40, 40, 80, 80, 0, 15, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 3, 4, 4, 25, 16, 30, 40, 40, 80, 80, 0, 13, 3,
            ],
        ],
    );
}

// FS-UAE dmal_func -> DSKDATR drains the FIFO at the leading
// edge of each grant, including an instruction ending on that edge.
#[test]
fn last_disk_slot_is_visible_at_retirement() {
    for config in [MemoryConfig::a500(), MemoryConfig::a1200()] {
        let mut m = Emulator::new(config);
        m.mount_boot_floppy(0, alloc::vec![0; 901_120]);
        let disk = &mut m.floppy;
        disk.selected = 0xe;
        disk.drives[0].motor = true;
        disk.write_dsklen(0x8002, 0);
        disk.write_dsklen(0x8002, 0);
        for v in 0..2 {
            disk.rotate(
                crate::events::LINE_CLOCKS,
                crate::events::LINE_CLOCKS,
                v,
                true,
                false,
            );
        }
        assert_eq!(disk.dsk_length, 0);
        let aga = m.chipset.aga;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = m.split_bus().1;
        for (from, to, expected) in [(0, 21, 0), (21, 22, custom::INT_DSKBLK), (22, 24, 0)] {
            let irq = bus.advance_devices(&mut line, u64::from(from), from..to, [0; 2]);
            assert_eq!(irq & custom::INT_DSKBLK, expected, "AGA {aga}, clock {to}");
        }
    }
}

// FS-UAE 3.2.35 COPJMP2 during active DMA. The write leaves
// the old IP visible until the Copper loads COP2LC.
#[test]
fn a1200_cpu_copper_jump_loads_on_the_next_slot() {
    let words = [
        0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xffff, 0xfffe, 0x200, 0x23fc, 0,
        0x200, 0xdf, 0xf084, 0x33fc, 0x8280, 0xdf, 0xf096, 0x33c0, 0xdf, 0xf08a, 0x2010, 0x2010,
        0x2010, 0x2010, 0x4e71, 0x4e72, 0x2700,
    ];
    for (start, mid) in [(0x100, 0x202), (0x102, 0x204)] {
        let mut m = rom_machine(start, &words);
        let mut trace = alloc::vec::Vec::new();
        m.run_frame_observed(|e, _| {
            if e.cpu.stopped == 0 {
                trace.push(e.copper.pc);
            }
        });
        assert_eq!(&trace[5..10], &[0, 4, 0x200, mid, 0x204]);
    }
}
