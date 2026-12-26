// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Rules from `WinUAE` 07491870 drawing.cpp (`expand_colmask`,
//! `denise_collide_sprites`). `scripts/winuae/collisions.py` compares the
//! same behavior against a running `WinUAE`.

use super::palette::write_words;
use super::*;
use crate::memory::MemoryConfig;

// Lores position of the first sprite pixel in the output raster.
const X: u16 = 201;

fn scene(config: MemoryConfig, con0: u16, planes: [u16; 2]) -> (Emulator, playfield::BitplaneLine) {
    let mut m = Emulator::new(config);
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE | custom::DMA_BITPLANE;
    let vpos = m.video_standard().first_visible_line();
    m.chipset.vpos = vpos;
    let hires = con0 & 0x8000 != 0;
    let pf = &mut m.playfield;
    pf.write_window(crate::custom::DIWSTRT, (vpos << 8) | 0x81);
    pf.write_window(crate::custom::DIWSTOP, 0x2cc1);
    pf.ddfstrt = if hires { 0x3c } else { 0x38 };
    pf.ddfstop = if hires { 0xd4 } else { 0xd0 };
    pf.bplcon0 = con0;
    for (plane, word) in planes.into_iter().enumerate() {
        let start = 0x100 * (plane + 1);
        pf.bplpt[plane] = u32::try_from(start).unwrap();
        write_words(
            &mut m.memory.chip_ram_mut()[start..start + 0x80],
            [word; 0x40],
        );
    }
    let mut line = playfield::BitplaneLine::new();
    line.dma = pf.dma_slots(&m.chipset);
    for h in 0..crate::events::LINE_CLOCKS {
        if let Some(plane) = line.dma.plane(h) {
            line.fetch(h, plane, pf, m.memory.chip_ram(), 0, |_| None);
        }
    }
    (m, line)
}

fn show_sprite(m: &mut Emulator, index: usize) {
    let sprite = &mut m.sprites.sprites[index];
    sprite.active = true;
    sprite.pos = (X - 1) / 2;
    sprite.ctl = (X - 1) & 1;
    sprite.data_a[0] = 0x8000;
}

fn collide(config: MemoryConfig, con0: u16, planes: [u16; 2], sprites: &[usize], con: u16) -> u16 {
    let (mut m, mut line) = scene(config, con0, planes);
    for &index in sprites {
        show_sprite(&mut m, index);
    }
    m.playfield.collisions.write(custom::CLXCON, con);
    m.render_line(m.chipset.vpos, &mut line);
    let data = m.playfield.collisions.take();
    assert_eq!(m.playfield.collisions.take(), 0x8000, "a read clears");
    data
}

#[test]
fn each_sprite_pair_reports_its_own_bit_and_odd_sprites_need_ensp() {
    for config in [MemoryConfig::a500(), MemoryConfig::a1200()] {
        // The empty plane 2 never matches, which leaves the sprite bits alone.
        for (sprites, con, expected) in [
            ([0, 2], 0x0082, 0x8200),
            ([0, 4], 0x0082, 0x8400),
            ([0, 6], 0x0082, 0x8800),
            ([2, 4], 0x0082, 0x9000),
            ([2, 6], 0x0082, 0xa000),
            ([4, 6], 0x0082, 0xc000),
            ([0, 1], 0xf082, 0x8000),
            ([0, 3], 0x0082, 0x8000),
            ([0, 3], 0x2082, 0x8200),
            ([1, 2], 0x1082, 0x8200),
            ([5, 7], 0x4082, 0x8000),
            ([5, 7], 0xc082, 0xc000),
        ] {
            let data = collide(config.clone(), 0x1200, [0, 0], &sprites, con);
            assert_eq!(data, expected, "{sprites:?} {con:04x}");
        }
    }
}

#[test]
fn odd_planes_depend_on_even_planes_outside_dual_playfield() {
    for config in [MemoryConfig::a500(), MemoryConfig::a1200()] {
        // Plane 1 is set, plane 2 is clear.
        for (con0, con, expected) in [
            (0x2200, 0x00c1, 0x8045), // both match
            (0x2200, 0x00c3, 0x8000), // the even plane blocks the odd one
            (0x2600, 0x00c3, 0x8004), // independent playfields
            (0x2200, 0x00c0, 0x8040),
            (0x2200, 0x0000, 0x8045), // disabled planes always match
        ] {
            let data = collide(config.clone(), con0, [0xffff, 0], &[2], con);
            assert_eq!(data, expected, "{con0:04x} {con:04x}");
        }
    }
}

