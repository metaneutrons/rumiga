// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;

// FS-UAE 3.2.35 `CPUEMU_21`, PAL A1200, synthetic ROMs. Despite
// different reset prefetch lengths, both CLR requests reach CIA-A
// at CPU tick 15. The data strobes occur at ticks 28 and 68.
#[test]
fn a1200_cia_port_writes_wait_for_the_e_clock() {
    for (start, expected) in [(0x100, [33, 40, 0, 3]), (0x102, [31, 40, 3, 0])] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, // CLR.B PRA
                0x13fc, 3, 0xbf, 0xe201, // MOVE.B #3,DDRA
                0x4e71, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, 4), expected);
        assert!(!machine.memory.overlay);
        assert_eq!(machine.memory.cia.get_mut().cia_a.ddra, 3);
    }
}

#[test]
fn a1200_cia_timer_writes_rephase_the_next_transfer() {
    // CIA-B timer A low and high strobes at ticks 28 and 76.
    // CLR.W DDRB uses the new reference and finishes at 116.
    let clocks = rom_steps(
        &[
            0x13fc, 0x44, 0xbf, 0xd400, 0x13fc, 0x41, 0xbf, 0xd500, 0x4279, 0xbf, 0xd200, 0x4e71,
            0x4e72, 0x2700,
        ],
        4,
    );
    assert_eq!(clocks, [33, 48, 28, 0]);
}

#[test]
fn a1200_cia_word_strobes_select_one_lane_after_a_missed_edge() {
    // The first request at tick 21 just missed the edge at tick 20.
    let mut machine = rom_machine(
        0x102,
        &[
            0x33fc, 0x1234, 0xbf, 0xe200, 0x33fc, 0x5678, 0xbf, 0xd200, 0x4e71, 0x4e72, 0x2700,
        ],
    );
    assert_eq!(rom_durations(&mut machine, 3), [51, 40, 0]);
    let cia = machine.memory.cia.get_mut();
    assert_eq!((cia.cia_a.ddra, cia.cia_b.ddra), (0x34, 0x56));
}

#[test]
fn a1200_cia_request_on_vsync_uses_the_new_reference() {
    // FS-UAE CIA_vsync_prehandler / cia_wait_pre. CLR takes six
    // ticks to issue. A request on the E-edge incurs no extra wait.
    let mut machine = rom_machine(0x102, &[0x4239, 0xbf, 0xe001, 0x4e71, 0x4e72, 0x2700]);
    machine.chipset.vpos = 311;
    machine.cpu_lead = CYCLES_PER_LINE - 3;
    assert_eq!(rom_durations(&mut machine, 1), [26]);
}

#[test]
fn a1200_cia_b_drive_select_is_visible_at_the_write_strobe() {
    let mut machine = rom_machine(0x100, &[0x13fc, 0x77, 0xbf, 0xd100, 0x4e71, 0x4e72, 0x2700]);
    assert_eq!(rom_durations(&mut machine, 1), [33]);
    // The bus has completed, but retirement has not dispatched the log.
    assert_eq!(machine.floppy.selected, 0xe);
    assert!(!machine.memory.cia_b_prb_dirty);
}

// CPUEMU_21 op_0839. CIA-B output and CIA-A input share one
// E-clock. Each loop has a write, a bit test, and another write.
#[test]
fn a1200_cia_bit_test_waits_between_drive_select_writes() {
    chip_program(
        &[
            0x41f9, 0xbf, 0xd100, 0x7202, 0x76ff, 0x7000, 0xe388, 0x1083, 0x0839, 5, 0xbf, 0xe001,
            0x10bc, 0xff, 0x51c9, 0xfff0, 0x7601,
        ],
        [
            [
                33, 40, 3, 3, 1, 3, 3, 27, 45, 35, 7, 33, 45, 35, 7, 33, 45, 35, 6, 1,
            ],
            [
                31, 40, 6, 1, 3, 1, 4, 25, 42, 38, 9, 31, 42, 38, 9, 31, 42, 38, 7, 3,
            ],
        ],
    );
}

