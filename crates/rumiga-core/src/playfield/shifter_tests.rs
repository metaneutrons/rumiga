// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;
use crate::{emulator::Emulator, memory::MemoryConfig};

// FS-UAE 3.2.35 PAL, custom.cpp beginning_of_plane_block and do_delays.
// Synthetic single-bit markers at the source positions of the first
// mismatches. Feed real DMA slots, including the late Copper writes.
fn machine(config: MemoryConfig, bplcon0: u16) -> Emulator {
    let mut machine = Emulator::new(config);
    machine.chipset.dmacon = 0x300;
    machine.chipset.vpos = 44;
    let pf = &mut machine.playfield;
    pf.write_window(crate::custom::DIWSTRT, 0x2c81);
    pf.write_window(crate::custom::DIWSTOP, 0x2cc1);
    pf.ddfstrt = 0x38;
    pf.ddfstop = 0xd0;
    pf.bplcon0 = bplcon0;
    pf.color[1] = 0xfff;
    machine
}

fn render(
    machine: &mut Emulator,
    mut update: impl FnMut(u16, &mut PlayfieldState),
) -> [u16; DISPLAY_WIDTH as usize] {
    let pf = &mut machine.playfield;
    let mut line = BitplaneLine::new();
    line.dma = pf.dma_slots(&machine.chipset);
    for h in 0..crate::events::LINE_CLOCKS {
        update(h, pf);
        if let Some(plane) = line.dma.plane(h) {
            line.fetch(h, plane, pf, machine.memory.chip_ram(), 0, |_| None);
        }
    }
    let mut row = [0; DISPLAY_WIDTH as usize];
    pf.render_with_palette(&line, &mut row, &[], &[], machine.chipset.aga);
    row
}

#[test]
fn late_ddf_and_scroll_writes_leave_earlier_words_in_place() {
    let mut m = machine(MemoryConfig::a500(), 0x1000);
    m.memory.chip_ram_mut()[6] = 4;
    m.memory.chip_ram_mut()[24] = 0x80;
    let row = render(&mut m, |h, pf| match h {
        124 => pf.ddfstrt = 0x28,
        136 => pf.bplcon1 = 1,
        _ => {}
    });
    assert_eq!(row.iter().position(|&p| p != 0), Some(180));
    // Word 12 uses the original fetch sequence and the new odd delay.
    assert_eq!(&row[459..463], &[0, 0xffff, 0xffff, 0]);
}

#[test]
fn display_window_can_open_before_the_first_bitplane_load() {
    let mut m = machine(MemoryConfig::a1200(), 0x1000);
    m.playfield.ddfstrt = 0x40;
    m.memory.chip_ram_mut()[3] = 0x80;
    let row = render(&mut m, |_, _| {});
    assert_eq!(row.iter().position(|&p| p != 0), Some(154));
}

#[test]
fn odd_and_even_planes_scroll_independently_across_word_boundaries() {
    let mut pf = PlayfieldState::new();
    pf.write_window(crate::custom::DIWSTRT, 0x2c81);
    pf.write_window(crate::custom::DIWSTOP, 0x2cc1);
    pf.ddfstrt = 0x38;
    pf.ddfstop = 0xd0;
    pf.bplcon0 = 0x2000;
    pf.bplcon1 = 0x21;
    pf.color[1] = 0xf00;
    pf.color[2] = 0x00f;
    let mut ram = [0; 64];
    ram[1] = 1;
    let mut row = [0; DISPLAY_WIDTH as usize];
    pf.render_scanline(44, &ram, &mut row);
    assert_eq!(&row[105..111], &[0, 0xf800, 0xf800, 0x001f, 0x001f, 0]);
}

#[test]
fn dual_playfields_keep_their_own_colors_and_transparency() {
    // At x=74, PF1 has color 2 (BPL3) and PF2 has color 1 (BPL2).
    // Only PF2 remains at x=76. Both are transparent from x=78.
    let mut pf = PlayfieldState::new();
    pf.write_window(crate::custom::DIWSTRT, 0x2c81);
    pf.write_window(crate::custom::DIWSTOP, 0x2cc1);
    pf.ddfstrt = 0x38;
    pf.ddfstop = 0xd0;
    pf.bplcon0 = 0x4400;
    pf.color[2] = 0xf00;
    pf.color[9] = 0x00f;
    let mut ram = [0; 256];
    ram[64] = 0xc0;
    ram[128] = 0x80;
    for (priority, first) in [(0, 0xf800), (0x40, 0x001f)] {
        pf.bplcon2 = priority;
        pf.bplpt = [0, 64, 128, 192, 0, 0, 0, 0];
        let mut row = [0; DISPLAY_WIDTH as usize];
        pf.render_scanline(44, &ram, &mut row);
        assert_eq!(&row[74..80], &[first, first, 0x001f, 0x001f, 0, 0]);
    }
}

