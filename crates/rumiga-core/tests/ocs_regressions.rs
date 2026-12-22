// SPDX-License-Identifier: GPL-3.0-only
//! Synthetic A500 guests. See `WinUAE` ab97b12f, `custom.cpp`
//! (`SPRxPTL`, `coppercomp`, `COLOR_WRITE`) and `audio.cpp` (`update_volume`).

use rumiga_core::{custom, emulator::Emulator, memory::MemoryConfig, playfield::DISPLAY_WIDTH};

const LIST: u16 = 0x2000;

fn write_words(dest: &mut [u8], words: &[u16]) {
    for (out, word) in dest.as_chunks_mut::<2>().0.iter_mut().zip(words) {
        out.copy_from_slice(&word.to_be_bytes());
    }
}

fn machine(writes: &[(u16, u16)], list: &[u16]) -> Emulator {
    let mut rom = vec![0; 256 * 1024];
    // Reset SSP and PC. Execute only MOVE.W #value,$DFFxxx and BRA.S *.
    write_words(&mut rom, &[0x0004, 0x0000, 0x00fc, 0x0008]);
    let mut offset = 8;
    for &(register, value) in writes {
        write_words(
            &mut rom[offset..],
            &[0x33fc, value, 0x00df, 0xf000 + register],
        );
        offset += 8;
    }
    write_words(&mut rom[offset..], &[0x60fe]);
    let mut emu = Emulator::new(MemoryConfig::a500());
    emu.load_rom(&rom);
    write_words(&mut emu.memory.chip_ram_mut()[usize::from(LIST)..], list);
    emu
}

#[test]
fn vblank_preserves_inactive_copper_list() {
    let words = [
        0x0100, 0, 0x0180, 0x0fff, 0x0182, 0x0fff, 0x0184, 0x0123, 0x0186, 0x0456,
    ];
    let mut emu = machine(&[(custom::COP2LCL, LIST)], &words);
    let start = usize::from(LIST);
    let range = start..start + 2 * words.len();
    let before = emu.memory.chip_ram()[range.clone()].to_vec();
    emu.run_frame();
    assert_eq!(emu.copper.cop2lc, u32::from(LIST));
    assert_eq!(emu.chipset.dmacon, 0);
    assert!(!emu.copper.enabled);
    assert_eq!(&emu.memory.chip_ram()[range], before);
}

#[test]
fn color_change_inside_a_visible_line_keeps_both_colors() {
    // Red background, WAIT for line 64 near the middle, blue, end.
    let list = [
        custom::COLOR00,
        0x0f00,
        0x4081,
        0xfffe,
        custom::COLOR00,
        0x000f,
        0xffff,
        0xfffe,
    ];
    let mut emu = machine(
        &[
            (custom::DIWSTRT, 0x2c81),
            (custom::DIWSTOP, 0x2cc1),
            (custom::COP1LCL, LIST),
            (custom::DMACON, 0x8280),
            (custom::COPJMP1, 0),
        ],
        &list,
    );
    emu.run_frame();
    let width = DISPLAY_WIDTH as usize;
    let top = usize::from(emu.video_standard().first_visible_line());
    let row = |v: usize| &emu.framebuffer()[(v - top) * width..(v - top + 1) * width];
    let red = 0xf800;
    let blue = 0x001f;
    assert!(row(63).contains(&red));
    assert!(row(65).contains(&blue));
    // This checks the transition, without assuming the exact pipeline delay.
    let split = row(64).iter().position(|&pixel| pixel == blue).unwrap();
    assert!(split > 0 && row(64)[..split].iter().all(|&pixel| pixel == red));
    assert!(row(64)[split..].iter().all(|&pixel| pixel == blue));
}

#[test]
fn sprite_pointer_write_does_not_enable_dma() {
    let mut emu = machine(&[(custom::SPR0PTL, LIST)], &[]);
    emu.run_frame();
    assert_eq!(emu.sprites.sprites[0].pt, u32::from(LIST));
    assert_eq!(emu.chipset.dmacon & custom::DMA_SPRITE, 0);
}

#[test]
fn guest_volume_write_reaches_paula() {
    let mut emu = machine(&[(custom::AUD0VOL, 32)], &[]);
    emu.run_frame();
    assert_eq!(emu.memory.read_custom_reg(custom::AUD0VOL), 32);
    assert_eq!(emu.audio.channels[0].volume, 32);
}

#[test]
fn volume_masks_seven_bits_before_saturating_each_channel() {
    let mut emu = machine(
        &[
            (custom::AUD0VOL, 0x80),
            (custom::AUD1VOL, 0x81),
            (custom::AUD2VOL, 0x40),
            (custom::AUD3VOL, 0x7f),
        ],
        &[],
    );
    emu.run_frame();
    assert_eq!(
        emu.audio.channels.each_ref().map(|ch| ch.volume),
        [0, 1, 64, 64]
    );
}

