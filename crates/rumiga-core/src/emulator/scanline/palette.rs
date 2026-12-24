// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;
use crate::memory::{CpuClock, MemoryConfig};

pub(super) fn write_words(memory: &mut [u8], words: impl IntoIterator<Item = u16>) {
    for (bytes, word) in memory.as_chunks_mut::<2>().0.iter_mut().zip(words) {
        bytes.copy_from_slice(&word.to_be_bytes());
    }
}

pub(super) fn program(config: MemoryConfig, stores: &[(u16, u16)]) -> Emulator {
    let mut rom = alloc::vec![0; config.rom_size as usize];
    let pc = 0x0100_0000 - config.rom_size + 0x100;
    rom[4..8].copy_from_slice(&pc.to_be_bytes());
    // MOVE.W #value,(offset,A4) for each register, then STOP #$2700.
    let code = stores
        .iter()
        .flat_map(|&(offset, value)| [0x397c, value, offset]);
    write_words(&mut rom[0x100..], code.chain([0x4e72, 0x2700]));
    let mut machine = Emulator::new(config);
    machine.load_rom(&rom);
    machine.cpu.dar[12] = 0x00df_f000;
    machine.chipset.vpos = machine.video_standard().first_visible_line();
    machine
}

// FS-UAE 3.2.35 PAL, first COLOR00 writes in the two level replays.
// Execute the store from a synthetic ROM at the measured dispatch clock.
// Compare the entire row, including the border, and check persistence.
fn check_store(
    config: MemoryConfig,
    start: u32,
    clock: CpuClock,
    value: u16,
    x: usize,
    color: u16,
) {
    let mut machine = program(config, &[(custom::COLOR00, value)]);
    machine.cpu_lead = start;
    machine.cpu_clock = clock;
    machine.run_scanline();
    let line = &machine.framebuffer()[..DISPLAY_WIDTH];
    assert_eq!(line.iter().position(|&p| p != 0), Some(x));
    assert!(line[x..].iter().all(|&p| p == color));
    machine.run_scanline();
    assert!(
        machine.framebuffer()[DISPLAY_WIDTH..2 * DISPLAY_WIDTH]
            .iter()
            .all(|&p| p == color)
    );
}

#[test]
fn a500_cpu_color_starts_at_the_data_strobe() {
    check_store(
        MemoryConfig::a500(),
        92,
        CpuClock::default(),
        0x0444,
        20,
        0x4228,
    );
}

// FS-UAE 3.2.35 CPUEMU_13, custom_wget_1. CLR.W reads the
// write-only destination with the next opcode on the 68000 bus.
#[test]
fn ocs_clear_shows_the_prefetch_word_before_zero() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    let mut rom = alloc::vec![0; 256 * 1024];
    // CLR.W COLOR00, MOVE.L A1,-(A7), STOP #$2700.
    write_words(
        &mut rom,
        [4, 0, 0xfc, 8, 0x4279, 0xdf, 0xf180, 0x2f09, 0x4e72, 0x2700],
    );
    machine.load_rom(&rom);
    machine.chipset.vpos = machine.video_standard().first_visible_line();
    machine.cpu_lead = 370;
    machine.run_scanline();
    let line = &machine.framebuffer()[..DISPLAY_WIDTH];
    assert_eq!(line.iter().position(|&p| p != 0), Some(576));
    assert!(line[576..592].iter().all(|&p| p == 0xf813));
    assert!(line[592..].iter().all(|&p| p == 0));
    assert_eq!(machine.memory.read_custom_reg(custom::COLOR00), 0);
}

#[test]
fn ocs_palette_byte_read_repeats_the_low_lane_only_on_the_cpu_bus() {
    use m68k::AddressBus;
    for config in [MemoryConfig::a500(), MemoryConfig::a1200()] {
        let mut machine = Emulator::new(config);
        let mut line = playfield::BitplaneLine::new();
        machine.memory.data_bus = 0x1234;
        let mut bus = CpuBus::new(
            machine.split_bus().1,
            &mut line,
            RESET_FETCH_CLOCKS + 80,
            false,
        );
        let value = bus.read_byte(0xdf_f183);
        if machine.chipset.aga {
            assert!(
                machine.copper_writes.is_empty(),
                "AGA must not latch an OCS read"
            );
        } else {
            assert_eq!(value, 0xff);
            assert_eq!(machine.copper_writes.len(), 1);
            assert_eq!(machine.copper_writes[0].value, 0x3434);
            assert_eq!(machine.copper_writes[0].index, 1);
            assert_eq!(machine.memory.read_custom_reg(custom::COLOR00 + 2), 0x3434);
        }
    }
}