// CPUEMU_21 op_13c0, op_4a39 and op_1039. A cached loop polling
// CIA-A TOD and timer A high still spends four E-clocks per iteration.
#[test]
fn a1200_cached_cia_timer_poll_waits_for_both_byte_reads() {
    chip_program(
        &[
            0x7009, 0x4e7b, 2, 0x13fc, 8, 0xbf, 0xee01, // enable cache, one-shot
            0x70ff, 0x13c0, 0xbf, 0xe401, 0x13c0, 0xbf, 0xe501, 0x7202, 0x4a39, 0xbf, 0xe801,
            0x6702, 0x7401, 0x1039, 0xbf, 0xe501, 0x4a00, 0x51c9, 0xffec, 0x7601,
        ],
        [
            [
                33, 40, 0, 3, 37, 3, 45, 48, 0, 28, 8, 32, 2, 8, 30, 6, 34, 2, 8, 30, 6, 34, 2, 10,
                1,
            ],
            [
                31, 40, 3, 6, 51, 0, 48, 48, 3, 45, 7, 33, 2, 8, 30, 6, 34, 2, 8, 30, 6, 34, 2, 9,
                3,
            ],
        ],
    );
}

#[test]
fn a1200_cia_control_read_and_write_each_wait_for_an_e_clock() {
    chip_program(
        &[
            0x0239, 0x7f, 0xbf, 0xef01, // ANDI.B #$7F,CRB
            0x41f9, 0xbf, 0xe001, 0x0228, 0x7f, 0xf00, 0x0028, 0x80, 0xf00, 0x4e71,
        ],
        [[33, 40, 80, 3, 65, 68, 3], [31, 40, 80, 6, 82, 68, 0]],
    );
}

// FS-UAE newcpu.cpp mem_access_delay_long_read_ce020. Even aligned
// longwords on the 16-bit custom bus need two separate data strobes.
#[test]
fn a1200_long_beam_read_samples_vhposr_on_the_second_slot() {
    for (start, expected, low) in [
        (0x100, [33, 40, 3, 4, 33, 22, 7, 3, 6, 24, 3], 0x25),
        (0x102, [31, 40, 6, 4, 30, 25, 6, 4, 6, 24, 2], 0x24),
    ] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f9, 0xbf, 0xd100, 0x103c, 0x7f,
                0x1080, 0x2039, 0xdf, 0xf004, // MOVE.L VPOSR,D0
                0x0280, 0, 0xffff, 0x4840, 0xe080, // ANDI / SWAP / ASR
                0x2239, 0xdf, 0xf004, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        assert_eq!(rom_durations(&mut machine, expected.len()), expected);
        assert_eq!(machine.cpu.dar[0], low << 8);
        assert_eq!(machine.cpu.dar[1], 0x2300_0000 + low + 10);
    }
}

#[test]
fn a1200_external_sync_holds_the_beam_at_the_bplcon0_strobe() {
    for (start, held, live) in [(0x100, 0x1a, 0x2c), (0x102, 0x19, 0x29)] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x33fc, 2, 0xdf, 0xf100, 0x3039,
                0xdf, 0xf006, 0x3239, 0xdf, 0xf006, 0x33fc, 0, 0xdf, 0xf100, 0x3439, 0xdf, 0xf006,
                0x4e71, 0x4e72, 0x2700,
            ],
        );
        machine.run_scanline();
        assert_eq!(&machine.cpu.dar[..3], &[held, held, live]);
    }
}

// Rewriting TALO rephases the bus, but the timer continues counting
// from reset. FS-UAE cia.cpp keeps the remainder in div10.
#[test]
fn a1200_cia_timer_edges_are_independent_of_latch_write_phase() {
    for start in [0x100, 0x102] {
        for (extra, expected) in [(0, 0xff), (1, 0xfe), (2, 0xff)] {
            let mut words = alloc::vec![
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 8, 0xbf, 0xee01, 0x70ff,
            ];
            for _ in 0..=extra {
                words.extend_from_slice(&[0x13c0, 0xbf, 0xe401]);
            }
            words.extend_from_slice(&[
                0x13c0, 0xbf, 0xe501, 0x1039, 0xbf, 0xe401, 0x1239, 0xbf, 0xe401, 0x1439, 0xbf,
                0xe401, 0x4e71, 0x4e72, 0x2700,
            ]);
            let mut machine = rom_machine(start, &words);
            machine.run_scanline();
            assert_eq!(
                &machine.cpu.dar[..3],
                &[u32::MAX, expected, expected - 2],
                "start {start:x}, extra {extra}"
            );
        }
    }
}