#[test]
fn aga_wide_fetch_uses_scroll_high_bits_and_pf2_bank() {
    let mut m = machine(MemoryConfig::a1200(), 0x2400);
    let pf = &mut m.playfield;
    pf.ddfstop = 0xb8;
    pf.bplcon1 = 0x8000;
    pf.bplcon3 = 4 << 10;
    pf.fmode = 3;
    pf.color_aga[17] = 0x0000_ff00;
    pf.bplpt[1] = 128;
    m.memory.chip_ram_mut()[128] = 0x80;
    m.memory.chip_ram_mut()[130] = 0x80;
    let row = render(&mut m, |_, _| {});
    // 32 lores pixels of delay, then 16 between successive words.
    assert_eq!(row.iter().position(|&p| p != 0), Some(138));
    assert_eq!(&row[169..173], &[0, 0x07e0, 0x07e0, 0]);
}

// FS-UAE 3.2.35 custom_wput_1, BPLxPTH/BPLxPTL and fetch.
// In 64-bit AGA mode the top two index bits come from separate addresses.
#[test]
fn eight_plane_dma_reads_both_aga_pointer_pairs() {
    let mut machine = machine(MemoryConfig::a1200(), 0x0211);
    for (offset, value) in [(0xf8, 1), (0xfa, 0x101), (0xfc, 2), (0xfe, 0x201)] {
        machine.dispatch_register_write(offset, value);
    }
    machine.memory.chip_ram_mut()[0x10100] = 0xa0;
    machine.memory.chip_ram_mut()[0x20200] = 0x60;
    assert_eq!(&machine.playfield.bplpt[6..], &[0x10100, 0x20200]);
    let pf = &mut machine.playfield;
    pf.ddfstop = 0xb8;
    pf.fmode = 3;
    pf.color_aga[64] = 0x00ff_0000;
    pf.color_aga[128] = 0x0000_00ff;
    pf.color_aga[192] = 0x0000_ff00;
    let row = render(&mut machine, |_, _| {});
    assert_eq!(
        &row[74..80],
        &[0xf800, 0xf800, 0x001f, 0x001f, 0x07e0, 0x07e0]
    );
}

#[test]
fn ocs_ignores_aga_pointers_and_high_scroll_bits() {
    let mut m = machine(MemoryConfig::a500(), 0x9000);
    m.dispatch_register_write(crate::custom::BPL7PTL, 0x100);
    m.dispatch_register_write(crate::custom::BPL8PTL, 0x200);
    assert_eq!(&m.playfield.bplpt[6..], &[0, 0]);
    m.playfield.bplcon1 = 0xff00;
    m.memory.chip_ram_mut()[2] = 0x80;
    let row = render(&mut m, |_, _| {});
    assert_eq!(&row[73..76], &[0, 0xffff, 0]);
}

#[test]
fn scroll_matches_the_beam_phase_after_the_fetch() {
    let mut m = machine(MemoryConfig::a500(), 0x1000);
    m.playfield.ddfstrt = 0x3c;
    m.playfield.bplcon1 = 2;
    m.memory.chip_ram_mut()[0] = 0x80;
    // At h=68 the lores counter is 136, already past phase 2.
    // The next match is 146, displayed at 147 after DIW_DDF_OFFSET.
    let row = render(&mut m, |_, _| {});
    assert_eq!(row.iter().position(|&p| p != 0), Some(110));
}

// FS-UAE drawing.cpp gen_pfield_tables and render_sprites. A single
// playfield uses PF2P even when only the first plane has a set bit.
#[test]
fn sprite_priority_uses_raw_planes_before_palette_mapping() {
    let mut pf = PlayfieldState::new();
    pf.bplcon2 = (2 << 3) | 1;
    assert!(pf.mixer().sprite_visible(0, 3, false));
    assert!(pf.mixer().sprite_visible(1, 1, false));
    assert!(!pf.mixer().sprite_visible(1, 2, false));

    assert!(!pf.mixer().sprite_visible(1, 1, true));
    assert!(pf.mixer().sprite_visible(2, 1, true));
    assert!(!pf.mixer().sprite_visible(3, 1, true));
    pf.bplcon2 |= 0x40;
    assert!(pf.mixer().sprite_visible(3, 1, true));
    assert!(!pf.mixer().sprite_visible(1, 1, true));
}

// FS-UAE 3.2.35 PAL custom.cpp decide_diw and finish_decisions.
// The counter reaches 455. A stop at 465 is never seen, so the latch
// stays open for the next row, including its prefetched left margin.
#[test]
fn unreachable_diw_stop_keeps_the_window_open_across_lines() {
    let mut m = machine(MemoryConfig::a500(), 0x1000);
    m.playfield.ddfstrt = 0x28;
    m.playfield.write_window(crate::custom::DIWSTOP, 0x2cd1);
    m.memory.chip_ram_mut()[3] = 4;
    let first = render(&mut m, |_, _| {});
    assert_eq!(first[68], 0);
    let mut m = m.suspend().resume();
    m.playfield.bplpt[0] = 0;
    let second = render(&mut m, |_, _| {});
    assert_eq!(&second[67..71], &[0, 0xffff, 0xffff, 0]);
    m.playfield.write_window(crate::custom::DIWSTOP, 0x2cc7);
    m.playfield.bplpt[0] = 0;
    assert_eq!(render(&mut m, |_, _| {})[68], 0xffff);
    m.playfield.bplpt[0] = 0;
    assert_eq!(render(&mut m, |_, _| {})[68], 0);
}

