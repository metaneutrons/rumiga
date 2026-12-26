// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! PAL regression cases from the video audit. Sources are the Amiga
//! Hardware Reference Manual, chapters 6 and 7 (DMA slots and PF2PRI),
//! and Lisa 391227-01 section 2.1 (BPLCON2/3/4, `COLORxx`).
//! `WinUAE` 07491870 `custom.cpp COLOR_READ`, `drawing.cpp expand_drga_*`.

use super::{
    palette::{program, write_words},
    *,
};
use crate::memory::MemoryConfig;

// Both playfields are opaque throughout. Probe on opposite sides of
// the slot 128 write, independently of the precise output delay.
fn dual_line_with_move(priority: u16, reg: u16, value: u16) -> [u16; 2] {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.vpos = first;
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_BITPLANE;
    let pf = &mut m.playfield;
    pf.write_window(crate::custom::DIWSTRT, (first << 8) | 0x81);
    pf.write_window(crate::custom::DIWSTOP, 0x2cc1);
    pf.ddfstrt = 0x30;
    pf.ddfstop = 0xd0;
    pf.bplcon0 = 0x2600;
    pf.bplcon2 = priority;
    pf.bplpt[0] = 0x100;
    pf.bplpt[1] = 0x100;
    pf.color_aga[1] = 0x00ff_0000;
    pf.color_aga[9] = 0x0000_ff00;
    m.memory.chip_ram_mut()[0x100..0x140].fill(0xff);
    let mut line = playfield::BitplaneLine::new();
    line.dma = pf.dma_slots(&m.chipset);
    let mut bus = m.split_bus().1;
    bus.advance_dma(&mut line, 0, 256, true);
    bus.write_at_slot(&mut line, 128, reg, value);
    bus.advance_dma(&mut line, 256, CYCLES_PER_LINE, true);
    m.render_line(first, &mut line);
    [m.framebuffer()[200], m.framebuffer()[500]]
}

#[test]
fn audit_pf2_priority_changes_only_after_the_move() {
    assert_eq!(dual_line_with_move(0, custom::BPLCON2, 0), [0xf800, 0xf800]);
    assert_eq!(
        dual_line_with_move(0, custom::BPLCON2, 0x40),
        [0xf800, 0x07e0]
    );
}

#[test]
fn audit_bitplane_xor_changes_only_after_the_move() {
    assert_eq!(
        dual_line_with_move(0, custom::BPLCON4, 0x11),
        [0xf800, 0xf800]
    );
    assert_eq!(
        dual_line_with_move(0, custom::BPLCON4, 0x0811),
        [0xf800, 0x07e0]
    );
}

#[test]
fn pf2_offset_changes_on_the_visible_playfield_only() {
    // PF2 initially selects COLOR09. PF2OF=0 maps it to COLOR01.
    assert_eq!(
        dual_line_with_move(0x40, custom::BPLCON3, 0),
        [0x07e0, 0xf800]
    );
    assert_eq!(dual_line_with_move(0, custom::BPLCON3, 0), [0xf800, 0xf800]);
}

#[test]
fn sprite_bank_switches_within_one_sprite_before_border_blanking() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.vpos = first;
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE;
    m.playfield.bplcon0 = 1;
    m.playfield.bplcon3 = 2;
    m.playfield.color_aga[17] = 0x00ff_0000;
    m.playfield.color_aga[33] = 0x0000_ff00;
    let sprite = &mut m.sprites.sprites[0];
    sprite.active = true;
    sprite.pos = 126;
    sprite.data_a[0] = 0xffff;
    let mut line = playfield::BitplaneLine::new();
    let mut bus = m.split_bus().1;
    bus.write_at_slot(&mut line, 128, custom::BPLCON4, 0x21);
    bus.write_at_slot(&mut line, 130, custom::BPLCON3, 0x22);
    m.render_line(first, &mut line);
    let row = m.framebuffer();
    // Hires x = slot * 4 - 184. Both writes occur inside the sprite.
    assert_eq!(&row[327..329], &[0xf800, 0x07e0]);
    assert_eq!(&row[335..337], &[0x07e0, 0]);
}

