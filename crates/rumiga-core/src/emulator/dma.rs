// SPDX-License-Identifier: GPL-3.0-only
//! Order chip bus activity on the same colour clock as CPU transfers.

use super::CustomBus;
use crate::{
    chipset::HPOS_MAX,
    copper::{CopperAction, CopperExecState},
    custom,
    playfield::{BitplaneDma, BitplaneLine, PaletteWrite},
    sprites::{SpriteEngine, SpriteFetch},
};

impl CustomBus<'_> {
    pub(super) fn advance_blitter(&mut self, clocks: u32) -> u16 {
        let requests = self.blitter.advance(
            self.memory.chip_ram_mut(),
            self.chipset.dmaen(custom::DMA_BLITTER),
            clocks,
        );
        self.memory.custom_regs[usize::from(custom::DMACONR / 2)] =
            self.blitter.status(self.chipset.dmacon);
        requests
    }

    fn sprite_slot(&self, chips: &crate::chipset::CustomChipState, h: u16) -> Option<SpriteFetch> {
        if self.memory.timed_cpu_bus() {
            self.sprites.fetch_slot(chips, h)
        } else {
            None
        }
    }

    // Strobe, refresh, sprites, bitplanes and Copper all precede the blitter
    // and CPU. Both arbiters must see the same owner across HSYNC.
    pub(crate) fn reserved_slot(&self, line: &BitplaneLine, h: u16, next_line: bool) -> bool {
        if h == HPOS_MAX || matches!(h, 1 | 3 | 5) || self.floppy.disk_slot(h) {
            return true;
        }
        if next_line {
            self.next_line_reserved(h)
        } else {
            line.dma.plane(h).is_some()
                || self.copper.wants_bus(h)
                || self.sprite_slot(self.chipset, h).is_some()
        }
    }

    // A CPU transfer can cross HSYNC before the scanline runner commits
    // the next line. Resolve bus ownership on a copy so that the runner
    // still applies Copper writes and bitplane reads exactly once.
    fn next_line_reserved(&self, h: u16) -> bool {
        let mut chips = self.chipset.clone();
        let restart = chips.advance_scanline();
        let mut pf = self.playfield.clone();
        let mut display = BitplaneDma::default();
        let mut copper = self.copper.clone();
        if restart {
            copper.restart_vertical_blank();
        }
        // Use the same DDF comparator as the real line. A Copper MOVE
        // before DDFSTRT can enable planes that were off at HSYNC.
        let mut clock = 0;
        for slot in (0..h).step_by(2) {
            if !copper.enabled || copper.state == CopperExecState::Idle {
                break;
            }
            let end = u32::from(slot) * 2 + 2;
            display.prepare(&pf, &chips, clock..end);
            clock = end;
            if display.plane(slot).is_some() {
                continue;
            }
            if let Some(CopperAction::WriteRegister { offset, value }) =
                copper.dma_slot(self.memory.chip_ram(), chips.vpos, slot, self.blitter.busy)
            {
                match offset {
                    custom::DMACON => {
                        chips.write_register(offset, value);
                        display.set_enabled(slot, chips.dmaen(custom::DMA_BITPLANE));
                        copper.enabled = chips.dmaen(custom::DMA_COPPER);
                    }
                    custom::BPLCON0 => pf.bplcon0 = value,
                    _ => {}
                }
            }
        }
        display.prepare(&pf, &chips, clock..u32::from(h) * 2 + 1);
        display.plane(h).is_some() || copper.wants_bus(h) || self.sprite_slot(&chips, h).is_some()
    }

    // The leading clocks of a spilled instruction have already advanced
    // the blitter and disk FIFO. Only the raster work is outstanding.
    pub(super) fn advance_dma(
        &mut self,
        line: &mut BitplaneLine,
        start: u32,
        end: u32,
        advance_devices: bool,
    ) -> u16 {
        let mut clock = start;
        let mut requests = 0;
        while clock < end {
            let copper = self.copper.enabled && self.copper.state != CopperExecState::Idle;
            let elapsed = (2 - (clock & 1)).min(end - clock);
            // Without the Copper no register can change until the next CPU
            // transfer. Check DDFSTRT just once for that whole interval.
            let until = if copper { clock + elapsed } else { end };
            line.dma.prepare(self.playfield, self.chipset, clock..until);
            let next_line = clock >= u32::from(crate::events::LINE_CLOCKS) * 2;
            let blit = advance_devices && self.blitter.active();
            let sprites = SpriteEngine::overlaps_dma_window(clock, end)
                && self.memory.timed_cpu_bus()
                && self.chipset.dmaen(custom::DMA_SPRITE);
            let disk = advance_devices && self.floppy.has_grants();
            if !disk && !blit && (next_line || !line.dma.active() && !copper && !sprites) {
                if advance_devices {
                    self.floppy.advance_ipl(end - clock);
                }
                break;
            }
            let h = u16::try_from((clock / 2) % u32::from(crate::events::LINE_CLOCKS))
                .expect("horizontal position");
            let stalled =
                blit && self.blitter.needs_free_slot() && self.reserved_slot(line, h, next_line);
            if disk && clock.is_multiple_of(2) && self.floppy.disk_slot(h) {
                self.floppy.drain_word(self.memory.chip_ram_mut());
            }
            if !next_line && h < HPOS_MAX && clock.is_multiple_of(2) {
                if let Some(plane) = line.dma.plane(h) {
                    let modulo = if plane.is_multiple_of(2) {
                        custom::BPL1MOD
                    } else {
                        custom::BPL2MOD
                    };
                    line.fetch(
                        h,
                        plane,
                        self.playfield,
                        self.memory.chip_ram(),
                        self.memory.read_custom_reg(modulo),
                    );
                } else if sprites && let Some(fetch) = self.sprite_slot(self.chipset, h) {
                    self.sprites.fetch_slot_word(fetch, self.memory.chip_ram());
                } else if copper && crate::copper::CopperState::clock_slot(h) {
                    self.copper_slot(h, line);
                }
            }
            if stalled {
                requests |= self.blitter.advance_irq(elapsed);
            } else if advance_devices && self.blitter.active() {
                requests |= self.advance_blitter(elapsed);
            }
            if advance_devices {
                self.floppy.advance_ipl(elapsed);
            }
            clock += elapsed;
        }
        requests
    }

    fn copper_slot(&mut self, h: u16, line: &mut BitplaneLine) {
        let Some(CopperAction::WriteRegister { offset, value }) = self.copper.dma_slot(
            self.memory.chip_ram(),
            self.chipset.vpos,
            h,
            self.blitter.busy,
        ) else {
            return;
        };
        // FS-UAE BPLxPTH/BPLxPTL: a pointer write immediately preceding
        // a fetch from the same plane is lost on the OCS chip bus.
        if (custom::BPL1PTH..=custom::BPL6PTL).contains(&offset)
            && line.dma.plane(h + 1) == Some(usize::from((offset - custom::BPL1PTH) / 4))
        {
            return;
        }
        if matches!(offset, custom::BPL1MOD | custom::BPL2MOD) {
            line.dma
                .before_modulo_write(h, offset, self.memory.read_custom_reg(offset));
        }
        self.memory.custom_regs[usize::from(offset / 2)] = value;
        if offset == custom::BPLCON0 {
            self.chipset.external_sync(value, u64::from(h));
        }
        if (custom::COLOR00..=custom::COLOR31).contains(&offset) {
            self.chipset.write_register(offset, value);
            self.copper_writes.push(PaletteWrite {
                hpos: h,
                index: usize::from((offset - custom::COLOR00) / 2),
                value,
                bplcon3: self.playfield.bplcon3,
            });
        } else {
            self.write_at_slot(line, h, offset, value);
        }
    }

    pub(crate) fn write_at_slot(
        &mut self,
        line: &mut BitplaneLine,
        h: u16,
        offset: u16,
        value: u16,
    ) {
        self.dispatch_register_write(offset, value);
        match offset {
            custom::DMACON => line
                .dma
                .set_enabled(h, self.chipset.dmaen(custom::DMA_BITPLANE)),
            custom::DDFSTOP => line.dma.set_stop(h, value),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{emulator::Emulator, memory::MemoryConfig, playfield::BitplaneLine};

    // FS-UAE 3.2.35 do_sprites_1 and dma_cycle. On PAL line 25
    // SPR3CTL owns slot 35. A CPU request there must wait for 36.
    #[test]
    fn sprite_slots_reserve_and_fetch_each_word_once() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 24;
        e.chipset.dmacon = 0x220;
        e.sprites.sprites[3].pt = 0x100;
        e.memory.chip_ram_mut()[0x100..0x10c]
            .copy_from_slice(&[0x1b, 0x40, 0x1c, 0, 0x81, 0, 0x42, 0, 0, 0, 0, 0]);
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        assert!(!bus.reserved_slot(&line, 35, false));
        assert!(bus.reserved_slot(&line, 35, true));
        bus.chipset.vpos = 25;
        for h in 6..56 {
            assert_eq!(
                bus.reserved_slot(&line, h, false),
                (21..=51).contains(&h) && h % 2 == 1
            );
        }
        bus.advance_dma(&mut line, 0, 66, true);
        assert_eq!(bus.sprites.sprites[3].pt, 0x100);
        bus.advance_dma(&mut line, 66, 70, true);
        assert_eq!(bus.sprites.sprites[3].pt, 0x102);
        assert_eq!(bus.sprites.sprites[3].pos, 0x1b40);
        bus.advance_dma(&mut line, 70, 72, true);
        assert_eq!(bus.sprites.sprites[3].ctl, 0x1c00);
        for (v, expected) in [(26, false), (27, true), (28, true), (29, false)] {
            bus.chipset.vpos = v;
            assert_eq!(bus.reserved_slot(&line, 33, false), expected);
            bus.advance_dma(&mut line, 0, 454, true);
            let sprite = &bus.sprites.sprites[3];
            assert_eq!(sprite.active, v == 27);
            if sprite.active {
                assert_eq!((sprite.data_a[0], sprite.data_b[0]), (0x8100, 0x4200));
            }
        }
        assert_eq!(bus.sprites.sprites[3].pt, 0x10c);
    }

    // Workbench 1.3D, fields 3753 and 3788. A MOVEM crosses from line
    // 43 into 44 while the Copper enables a two-plane hires display.
    #[test]
    fn spill_predicts_copper_mode_at_the_next_fetch_comparator() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 43;
        e.chipset.dmacon = 0x380;
        e.playfield.diwstrt = 0x2c81;
        e.playfield.diwstop = 0x40c1;
        e.playfield.ddfstrt = 0x3c;
        e.playfield.ddfstop = 0xd4;
        e.playfield.bplcon0 = 0x0200;
        e.copper.enabled = true;
        e.copper.strobe_cop1();
        e.memory.chip_ram_mut()[..8].copy_from_slice(&[1, 0, 0xa2, 0, 0xff, 0xff, 0xff, 0xfe]);
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        for h in 60..68 {
            assert_eq!(bus.reserved_slot(&line, h, true), h % 2 == 1, "slot {h}");
        }
        assert_eq!(bus.copper.pc, 0);
        assert_eq!(bus.playfield.bplcon0, 0x0200);
        bus.chipset.vpos = 44;
        bus.advance_dma(&mut line, 0, 136, true);
        assert_eq!(bus.playfield.bplcon0, 0xa200);
        assert_eq!(bus.playfield.bplpt[..2], [4, 4]);
    }

    // FS-UAE 3.2.35 scalar fetch trace on PAL line 26. Check every
    // colour clock, including idle slots and both halves of a CPU transfer.
    #[test]
    fn fetch_order_is_independent_of_cpu_step_size() {
        for (mode, order) in [
            (0x6200, [0, 4, 6, 2, 0, 3, 5, 1]),
            (0xc200, [4, 2, 3, 1, 4, 2, 3, 1]),
        ] {
            let mut e = Emulator::new(MemoryConfig::a500());
            e.chipset.vpos = 26;
            e.chipset.dmacon = 0x300;
            e.playfield.diwstrt = 0x1a81;
            e.playfield.diwstop = 0x40c1;
            e.playfield.ddfstrt = 0x38;
            e.playfield.ddfstop = 0xd0;
            e.playfield.bplcon0 = mode;
            let mut line = BitplaneLine::new();
            let mut pointers = [0; 8];
            for h in 0..227 {
                let plane: usize = if (56..216).contains(&h) {
                    order[h % 8]
                } else {
                    0
                };
                if plane != 0 {
                    pointers[plane - 1] += 2;
                }
                let clock = u32::try_from(h * 2).unwrap();
                for t in [clock, clock + 1] {
                    e.split_bus().1.advance_dma(&mut line, t, t + 1, true);
                    assert_eq!(e.playfield.bplpt, pointers, "mode {mode:x}, clock {t}");
                }
            }
        }
    }
}