#[test]
fn a1200_copper_restart_waits_for_a_dma_slot_before_loading_cop1lc() {
    for (start, second) in [(0x100, 10), (0x102, 11)] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x21fc, 0xffff, 0xfffe,
                0x1000, // Copper end marker
                0x33fc, 0x1000, 0xdf, 0xf082, 0x33fc, 0x8280, 0xdf, 0xf096, 0x2f0e, 0x7000, 0x7201,
                0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        let mut trace = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, _| trace.push(m.copper.pc));
        assert_eq!(&trace[..6], &[0; 6]);
        assert!(
            trace[6..second].iter().all(|&pc| pc == 0x1002),
            "{trace:x?}"
        );
        assert_eq!(trace[second], 0x1004);
    }
}

// FS-UAE custom.cpp DMACONR samples BBUSY and BZERO on reads.
// A subsequent DMACON write only retains the control bits.
#[test]
fn a1200_dmaconr_samples_blitter_status_on_word_and_byte_reads() {
    for start in [0x100, 0x102] {
        let mut machine = rom_machine(
            start,
            &[
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x33fc, 0x8240, 0xdf, 0xf096,
                0x33fc, 0x0100, 0xdf, 0xf040, 0x33fc, 0x41, 0xdf, 0xf058, 0x4e71, 0x4e71, 0x4e71,
                0x4e71, 0x4e71, 0x4e71, 0x3039, 0xdf, 0xf002, 0x33fc, 0x8020, 0xdf, 0xf096, 0x1239,
                0xdf, 0xf002, 0x4e71, 0x4e72, 0x2700,
            ],
        );
        let mut samples = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, _| samples.push(m.chipset.dmacon));
        assert_eq!(&machine.cpu.dar[..2], &[0x2240, 0x22]);
        assert_eq!(&samples[11..15], &[0x240, 0x2240, 0x260, 0x2260]);
    }
}

// FS-UAE 3.2.35 decide_blitter_line. MUL.L lets the first dot
// complete before MOVEM tries the write slot of a subsequent dot.
#[test]
fn a1200_single_dot_lines_release_suppressed_destination_slots() {
    for (start, reset, full, single) in [(0x100, 7, 23, 19), (0x102, 9, 18, 14)] {
        for (con1, expected) in [(0x51, full), (0x53, single)] {
            let mut machine = rom_machine(
                start,
                &[
                    0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f9, 0xdf, 0xf000, 0x317c,
                    0x8240, 0x96, 0x217c, 0x0b6a, con1, 0x40, 0x317c, 0xfffc, 0x52, 0x317c, 0x302,
                    0x58, 0x4c01, 0, 0x4e71, 0x4e71, 0x4cd7, 0x1, 0x4e71, 0x4e72, 0x2700,
                ],
            );
            let mut ticks = alloc::vec::Vec::new();
            machine.run_scanline_observed(&mut |m, t| {
                ticks.push(t * 2 + reset - u64::from(m.cpu_clock.phase));
            });
            assert_eq!(
                ticks[11] - ticks[10],
                expected,
                "start {start:x}, BLTCON1 {con1:x}"
            );
        }
    }
}

#[test]
fn a1200_absolute_dynamic_bit_test_samples_cia_and_chip_ram() {
    chip_program(
        &[
            0x7206, 0x0339, 0x00bf, 0xe001, 0x6602, 0x7000, 0x41f9, 0x00df, 0xf000, 0x3028, 0x0016,
            0x0139, 0x0000, 0x1000, 0x4e71,
        ],
        [
            [33, 40, 0, 40, 6, 5, 11, 16, 0],
            [31, 40, 3, 37, 7, 7, 11, 17, 3],
        ],
    );
}

// FS-UAE inputdevice.cpp cap_check. Drive both unused port pins
// high, release them, drive P9 low, then release it again.
#[test]
fn a1200_floating_pot_pins_retain_their_levels_independently() {
    let mut machine = rom_machine(
        0x100,
        &[
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x41f9, 0xdf, 0xf000, 0x317c, 0xff00,
            0x34, 0x3028, 0x16, 0x317c, 0x0f00, 0x34, 0x3228, 0x16, 0x317c, 0x8f00, 0x34, 0x3428,
            0x16, 0x317c, 0x0f00, 0x34, 0x3628, 0x16, 0x4e72, 0x2700,
        ],
    );
    machine.run_scanline();
    assert_eq!(&machine.cpu.dar[..4], &[0x5500, 0x5500, 0x1500, 0x1500]);
    machine.run_scanline();
    assert_eq!(machine.memory.read_custom_reg(custom::POTGOR), 0x1500);
}