#[test]
fn a1200_cpu_color_starts_at_the_data_strobe() {
    // The preceding store overlaps six 020 ticks. The reported clock
    // rounds up from base clock 416 plus one half-clock.
    let clock = CpuClock {
        phase: 1,
        origin: 1,
        overlap: 6,
        data_overlap: true,
    };
    check_store(MemoryConfig::a1200(), 416, clock, 0x0111, 660, 0x1082);
}

// Sprite zero covers x=2..33, crossing the same CPU strobe as COLOR00.
// FS-UAE drawing.cpp do_color_changes resolves sprites with the palette
// in force on that span. Use a transparent playfield under the sprite.
#[test]
fn sprite_colors_change_on_the_same_clock_as_the_border() {
    let mut m = program(MemoryConfig::a500(), &[(custom::COLOR17, 0x000f)]);
    for (offset, value) in [
        (custom::DIWSTRT, 0x1a5c),
        (custom::DIWSTOP, 0x2cc1),
        (custom::DDFSTRT, 0x20),
        (custom::DDFSTOP, 0xd0),
        (custom::BPLCON0, 0x1000),
        (custom::BPL1PTL, 0x100),
    ] {
        m.memory.write_custom_reg(offset, value);
        m.dispatch_register_write(offset, value);
    }
    m.dispatch_register_write(custom::COLOR17, 0x0f00);
    m.dispatch_register_write(
        custom::DMACON,
        0x8000 | custom::DMA_MASTER | custom::DMA_SPRITE | custom::DMA_BITPLANE,
    );
    m.sprites.sprites[0].active = true;
    m.sprites.sprites[0].pos = playfield::DISPLAY_LEFT_HPOS / 2;
    m.memory.chip_ram_mut()[..2].fill(0xff);
    m.cpu_lead = 92;
    m.run_scanline();
    assert_eq!(&m.framebuffer()[..2], &[0; 2]);
    assert_eq!(&m.framebuffer()[2..20], &[0xf800; 18]);
    assert_eq!(&m.framebuffer()[20..34], &[0x001f; 14]);
    assert_eq!(m.framebuffer()[34], 0);
}

// FS-UAE custom.cpp COLOR_WRITE selects the AGA bank and LOCT at the
// strobe. Changing the bank later must not redirect either write.
#[test]
fn aga_palette_bank_and_low_nibbles_are_latched_at_the_store() {
    let mut m = program(
        MemoryConfig::a1200(),
        &[
            (custom::BPLCON3, 0x2000),
            (custom::COLOR00, 0x0123),
            (custom::BPLCON3, 0x2200),
            (custom::COLOR00, 0x0456),
            (custom::BPLCON3, 0),
        ],
    );
    m.run_scanline();
    assert_eq!(m.playfield.color_aga[32], 0x0014_2536);
    assert_eq!(m.playfield.color_aga[0], 0);
    assert!(m.framebuffer()[..DISPLAY_WIDTH].iter().all(|&p| p == 0));
}

