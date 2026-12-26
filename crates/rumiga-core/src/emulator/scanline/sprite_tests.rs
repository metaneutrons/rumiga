// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;
use crate::memory::MemoryConfig;

#[test]
fn sprite_priority_uses_the_opaque_playfield() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE | custom::DMA_BITPLANE;
    let vpos = m.video_standard().first_visible_line();
    m.chipset.vpos = vpos;
    let pf = &mut m.playfield;
    pf.write_window(crate::custom::DIWSTRT, (vpos << 8) | 0x81);
    pf.write_window(crate::custom::DIWSTOP, 0x2cc1);
    pf.ddfstrt = 0x30;
    pf.ddfstop = 0xd0;
    pf.bplcon0 = 0x4600;
    pf.bplcon2 = 0x41;
    pf.color_aga[2] = 0x0088_6666;
    pf.color_aga[25] = 0x00ff_ffff;
    pf.bplpt[2] = 0x100;
    m.memory.chip_ram_mut()[0x109] = 0x02;
    let mut line = playfield::BitplaneLine::new();
    line.dma = pf.dma_slots(&m.chipset);
    for h in 0..crate::events::LINE_CLOCKS {
        if let Some(plane) = line.dma.plane(h) {
            line.fetch(h, plane, pf, m.memory.chip_ram(), 0, |_| None);
        }
    }
    let sprite = &mut m.sprites.sprites[4];
    sprite.active = true;
    sprite.pos = 88;
    sprite.data_a[0] = 0xffff;
    m.render_line(vpos, &mut line);
    assert_eq!(
        &m.framebuffer()[197..201],
        &[0xffff, 0x8b2c, 0x8b2c, 0xffff]
    );
    m.playfield.bplcon2 = 0x43;
    m.render_line(vpos, &mut line);
    assert_eq!(m.framebuffer()[198], 0xffff);
}

// Preserve palette identity when multiple entries contain the same RGB.
// AGA bank and LOCT are sampled at the bus transfer, including at wrap.
#[test]
fn right_edge_tracks_palette_selection_across_suspend() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.playfield.right_edge[0..4].copy_from_slice(&[0, 32, 32, u16::MAX]);
    let mut m = m.suspend().resume();
    for (bplcon3, value) in [(0x2000, 0x123), (0x2200, 0x456)] {
        m.copper_writes.push(playfield::PaletteWrite {
            hpos: 0,
            index: 0,
            value,
            bplcon3,
        });
    }
    m.render_line(first + 1, &mut playfield::BitplaneLine::new());
    let rgb = playfield::rgb888_to_rgb565(0x0014_2536);
    assert_eq!(&m.framebuffer()[724..728], &[0, rgb, rgb, 0]);
    assert_eq!(m.playfield.color_aga[32], 0x0014_2536);
}

#[test]
fn aga_border_sprites_require_ecsena_and_brdrsprt_and_obey_blank() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE;
    let sprite = &mut m.sprites.sprites[0];
    sprite.active = true;
    sprite.pos = 46;
    sprite.data_a[0] = 0x8000;
    m.playfield.color_aga[0] = 0x0000_ff00;
    m.playfield.color_aga[17] = 0x00ff_0000;
    for (con0, con3, rgb) in [(0, 2, 0x07e0), (1, 0, 0x07e0), (1, 2, 0xf800), (1, 0x22, 0)] {
        m.playfield.bplcon0 = con0;
        m.playfield.bplcon3 = con3;
        m.render_line(first, &mut playfield::BitplaneLine::new());
        assert_eq!(m.framebuffer()[2], rgb);
    }
}

#[test]
fn aga_hires_sprites_resolve_pairs_at_each_output_pixel() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE;
    m.playfield.bplcon0 = 1;
    m.playfield.bplcon3 = 0x82;
    m.playfield.bplcon4 = 0x32;
    for i in [0, 1, 4] {
        let sprite = &mut m.sprites.sprites[i];
        sprite.active = true;
        sprite.pos = 46;
        sprite.ctl = 0x10;
        sprite.data_a[0] = [0x8000, 0xc000, 0, 0, 0xe000][i];
    }
    let colors = &mut m.playfield.color_aga;
    colors[49] = 0x00ff_0000;
    colors[33] = 0x0000_ff00;
    colors[57] = 0x0000_00ff;
    colors[37] = 0x00ff_ffff;
    colors[36] = 0x00ff_ff00;
    m.render_line(first, &mut playfield::BitplaneLine::new());
    assert_eq!(&m.framebuffer()[2..7], &[0, 0xf800, 0x07e0, 0x001f, 0]);
    m.sprites.sprites[1].ctl |= 0x80;
    m.render_line(first, &mut playfield::BitplaneLine::new());
    assert_eq!(&m.framebuffer()[2..7], &[0, 0xffff, 0xffe0, 0x001f, 0]);
}

// FS-UAE 3.2.35 custom.cpp decide_sprites. PAL, SPRxCTL at x=9,
// superhires sprite data downsampled into the hires output.
#[test]
fn sprite_counter_wrap_reaches_the_previous_right_border() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE;
    m.playfield.bplcon0 = 1;
    m.playfield.bplcon3 = 0xc2;
    m.playfield.color_aga[21] = 0x0022_2222;
    for (x, fine, mode, expected) in [
        (1, 0, 0, None),
        (2, 0, 0, Some(730)),
        (9, 0, 0, Some(744)),
        (9, 0x10, 0, None),
        (9, 0, 0x80, None),
        (9, 0, 0x8000, None),
        (10, 0, 0, None),
    ] {
        let sprite = &mut m.sprites.sprites[3];
        sprite.active = true;
        sprite.pos = x / 2;
        sprite.ctl = (x & 1) | fine;
        sprite.data_a[0] = 0x8000;
        m.playfield.fmode = mode;
        m.render_line(first, &mut playfield::BitplaneLine::new());
        let row = &m.framebuffer()[..DISPLAY_WIDTH];
        assert_eq!(row.iter().position(|&p| p != 0), expected);
        if let Some(i) = expected {
            assert_eq!(&row[i..i + 2], &[0x2104, 0]);
        }
    }
}

// FS-UAE 3.2.35 custom.cpp record_sprite_1 with sprite_buffer_res=1
// and sprres=2 keeps source bits 0,1,4,5,... within each fetched word.
#[test]
fn superhires_sprite_samples_pairs_in_the_hires_buffer() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE;
    m.playfield.bplcon0 = 1;
    m.playfield.bplcon3 = 0xc2;
    m.playfield.fmode = 15;
    m.playfield.color_aga[17] = 0x00ff_0000;
    m.playfield.color_aga[18] = 0x0000_00ff;
    let sprite = &mut m.sprites.sprites[0];
    sprite.active = true;
    sprite.pos = 77;
    sprite.data_a = [0x4444; 4];
    sprite.data_b = [0x8888; 4];
    m.render_line(first, &mut playfield::BitplaneLine::new());
    let row = m.framebuffer();
    assert_eq!(row[125], 0);
    for pair in row[126..158].as_chunks::<2>().0 {
        assert_eq!(pair, &[0x001f, 0xf800]);
    }
    assert_eq!(row[158], 0);
}