// FS-UAE disk.cpp DISK_update accounts for the time before select
// even with DF0 stopped. At the first HSYNC only the remaining part
// of the line has moved the disk. Measure both reset alignments.
#[test]
fn a1200_disk_register_strobes_split_the_motor_start_line() {
    for (access, residual) in [
        (&[0x33fc, 0x4000, 0xdf, 0xf024][..], [537, 793]), // DSKLEN
        (&[0x33fc, 0x4000, 0xdf, 0xf07e][..], [537, 793]), // DSKSYNC
        (&[0x3039, 0xdf, 0xf01a][..], [793, 1049]),        // DSKBYTR
    ] {
        for (start, ticks) in [0x100, 0x102].into_iter().zip(residual) {
            let mut words = alloc::vec![
                0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 0xff, 0xbf, 0xd100,
            ];
            words.extend_from_slice(access);
            words.extend_from_slice(&[
                0x13fc, 0x7f, 0xbf, 0xd100, 0x13fc, 0x77, 0xbf, 0xd100, 0x4e71, 0x4e72, 0x2700,
            ]);
            let mut machine = rom_machine(start, &words);
            machine.mount_boot_floppy(0, alloc::vec![0;901_120]);
            machine.run_scanline();
            let drive = &machine.floppy.drives[0];
            assert_eq!(
                (drive.mfm_pos, drive.bit_ticks),
                (27, ticks),
                "{access:x?} at {start:x}"
            );
        }
    }
}

// FS-UAE custom.cpp events_dmal_hsync reserves slots 9 and 11
// for two buffered words. A request in the second half of slot 9
// must wait even though the FIFO drains at the start of the slot.
#[test]
fn a1200_cpu_cannot_reuse_the_slot_of_a_drained_disk_word() {
    let transfer = |reading, late| {
        let opcode = if late { 0x4e75 } else { 0x3010 };
        let mut machine = rom_machine(0x102, &[opcode, 0x4e71, 0x4e72, 0x2700]);
        machine.memory.overlay = false;
        machine.cpu.dar[8] = 0x1000;
        machine.dispatch_register_write(custom::DMACON, 0x8210);
        if reading {
            prime_disk_dma(&mut machine);
        }
        let mut line = playfield::BitplaneLine::new();
        // A MOVE requests the slot mid-instruction. An RTS can start
        // in that same slot after the previous instruction drained it.
        let start = if late {
            // Match the alignment after a three-longword reset refill.
            machine.cpu_clock.origin = 1;
            machine.cpu_clock.phase = 1;
            machine.cpu.dar[15] = 0x2000;
            machine.memory.chip_ram_mut()[0x2000..0x2004]
                .copy_from_slice(&0x00f8_0104_u32.to_be_bytes());
            machine
                .split_bus()
                .1
                .advance_devices(&mut line, RESET_FETCH_CLOCKS, 0..19, [0, 1]);
            assert_eq!(machine.floppy.dskpt, if reading { 2 } else { 0 });
            19
        } else {
            18
        };
        let phase = machine.cpu_clock.phase;
        let (elapsed, _) = machine.run_cpu_step(
            &mut line,
            RESET_FETCH_CLOCKS + u64::from(start),
            CYCLES_PER_LINE - start,
        );
        elapsed * 2 + machine.cpu_clock.phase - phase
    };
    for late in [false, true] {
        assert_eq!(
            transfer(true, late),
            transfer(false, late) + 4,
            "late={late}"
        );
    }
}