// Both bus masters feed FS-UAE's record_color_change2 in slot order.
// Copper paints red, waits until after the CPU store, then paints blue.
#[test]
fn copper_moves_bracket_a_cpu_palette_store() {
    let mut m = program(MemoryConfig::a500(), &[(custom::COLOR00, 0x00f0)]);
    let list = [
        custom::COLOR00,
        0x0f00,
        0x1a81,
        0xfffe, // WAIT for line 26, slot 128
        custom::COLOR00,
        0x000f,
        0xffff,
        0xfffe,
    ];
    write_words(m.memory.chip_ram_mut(), list);
    m.dispatch_register_write(
        custom::DMACON,
        0x8000 | custom::DMA_MASTER | custom::DMA_COPPER,
    );
    m.dispatch_register_write(custom::COPJMP1, 0);
    m.cpu_lead = 92;
    m.run_scanline();
    let line = &m.framebuffer()[..DISPLAY_WIDTH];
    assert_eq!(&line[..20], &[0xf800; 20]);
    let blue = line.iter().position(|&p| p == 0x001f).unwrap();
    assert!(blue > 20);
    assert!(line[20..blue].iter().all(|&p| p == 0x07e0));
    assert!(line[blue..].iter().all(|&p| p == 0x001f));
    assert_eq!(m.chipset.read_register(custom::COLOR00), 0x000f);
}

#[test]
fn hidden_line_commits_cpu_palette_changes_before_visible_output() {
    let mut m = program(MemoryConfig::a500(), &[(custom::COLOR00, 0x0f00)]);
    m.chipset.vpos -= 1;
    m.cpu_lead = 92;
    m.run_scanline();
    assert_eq!(m.playfield.color[0], 0x0f00);
    assert_eq!(m.framebuffer()[0], 0);
    m.run_scanline();
    assert!(
        m.framebuffer()[..DISPLAY_WIDTH]
            .iter()
            .all(|&p| p == 0xf800)
    );
}

// FS-UAE 3.2.35 PAL custom.cpp record_color_change. At h=2 and h=6
// the previous row still has 22 and 6 visible hires pixels respectively.
#[test]
fn early_palette_strobes_finish_the_previous_row() {
    let mut m = Emulator::new(MemoryConfig::a500());
    let first = m.video_standard().first_visible_line();
    m.dispatch_register_write(custom::COLOR00, 0x0f20);
    m.render_line(first, &mut playfield::BitplaneLine::new());
    let mut m = m.suspend().resume();
    for (hpos, value) in [(2, 0xf10), (6, 0), (18, 0xf10)] {
        m.copper_writes.push(playfield::PaletteWrite {
            hpos,
            index: 0,
            value,
            bplcon3: 0,
        });
    }
    m.render_line(first + 1, &mut playfield::BitplaneLine::new());
    let pixels = m.framebuffer();
    assert!(pixels[..732].iter().all(|&p| p == 0xf900));
    assert!(pixels[732..748].iter().all(|&p| p == 0xf880));
    assert!(pixels[748..DISPLAY_WIDTH].iter().all(|&p| p == 0));
    assert_eq!(pixels[DISPLAY_WIDTH], 0xf880);
}

// AGA PAL, drawing.cpp render_sprites and gen_pfield_tables. At h=191
// sprite 4 (pair 2, COLOR25) overlaps a nonzero BPL3 bit in PF1.
// BPLCON2 gives PF2 priority, but PF2 is transparent here.
#[test]
fn sprite_priority_uses_the_opaque_playfield() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_SPRITE | custom::DMA_BITPLANE;
    let vpos = m.video_standard().first_visible_line();
    m.chipset.vpos = vpos;
    let pf = &mut m.playfield;
    pf.diwstrt = (vpos << 8) | 0x81;
    pf.diwstop = 0x2cc1;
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