// Recreate the conditions that formerly caused unsolicited VBlank writes.
// Only the test fixture knows the addresses. The guest executes BRA.S *.
#[test]
fn vblank_leaves_guest_ram_and_copper_pointer_alone() {
    let mut config = MemoryConfig::a500();
    config.slow_ram_size = 512 * 1024;
    let mut emu = Emulator::new(config);
    let mut rom = vec![0; 256 * 1024];
    write_words(&mut rom, &[0x0004, 0x0000, 0x00fc, 0x0008, 0x60fe]);
    rom[0x100..0x108].copy_from_slice(b"graphics");
    emu.load_rom(&rom);
    let chip = emu.memory.chip_ram_mut();
    for (offset, value) in [
        (4, 0x1000_u32),
        (0x1114, 0x2000),
        (0x117a, 0x3000),
        (0x300a, 0x00fc_0100),
        (0x3026, 0x4000),
    ] {
        chip[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    emu.memory.slow_ram[0x4730] = 1;
    let original_chip = emu.memory.chip_ram().to_vec();
    let original_slow = emu.memory.slow_ram_bytes().to_vec();
    emu.total_cycles = 5_000_000;
    emu.chipset.vpos = emu.video_standard().last_line();
    emu.run_scanline();
    assert!(emu.is_frame_ready());
    assert_eq!(emu.copper.cop1lc, 0);
    assert_eq!(emu.memory.chip_ram(), original_chip);
    assert_eq!(emu.memory.slow_ram_bytes(), original_slow);
}

#[test]
fn scanline_modulos_alternate_only_across_enabled_planes() {
    let pointers = |odd, even| {
        let mut emu = machine(
            &[
                (custom::DIWSTRT, 0x2c81),
                (custom::DIWSTOP, 0x2cc1),
                (custom::DDFSTRT, 0x38),
                (custom::DDFSTOP, 0xd0),
                (custom::BPLCON0, 0x3200),
                (custom::BPL1MOD, odd),
                (custom::BPL2MOD, even),
                (custom::DMACON, 0x8300),
            ],
            &[],
        );
        // DIWSTRT opens at line 44. Lines 0..43 cannot alter the pointers.
        for _ in 0..44 {
            emu.run_scanline();
        }
        assert_eq!(emu.chipset.vpos, 44);
        assert_eq!(emu.playfield.bplpt, [0; 8]);
        emu.run_scanline();
        emu.playfield.bplpt
    };
    let mut expected = pointers(0, 0);
    assert_eq!(expected, [40, 40, 40, 0, 0, 0, 0, 0]);
    expected[0] = expected[0].wrapping_add(2);
    expected[1] = expected[1].wrapping_sub(4);
    expected[2] = expected[2].wrapping_add(2);
    assert_eq!(pointers(2, 0xfffc), expected);
}

// FS-UAE 3.2.35 A500/512K cycle-exact PAL. Trace dispatches 0..262153
// show constant instruction costs across line boundaries. See also
// src/custom.cpp (maxhpos_short), 227 color clocks per PAL line.
#[test]
fn pal_scanlines_charge_instruction_overrun_exactly_once() {
    // Keep instruction fetches in ROM, outside the chip RAM refresh slots.
    let mut machine = machine(&[], &[]);
    // Each BRA.S * takes ten clocks. The next line has six clocks
    // prepaid by the 46th branch.
    machine.run_scanline();
    assert_eq!(machine.total_cycles, 454);
    let mut resumed = Emulator::restore(machine.suspend().snapshot()).unwrap();
    let mut first = None;
    let mut count = 0_u64;
    resumed.run_frame_observed(|e, clocks| {
        first.get_or_insert((clocks, e.chipset.hpos));
        assert_eq!(clocks, 460 + count * 10);
        count += 1;
    });
    assert_eq!(first, Some((460, 3)));
    assert_eq!(resumed.total_cycles, 313 * 454);
    assert_eq!(count, (313_u64 * 454).div_ceil(10) - 46);
}

// FS-UAE 3.2.35 src/custom.cpp: VPOSW, lof_store after reset,
// maxvpos + lof_store at wrap, and BPLCON0 bit 2 at vertical sync.
// The reference switches from 141648 to 142102 clocks per PAL field.
#[test]
fn pal_field_length_follows_vposw_and_lace() {
    let mut emu = machine(&[(custom::VPOSW, 0x8000)], &[]);
    assert_eq!(emu.chipset.vposr(), 0);
    emu.run_frame();
    assert_eq!(emu.chipset.vpos, 0);
    assert_eq!(emu.total_cycles, 313 * 454);
    assert_eq!(emu.chipset.vposr(), 0x8000);
    emu.dispatch_register_write(custom::VPOSW, 0);
    emu.run_frame();
    assert_eq!(emu.total_cycles, (313 + 312) * 454);

    let mut lace = machine(&[(custom::BPLCON0, 4)], &[]);
    lace.run_frame();
    assert_eq!(lace.chipset.vposr(), 0x8000);
    assert_eq!(lace.total_cycles, 312 * 454);
    for _ in 0..312 {
        lace.run_scanline();
    }
    assert_eq!(lace.chipset.vpos, 312);
    let mut resumed = Emulator::restore(lace.suspend().snapshot()).unwrap();
    resumed.run_scanline();
    assert_eq!(resumed.chipset.vposr(), 0);
    assert_eq!(resumed.chipset.vpos, 0);
    assert_eq!(resumed.total_cycles, (312 + 313) * 454);
}

// FS-UAE 3.2.35 src/custom.cpp test_copper_dangerous. An illegal
// MOVE stops the list, even if higher bits alias the register offset.
#[test]
fn forbidden_copper_move_cannot_enable_interlace_later_in_the_list() {
    for (control, address, allowed) in [
        (0, 0x0200, false),
        (0, 0x007e, false),
        (0, 0x0080, true),
        (2, 0x003e, false),
        (2, 0x0040, true),
    ] {
        let mut emu = machine(
            &[
                (custom::VPOSW, 0x8000),
                (custom::COPCON, control),
                (custom::COP1LCL, LIST),
                (custom::DMACON, 0x8280),
                (custom::COPJMP1, 0),
            ],
            &[address, 1, custom::BPLCON0, 4, 0xffff, 0xfffe],
        );
        emu.run_frame();
        assert_eq!(
            emu.playfield.bplcon0 & 4 != 0,
            allowed,
            "{control}/{address:#x}"
        );
        assert_eq!(emu.chipset.vposr() & 0x8000 != 0, !allowed);
        if !allowed {
            assert_eq!(emu.copper.pc, u32::from(LIST) + 4);
            emu.run_frame();
            assert_eq!(emu.total_cycles, 2 * 313 * 454);
        }
    }
}

// FS-UAE 3.2.35 include/custom.h VBLANK_ENDLINE_PAL/NTSC and
// drawing.cpp thisframe_y_adjust. DIW gates the picture inside that raster.
#[test]
fn vertical_window_does_not_move_the_framebuffer_origin() {
    use rumiga_core::video::VideoStandard;
    for (standard, first_line) in [(VideoStandard::Pal, 26), (VideoStandard::Ntsc, 21)] {
        for start in [5, 44] {
            let mut cfg = MemoryConfig::a500();
            cfg.video_standard = standard;
            let mut emu = Emulator::new(cfg);
            for (reg, value) in [
                (custom::DIWSTRT, start << 8 | 0x81),
                (custom::DIWSTOP, 0xf4c1),
                (custom::DDFSTRT, 0x38),
                (custom::DDFSTOP, 0xd0),
                (custom::BPLCON0, 0x1200),
                (custom::DMACON, 0x8300),
            ] {
                emu.memory.custom_regs[usize::from(reg / 2)] = value;
                emu.dispatch_register_write(reg, value);
            }
            emu.run_frame();
            let first = emu.first_video_scanline.unwrap();
            assert_eq!(first.vpos, start.max(first_line));
            assert_eq!(first.framebuffer_line, start.saturating_sub(first_line));
        }
    }
}

// FS-UAE 3.2.35 custom.cpp decide_line. Vertical blank hides the
// output, but the DIW/DDF comparators still schedule bitplane reads.
#[test]
fn hidden_scanlines_advance_bitplane_pointers_before_the_first_pixel() {
    let mut emu = machine(
        &[
            (custom::DIWSTRT, 0x0581),
            (custom::DIWSTOP, 0xf4c1),
            (custom::DDFSTRT, 0x38),
            (custom::DDFSTOP, 0xd0),
            (custom::BPLCON0, 0x1200),
            (custom::BPL1MOD, 2),
            (custom::DMACON, 0x8300),
        ],
        &[],
    );
    emu.run_frame();
    let first = emu.first_video_scanline.unwrap();
    assert_eq!((first.vpos, first.framebuffer_line), (26, 0));
    assert_eq!(first.bplpt[0], (26 - 5) * (40 + 2));
    assert_eq!(emu.playfield.bplpt[0], (244 - 5) * (40 + 2));
}