// FS-UAE cia.cpp RethinkICRA. Timer B underflows at tick 340.
// ICRA asserts PORTS at tick 370. SWAP puts a dispatch just before
// that edge without changing the timer programming or the bus phase.
#[test]
fn a1200_cia_request_waits_for_the_second_half_of_the_base_clock() {
    for (op, expected) in [
        (0x4e71, [(367, false), (370, true)]),
        (0x4843, [(369, false), (372, true)]),
    ] {
        let mut words = alloc::vec![
            0x4239, 0xbf, 0xe001, 0x13fc, 3, 0xbf, 0xe201, 0x13fc, 0x82, 0xbf, 0xed01, 0x13fc, 2,
            0xbf, 0xe601, 0x13fc, 0, 0xbf, 0xe701, 0x13fc, 0x19, 0xbf, 0xef01,
        ];
        words.extend(core::iter::repeat_n(0x4e71, 56));
        words.push(op);
        words.extend(core::iter::repeat_n(0x4e71, 15));
        words.extend_from_slice(&[0x4e72, 0x2700]);
        let mut machine = rom_machine(0x100, &words);
        let mut samples = alloc::vec::Vec::new();
        machine.run_scanline_observed(&mut |m, t| {
            samples.push((
                t * 2 + 7 - u64::from(m.cpu_clock.phase),
                m.chipset.intreq & custom::INT_PORTS != 0,
            ));
        });
        assert_eq!(&samples[63..65], &expected);
    }
}

#[test]
fn a1200_absolute_and_synchronizes_with_the_cia_before_bset() {
    chip_program(
        &[
            0x21fc, 0x7002, 0xc039, 0x1000, 0x21fc, 0x00bf, 0xe001, 0x1004, 0x21fc, 0x1940, 0x0004,
            0x1008, 0x21fc, 0x08f9, 0x0001, 0x100c, 0x21fc, 0x00bf, 0xe001, 0x1010, 0x21fc, 0x4e71,
            0x4e75, 0x1014, 0x41f8, 0x1000, 0x43f8, 0x2000, 0x49f8, 0x3000, 0x4ea8, 0x0000, 0x4e71,
        ],
        [
            [
                33, 40, 14, 16, 16, 16, 16, 16, 3, 3, 3, 27, 8, 43, 17, 82, 0, 15, 1,
            ],
            [
                31, 40, 18, 16, 16, 16, 16, 16, 3, 4, 4, 25, 8, 39, 17, 82, 0, 13, 3,
            ],
        ],
    );
}

// FS-UAE 3.2.35 AUDxPER and audio_dmal. A 68020 data strobe can
// precede the next Paula byte edge by a quarter of a colour clock.
// The second half of the transfer then crosses the reload.
#[test]
fn a1200_audio_period_reload_observes_the_write_before_hsync() {
    for (counter, at_hsync, next_slot) in [(2, 338, 337), (3, 335, 334), (4, 1, 335)] {
        let mut m = Emulator::new(MemoryConfig::a1200());
        m.memory.overlay = false;
        m.cpu.pc = 0x100;
        m.cpu.cacr = m68k::CACR_EI;
        m.memory.instruction_cache.tags[..4].copy_from_slice(&[0x101, 0x105, 0x109, 0x10d]);
        m.memory.chip_ram_mut()[0x100..0x104].copy_from_slice(&[0x39, 0x41, 0, 6]); // MOVE.W D1,(6,A4)
        m.cpu.dar[1] = 335;
        m.cpu.dar[12] = 0x00df_f0a0;
        m.cpu_clock.origin = 1;
        m.cpu_clock.phase = 1;
        let ch = &mut m.audio.channels[0];
        ch.phase = crate::audio::AudioPhase::Playing(0);
        ch.period = 339;
        ch.period_counter = counter;
        ch.high_byte = true;
        ch.dma_enabled = true;
        let mut line = playfield::BitplaneLine::new();
        let (elapsed, _) = m.run_cpu_step(&mut line, RESET_FETCH_CLOCKS + 448, 6);
        m.dispatch_guest_writes();
        assert_eq!(elapsed, 6);
        assert_eq!(m.audio.channels[0].period, 335);
        assert_eq!(
            m.audio.channels[0].period_counter, at_hsync,
            "counter={counter}"
        );
        m.split_bus().1.advance_devices(
            &mut line,
            RESET_FETCH_CLOCKS + u64::from(CYCLES_PER_LINE),
            CYCLES_PER_LINE..CYCLES_PER_LINE + 2,
            [0, 0],
        );
        assert_eq!(
            m.audio.channels[0].period_counter, next_slot,
            "counter={counter}"
        );
    }
}

fn prime_disk_dma(machine: &mut Emulator) {
    machine.mount_boot_floppy(0, alloc::vec![0;901_120]);
    let disk = &mut machine.floppy;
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
    assert!(disk.disk_slot(9) && disk.disk_slot(11));
}