#[test]
fn denise_compares_sprites_with_the_first_hires_pixel_only() {
    // Every second hires pixel is set.
    let run = |config, word| collide(config, 0x9200, [word, 0], &[0], 0x0041);
    assert_eq!(run(MemoryConfig::a500(), 0x5555), 0x8021);
    assert_eq!(run(MemoryConfig::a500(), 0xaaaa), 0x8023);
    assert_eq!(run(MemoryConfig::a1200(), 0x5555), 0x8023);
}

#[test]
fn clxcon_clears_the_masks_for_planes_seven_and_eight() {
    let (mut m, mut line) = scene(MemoryConfig::a1200(), 0x1200, [0, 0]);
    for (offset, value, expected) in [
        (custom::CLXCON, 0, 0x8001),
        (custom::CLXCON2, 0x0041, 0x8000),
        (custom::CLXCON, 0, 0x8001),
    ] {
        m.dispatch_register_write(offset, value);
        line.collided = 0;
        m.render_line(m.chipset.vpos, &mut line);
        assert_eq!(m.playfield.collisions.take(), expected);
    }
}

#[test]
fn a_superhires_sprite_collides_with_every_sample() {
    // The third of four samples is not part of the hires picture.
    for data in [0x8000, 0x4000, 0x2000, 0x1000] {
        let (mut m, mut line) = scene(MemoryConfig::a1200(), 0x1200, [0, 0]);
        m.playfield.bplcon3 = 0xc0;
        for index in [0, 2] {
            show_sprite(&mut m, index);
            m.sprites.sprites[index].data_a[0] = data;
        }
        m.playfield.collisions.write(custom::CLXCON, 0x0082);
        m.render_line(m.chipset.vpos, &mut line);
        assert_eq!(m.playfield.collisions.take(), 0x8200, "{data:04x}");
    }
}

// PAL, both machines. The latch follows one colour clock behind the
// output that a COLOR write at the same slot would change.
#[test]
fn a_read_sees_the_line_up_to_the_beam_once() {
    for config in [MemoryConfig::a500(), MemoryConfig::a1200()] {
        let mut seen = None;
        for h in X / 2 - 3..X / 2 + 6 {
            let (mut m, mut line) = scene(config.clone(), 0x1200, [0, 0]);
            show_sprite(&mut m, 0);
            show_sprite(&mut m, 2);
            m.playfield.collisions.write(custom::CLXCON, 0x0082);
            m.split_bus().1.detect_collisions(&mut line, h - 1);
            let early = m.playfield.collisions.take();
            m.render_line(m.chipset.vpos, &mut line);
            let late = m.playfield.collisions.take();
            assert_eq!(early | late, 0x8200);
            assert_eq!(early & late, 0x8000, "each pixel counts once");
            if early == 0x8200 {
                seen.get_or_insert(h);
            }
        }
        assert_eq!(seen, Some(X / 2 + 2));
    }
}

#[test]
fn byte_and_word_reads_clear_the_latch_on_every_cpu() {
    let mut accelerated = MemoryConfig::a1200();
    accelerated.cpu_type = m68k::CpuType::M68030;
    for config in [MemoryConfig::a500(), MemoryConfig::a1200(), accelerated] {
        for byte in [false, true] {
            // MOVE.B or MOVE.W (14,A4),D0, then STOP #$2700.
            let mut m = Emulator::new(config.clone());
            let mut rom = alloc::vec![0; config.rom_size as usize];
            let pc = 0x0100_0000 - config.rom_size + 0x100;
            rom[4..8].copy_from_slice(&pc.to_be_bytes());
            let read = if byte { 0x102c } else { 0x302c };
            write_words(&mut rom[0x100..], [read, custom::CLXDAT, 0x4e72, 0x2700]);
            m.load_rom(&rom);
            m.cpu.dar[12] = 0x00df_f000;
            m.playfield.collisions.data = 0x4201;
            m.run_scanline();
            assert_eq!(m.cpu.dar[0], if byte { 0xc2 } else { 0xc201 });
            assert_eq!(m.playfield.collisions.data, 0);
        }
    }
}

// The mask in force at each pixel counts, not the one at the end of the line.
#[test]
fn a_mask_written_behind_the_sprite_leaves_its_collision_alone() {
    for (h, expected) in [(X / 2, 0x8000), (X / 2 + 1, 0x8200)] {
        let (mut m, mut line) = scene(MemoryConfig::a500(), 0x1200, [0, 0]);
        show_sprite(&mut m, 0);
        show_sprite(&mut m, 3);
        m.playfield.collisions.write(custom::CLXCON, 0x2082);
        m.split_bus()
            .1
            .write_at_slot(&mut line, h, custom::CLXCON, 0x0082);
        m.render_line(m.chipset.vpos, &mut line);
        assert_eq!(m.playfield.collisions.take(), expected, "slot {h}");
    }
}