#[test]
fn audit_sprite_reads_before_a_spilled_aga_write() {
    let mut e = Emulator::new(MemoryConfig::a1200());
    e.chipset.vpos = 43;
    e.chipset.dmacon =
        custom::DMA_MASTER | custom::DMA_SPRITE | custom::DMA_BLITTER | custom::DMA_BLITPRI;
    e.sprites.sprites[0].active = true;
    e.sprites.sprites[0].pt = 0x104;
    e.memory.chip_ram_mut()[0x104..0x108].copy_from_slice(&[0, 3, 0, 4]);
    let mut previous = playfield::BitplaneLine::new();
    let mut bus = e.split_bus().1;
    let start = CYCLES_PER_LINE;
    bus.advance_dma(&mut previous, start, start + 140, true);
    bus.blitter.bltcon0 = 0x01ff;
    bus.blitter.bltdpt = 0x104;
    bus.blitter.start_legacy_size_blit(0x41);
    bus.advance_dma(&mut previous, start + 140, start * 2, true);
    assert_eq!(
        bus.blitter.word_before_write(0x104, u64::from(start + 48)),
        Some(3)
    );
    e.total_cycles = u64::from(start);
    e.cpu_lead = start;
    e.chipset.advance_scanline();
    e.run_cpu_budget(
        &mut |_, _| unreachable!(),
        &mut playfield::BitplaneLine::new(),
    );
    let s = &e.sprites.sprites[0];
    assert_eq!(s.pt, 0x108);
    assert_eq!([s.data_a[0], s.data_b[0]], [3, 4]);
}

#[test]
fn audit_ocs_ignores_aga_palette_banks() {
    let mut e = program(
        MemoryConfig::a500(),
        &[(custom::BPLCON3, 0x2000), (custom::COLOR00, 0xf00)],
    );
    e.run_scanline();
    assert_eq!(e.framebuffer()[500], 0xf800);
}

#[test]
fn audit_a500_sprite_dma_precedes_late_blitter_destination() {
    let mut m = Emulator::new(MemoryConfig::a500());
    let mut rom = alloc::vec![0; 256 * 1024];
    rom[..16].copy_from_slice(&[
        0, 4, 0, 0, 0, 0xfc, 0, 8, 0x20, 0x39, 0, 0xdf, 0xf0, 2, 0x60, 0xfe,
    ]);
    m.load_rom(&rom);
    m.chipset.vpos = 43;
    let sp = &mut m.sprites.sprites[0];
    sp.pos = 44 << 8;
    sp.ctl = 100 << 8;
    sp.pt = 0x1200;
    m.memory.chip_ram_mut()[0x1200..0x1204].copy_from_slice(&[0, 3, 0, 4]);
    m.dispatch_register_write(custom::DMACON, 0x8660);
    m.dispatch_register_write(custom::BLTCON0, 0x09f0);
    m.dispatch_register_write(custom::BLTDPTL, 0x1000);
    m.dispatch_register_write(custom::BLTSIZE, 8 << 6);
    m.run_scanline();
    assert!(m.cpu_lead >= CYCLES_PER_LINE);
    assert_eq!(m.sprites.sprites[0].pt, 0x1200);
    assert_eq!(
        m.blitter
            .word_before_write(0x1200, u64::from(CYCLES_PER_LINE * 2)),
        Some(3)
    );
    m.run_scanline();
    let s = &m.sprites.sprites[0];
    assert_eq!(s.pt, 0x1204);
    assert_eq!([s.data_a[0], s.data_b[0]], [3, 4]);
}