// FS-UAE 3.2.35 A1200 PAL: BPLCON0_Denise records the CPU change
// from $4600 to $0200 at slot 189, x=572. A pending BPL3 bit maps
// to COLOR02 in dual playfield mode and COLOR04 in single mode.
#[test]
fn dual_playfield_mode_changes_at_the_display_strobe() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    let first = m.video_standard().first_visible_line();
    m.chipset.vpos = first;
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_BITPLANE;
    let pf = &mut m.playfield;
    pf.diwstrt = (first << 8) | 0x81;
    pf.diwstop = 0x2cc1;
    pf.ddfstrt = 0x30;
    pf.ddfstop = 0xd0;
    pf.bplcon0 = 0x4600;
    pf.bplcon1 = 3;
    pf.color_aga[2] = 0x0088_6666;
    pf.color_aga[4] = 0x00ff_0000;
    pf.bplpt[2] = 0x100;
    m.memory.chip_ram_mut()[0x100..0x130].fill(0xff);
    let mut line = playfield::BitplaneLine::new();
    line.dma = pf.dma_slots(&m.chipset);
    for h in 0..189 {
        if let Some(plane) = line.dma.plane(h) {
            line.fetch(h, plane, pf, m.memory.chip_ram(), 0, |_| None);
        }
    }
    m.split_bus()
        .1
        .write_at_slot(&mut line, 189, custom::BPLCON0, 0x0200);
    // Agnus still fetches BPL3 and BPL1 at 189 and 191. Denise
    // samples the new plane count at the block boundary in slot 192.
    m.split_bus()
        .1
        .advance_dma(&mut line, 189 * 2, CYCLES_PER_LINE, true);
    assert_eq!(m.playfield.bplpt[0], 36);
    assert_eq!(m.playfield.bplpt[2], 0x124);
    m.render_line(first, &mut line);
    assert_eq!(&m.framebuffer()[584..588], &[0xf800, 0xf800, 0, 0]);
    assert_eq!(
        &m.framebuffer()[570..574],
        &[0x8b2c, 0x8b2c, 0xf800, 0xf800]
    );
    assert_eq!(m.playfield.bplcon0, 0x0200);
}

// A500 PAL, FS-UAE 3.2.35 with decide_fetch(hpos) before Chip RAM
// writes. BPL4 reads the word in slot 73. A CPU clear in slot 80
// must not affect pixels that are still waiting in the shifter.
#[test]
fn chip_ram_clear_does_not_change_an_already_fetched_word() {
    let mut m = Emulator::new(MemoryConfig::a500());
    let first = m.video_standard().first_visible_line();
    m.chipset.vpos = first;
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_BITPLANE;
    let pf = &mut m.playfield;
    pf.diwstrt = (first << 8) | 0x81;
    pf.diwstop = 0x2cd1;
    pf.ddfstrt = 0x28;
    pf.ddfstop = 0xd8;
    pf.bplcon0 = 0x5000;
    pf.bplpt[3] = 0x100;
    pf.color[8] = 0x978;
    m.memory.chip_ram_mut()[0x108..0x10a].copy_from_slice(&0xfef0_u16.to_be_bytes());
    let mut line = playfield::BitplaneLine::new();
    m.split_bus().1.advance_dma(&mut line, 0, 80 * 2, true);
    assert_eq!(line.words[4][3], 0xfef0);
    m.memory.chip_ram_mut()[0x108..0x10a].fill(0);
    m.split_bus()
        .1
        .advance_dma(&mut line, 80 * 2, CYCLES_PER_LINE, true);
    m.render_line(first, &mut line);
    assert_eq!(m.framebuffer()[138], 0x9bb1);
}

// FS-UAE 3.2.35 A500, field 3852, line 247. The high byte was written
// before BPL1 slot 127 and the low byte afterwards. Move both transfers
// next to that slot to test the boundary independently of the guest.
#[test]
fn bitplane_fetch_between_cpu_byte_stores_keeps_the_first_store_only() {
    use m68k::AddressBus;

    let mut m = Emulator::new(MemoryConfig::a500());
    m.chipset.vpos = 44;
    m.chipset.dmacon = custom::DMA_MASTER | custom::DMA_BITPLANE;
    m.playfield.diwstrt = 0x2c81;
    m.playfield.diwstop = 0x2cd1;
    m.playfield.ddfstrt = 0x40;
    m.playfield.ddfstop = 0xd0;
    m.playfield.bplcon0 = 0x4000;
    m.playfield.bplpt[0] = 0x100;
    m.memory.chip_ram_mut()[0x10f] = 0x6e;
    let mut line = playfield::BitplaneLine::new();
    let mut devices = m.split_bus().1;
    devices.advance_dma(&mut line, 0, 126 * 2, true);
    assert_eq!(line.dma.plane(127), Some(0));
    let mut bus = CpuBus::new(devices, &mut line, RESET_FETCH_CLOCKS + 126 * 2, false);
    bus.write_byte(0x10e, 0x78);
    bus.write_byte(0x10f, 0x26);
    assert_eq!(line.words[7][0], 0x786e);
    assert_eq!(&m.memory.chip_ram()[0x10e..0x110], &[0x78, 0x26]);
}