// FS-UAE 3.2.35 PAL custom.cpp decide_diw, HARD_DDF_LIMITS_DISABLED.
// In superhires the end of the line itself closes the window.
#[test]
fn superhires_resets_the_window_even_when_diw_stop_is_unreachable() {
    let mut m = machine(MemoryConfig::a1200(), 0x1040);
    let pf = &mut m.playfield;
    pf.write_window(crate::custom::DIWSTRT, 0x2c71);
    pf.write_window(crate::custom::DIWSTOP, 0x2cd1);
    assert_eq!(pf.window_edges(227, true), (113, 465, false));
    pf.horizontal_window(227, true);
    assert_eq!(pf.window_edges(227, true), (113, 465, false));
    pf.horizontal_window(227, true);
}

// HRM chapter 3, Extra Half Brite. AGA fine positions and palette
// banks below follow Lisa 391227-01 section 2.1. Wide fetch selection
// follows WinUAE 07491870 custom.cpp fetch32_bpl.
#[test]
fn audit_halfbrite() {
    let mut m = machine(MemoryConfig::a500(), 0x6200);
    m.playfield.bplpt = [0, 64, 64, 64, 64, 0, 0, 0];
    m.memory.chip_ram_mut()[..48].fill(0xff);
    let row = render(&mut m, |_, _| {});
    // OCS Denise, 12-bit white $fff -> $777 when BPL6 is set.
    assert_eq!(row[200], amiga_to_rgb565(0x777));
}

#[test]
fn audit_lores_hires_scroll() {
    let x = |scroll| {
        let mut m = machine(MemoryConfig::a1200(), 0x1200);
        m.playfield.bplcon1 = scroll;
        m.memory.chip_ram_mut()[0] = 0x80;
        render(&mut m, |_, _| {})
            .iter()
            .position(|&p| p != 0)
            .unwrap()
    };
    assert_eq!(x(1), x(0) + 2);
    assert_eq!(x(0x200), x(0) + 1);
}

#[test]
fn audit_fetch32() {
    let fetch = |mode| {
        let mut m = machine(MemoryConfig::a1200(), 0x1200);
        m.playfield.fmode = mode;
        m.memory.chip_ram_mut()[..4].copy_from_slice(&[0, 1, 0, 2]);
        let pf = &mut m.playfield;
        let mut line = BitplaneLine::new();
        line.dma = pf.dma_slots(&m.chipset);
        let h = (0..227).find(|&h| line.dma.plane(h) == Some(0)).unwrap();
        line.fetch(h, 0, pf, m.memory.chip_ram(), 0, |_| None);
        [line.words[0][0], line.words[1][0]]
    };
    assert_eq!(fetch(1), [1, 2]);
    assert_eq!(fetch(2), [1, 1]);
}

#[test]
fn audit_diw_hires_start() {
    let x = |hi| {
        let mut m = machine(MemoryConfig::a1200(), 0x1200);
        m.playfield.write_window(crate::custom::DIWHIGH, hi);
        m.memory.chip_ram_mut()[..48].fill(0xff);
        render(&mut m, |_, _| {})
            .iter()
            .position(|&p| p != 0)
            .unwrap()
    };
    assert_eq!(x(0x2100), 74);
    assert_eq!(x(0x2110), 75);
}

#[test]
fn audit_static_mixer() {
    let mut pf = PlayfieldState::new();
    for priority in 0..=4 {
        pf.bplcon2 = priority << 3;
        for pair in 0..=3 {
            assert_eq!(
                pf.mixer().sprite_visible(1, pair, false),
                u16::from(pair) < priority
            );
            assert!(pf.mixer().sprite_visible(0, pair, false));
        }
    }
    pf.bplcon2 = 0x40;
    pf.bplcon3 = 4 << 10;
    pf.bplcon4 = 0x0811;
    pf.color_aga[(16 + 1) ^ 8] = 0x00ff_0000;
    pf.color_aga[1 ^ 8] = 0x0000_ff00;
    let rgb = |bits| pf.source_rgb(pf.mixer().playfield_source(bits, true, true), pf.bplcon4);
    assert_eq!(rgb(3), Some(0xf800));
    assert_eq!(rgb(1), Some(0x07e0));
}

#[test]
fn audit_high_low_color() {
    let mut pf = PlayfieldState::new();
    for (bplcon3, value, rgb) in [(0xe000, 0x123, 0x112233), (0xe200, 0x456, 0x142536)] {
        pf.apply_palette_write(PaletteWrite {
            hpos: 0,
            index: 31,
            value,
            bplcon3,
        });
        assert_eq!(pf.color_aga[255], rgb);
        assert_eq!(pf.color_aga[31], 0);
    }
}
