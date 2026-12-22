// SPDX-License-Identifier: GPL-3.0-only
//! Order chip bus activity on the same colour clock as CPU transfers.

use super::CustomBus;
use crate::{
    chipset::HPOS_MAX,
    copper::{CopperAction, CopperExecState},
    custom,
    playfield::{BitplaneLine, PaletteWrite},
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

    // Strobe, refresh, bitplanes and Copper all precede the blitter
    // and CPU. Both arbiters must see the same owner across HSYNC.
    pub(crate) fn reserved_slot(&self, line: &BitplaneLine, h: u16, next_line: bool) -> bool {
        if h == HPOS_MAX || matches!(h, 1 | 3 | 5) {
            return true;
        }
        if next_line {
            self.next_line_reserved(h)
        } else {
            line.dma.plane(h).is_some() || self.copper.wants_bus(h)
        }
    }

    // A CPU transfer can cross HSYNC before the scanline runner commits
    // the next line. Resolve bus ownership on a copy so that the runner
    // still applies Copper writes and bitplane reads exactly once.
    fn next_line_reserved(&self, h: u16) -> bool {
        let mut chips = self.chipset.clone();
        let restart = chips.advance_scanline();
        let mut display = self.playfield.dma_slots(&chips);
        let mut copper = self.copper.clone();
        if restart {
            copper.restart_vertical_blank();
        }
        for slot in (0..h).step_by(2) {
            if !copper.enabled || copper.state == CopperExecState::Idle {
                break;
            }
            if display.plane(slot).is_some() {
                continue;
            }
            if let Some(CopperAction::WriteRegister {
                offset: custom::DMACON,
                value,
            }) = copper.dma_slot(self.memory.chip_ram(), chips.vpos, slot, self.blitter.busy)
            {
                chips.write_register(custom::DMACON, value);
                display.set_enabled(slot, chips.dmaen(custom::DMA_BITPLANE));
                copper.enabled = chips.dmaen(custom::DMA_COPPER);
            }
        }
        display.plane(h).is_some() || copper.wants_bus(h)
    }

    // The leading clocks of a spilled instruction have already advanced
    // the blitter. Only its new line's raster work is still outstanding.
    pub(super) fn advance_dma(
        &mut self,
        line: &mut BitplaneLine,
        start: u32,
        end: u32,
        advance_blitter: bool,
    ) -> u16 {
        let mut clock = start;
        let mut requests = 0;
        while clock < end {
            let copper = self.copper.enabled && self.copper.state != CopperExecState::Idle;
            let elapsed = (2 - (clock & 1)).min(end - clock);
            // Without the Copper no register can change until the next CPU
            // transfer. Check DDFSTRT just once for that whole interval.
            let until = if copper { clock + elapsed } else { end };
            line.prepare(self.playfield, self.chipset, clock..until);
            let next_line = clock >= u32::from(crate::events::LINE_CLOCKS) * 2;
            let blit = advance_blitter && self.blitter.active();
            if !blit && (next_line || !line.dma.active() && !copper) {
                break;
            }
            let h = u16::try_from((clock / 2) % u32::from(crate::events::LINE_CLOCKS))
                .expect("horizontal position");
            let stalled =
                blit && self.blitter.needs_free_slot() && self.reserved_slot(line, h, next_line);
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
                } else if copper && h.is_multiple_of(2) {
                    self.copper_slot(h, line);
                }
            }
            if stalled {
                requests |= self.blitter.advance_irq(elapsed);
            } else if advance_blitter && self.blitter.active() {
                requests |= self.advance_blitter(elapsed);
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