// FS-UAE 3.2.35 A1200 PAL, custom.cpp COLOR_WRITE. With RDRAM set,
// Copper MOVEs still consume their slots but cannot change the palette.
// Clearing RDRAM later must not replay the blocked writes.
#[test]
fn aga_rdram_blocks_copper_colors_until_the_next_write_after_release() {
    let mut m = program(MemoryConfig::a1200(), &[]);
    let list = [
        custom::BPLCON2,
        0x0100,
        custom::COLOR01,
        0x0fff,
        custom::COLOR00,
        0x0008,
        custom::BPLCON2,
        0,
        custom::COLOR31,
        0x00f0,
        0xffff,
        0xfffe,
    ];
    write_words(m.memory.chip_ram_mut(), list);
    m.dispatch_register_write(
        custom::DMACON,
        0x8000 | custom::DMA_MASTER | custom::DMA_COPPER,
    );
    m.dispatch_register_write(custom::COPJMP1, 0);
    m.run_scanline();
    assert_eq!(m.playfield.color_aga[31], 0x0000_ff00);
    assert_eq!(&m.playfield.color_aga[..2], &[0, 0]);
    assert_eq!(&m.playfield.color[..2], &[0, 0]);
    assert_eq!(m.chipset.read_register(custom::COLOR00), 0);
    assert_eq!(m.memory.read_custom_reg(custom::COLOR01), 0);
    assert!(m.framebuffer()[..DISPLAY_WIDTH].iter().all(|&p| p == 0));
}

// The gate applies to all eight banks and both nibble selections.
// A write accepted before RDRAM is set still reaches the beam.
#[test]
fn aga_rdram_samples_cpu_writes_at_the_strobe() {
    let mut m = program(
        MemoryConfig::a1200(),
        &[
            (custom::BPLCON3, 0xe000),
            (custom::COLOR31, 0x0123),
            (custom::BPLCON2, 0x0100),
            (custom::COLOR31, 0x0abc),
            (custom::BPLCON3, 0xe200),
            (custom::COLOR31, 0x0456),
        ],
    );
    m.run_scanline();
    assert_eq!(m.playfield.color_aga[255], 0x0011_2233);
    assert_eq!(m.chipset.read_register(custom::COLOR31), 0x0123);
    assert_eq!(m.memory.read_custom_reg(custom::COLOR31), 0x0123);
    m.dispatch_register_write(custom::COLOR31, 0x0789);
    assert_eq!(m.playfield.color_aga[255], 0x0011_2233);
    m.dispatch_register_write(custom::BPLCON2, 0);
    m.dispatch_register_write(custom::COLOR31, 0x0456);
    assert_eq!(m.playfield.color_aga[255], 0x0014_2536);
}

// FS-UAE custom.cpp BPLCON2 masks off the high bits on OCS.
#[test]
fn ocs_ignores_the_aga_rdram_bit() {
    let mut m = program(
        MemoryConfig::a500(),
        &[(custom::BPLCON2, 0x0100), (custom::COLOR00, 0x0abc)],
    );
    m.run_scanline();
    assert_eq!(m.playfield.color[0], 0x0abc);
    assert_eq!(m.chipset.read_register(custom::COLOR00), 0x0abc);
}

// The memory log can contain both an accepted color and a later
// RDRAM change when it is drained at instruction retirement.
#[test]
fn queued_palette_write_precedes_rdram_in_the_same_batch() {
    let mut m = Emulator::new(MemoryConfig::a1200());
    m.memory.write_custom_reg(custom::COLOR00, 0x0123);
    m.memory
        .write_custom_reg(custom::BPLCON2, custom::BPLCON2_RDRAM);
    m.memory.write_custom_reg(custom::COLOR00, 0x0456);
    m.dispatch_guest_writes();
    assert_eq!(m.playfield.color_aga[0], 0x0011_2233);
    assert_eq!(m.memory.read_custom_reg(custom::COLOR00), 0x0123);
}