#[test]
fn audit_rdram_reads_the_selected_bank_on_the_cpu_bus() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let mut rom = alloc::vec![0; 512 * 1024];
    rom[4..8].copy_from_slice(&0x00f8_0100_u32.to_be_bytes());
    // Store $123 in bank 0, $456 in bank 1, select bank 0, read COLOR00.
    write_words(
        &mut rom[0x100..],
        [
            0x397c,
            0x123,
            custom::COLOR00,
            0x397c,
            0x2000,
            custom::BPLCON3,
            0x397c,
            0x456,
            custom::COLOR00,
            0x397c,
            0,
            custom::BPLCON3,
            0x397c,
            0x100,
            custom::BPLCON2,
            0x302c, // MOVE.W COLOR00(A4),D0
            custom::COLOR00,
            0x122c, // MOVE.B COLOR00(A4),D1
            custom::COLOR00,
            0x142c, // MOVE.B COLOR00+1(A4),D2
            custom::COLOR00 + 1,
            0x262c, // MOVE.L COLOR00(A4),D3
            custom::COLOR00,
            0x4e72,
            0x2700,
        ],
    );
    m.load_rom(&rom);
    m.cpu.dar[12] = 0x00df_f000;
    m.run_scanline();
    assert!(m.cpu.is_stopped());
    assert_eq!(m.playfield.color_aga[0], 0x0011_2233);
    assert_eq!(m.playfield.color_aga[32], 0x0044_5566);
    assert_eq!(m.cpu.dar[0] & 0xffff, 0x0123);
    assert_eq!(m.cpu.dar[1] & 0xff, 0x01);
    assert_eq!(m.cpu.dar[2] & 0xff, 0x23);
    assert_eq!(m.cpu.dar[3], 0x0123_0000);
}

#[test]
fn audit_copper_wait_keeps_the_earlier_playfield_priority() {
    let run = |new_priority| {
        let mut m = program(MemoryConfig::a500(), &[]);
        for (reg, val) in [
            (custom::DIWSTRT, 0x1a81),
            (custom::DIWSTOP, 0x2cc1),
            (custom::DDFSTRT, 0x30),
            (custom::DDFSTOP, 0xd0),
            (custom::BPLCON0, 0x2600),
            (custom::BPL1PTL, 0x100),
            (custom::BPL2PTL, 0x100),
            (custom::COLOR01, 0xf00),
            (custom::COLOR00 + 18, 0x0f0),
        ] {
            m.memory.write_custom_reg(reg, val);
            m.dispatch_register_write(reg, val);
        }
        m.memory.chip_ram_mut()[0x100..0x140].fill(0xff);
        write_words(
            m.memory.chip_ram_mut(),
            [
                0x1a81,
                0xfffe,
                custom::BPLCON2,
                new_priority,
                0xffff,
                0xfffe,
            ],
        );
        m.dispatch_register_write(custom::DMACON, 0x8380);
        m.dispatch_register_write(custom::COPJMP1, 0);
        m.run_scanline();
        assert_eq!(m.playfield.bplcon2, new_priority);
        [m.framebuffer()[200], m.framebuffer()[500]]
    };
    assert_eq!(run(0), [0xf800, 0xf800]);
    assert_eq!(run(0x40), [0xf800, 0x07e0]);
}

#[test]
fn audit_pending_color_source_affects_digest_and_next_row() {
    let mut m = Emulator::new(MemoryConfig::a500());
    let first = m.video_standard().first_visible_line();
    let digest = m.state_digest();
    m.playfield.right_edge[12] = 1;
    let other = m.state_digest();
    let render = |mut e: Emulator| {
        e.copper_writes.push(playfield::PaletteWrite {
            hpos: 2,
            index: 1,
            value: 0xf00,
            bplcon3: 0,
        });
        e.render_line(first + 1, &mut playfield::BitplaneLine::new());
        e.framebuffer()[736]
    };
    assert_eq!(render(Emulator::new(MemoryConfig::a500())), 0);
    assert_eq!(render(m), 0xf800);
    assert_ne!(digest, other);
}
