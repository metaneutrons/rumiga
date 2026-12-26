// SPDX-License-Identifier: GPL-3.0-only
//! Order chip bus activity on the same colour clock as CPU transfers.

use super::CustomBus;
use crate::{
    blitter::ChipRamRead,
    copper::{CopperAction, CopperExecState},
    custom,
    playfield::{BitplaneDma, BitplaneLine, PaletteWrite},
    sprites::{SpriteEngine, SpritePixel},
};

// End of the last complete line simulated ahead of the renderer.
// Only a stalled transfer spanning two or more HSYNCs needs to retain it.
#[derive(Clone)]
pub struct SpillRaster {
    chips: super::CustomChipState,
    pf: super::PlayfieldState,
    copper: super::CopperState,
    sprites: SpriteEngine,
    /// Base-clock offset from the line at which the CPU instruction began.
    clock: u64,
}

struct SlotPrediction {
    reserved: bool,
    interrupts: u16,
}

impl CustomBus<'_> {
    pub(crate) fn cpu_level(
        &mut self,
        requests: u16,
        line_clock: u64,
        phase: u32,
        previous: Option<&SpillRaster>,
    ) -> u8 {
        // The CE020 raster starts partway through a colour clock.
        // On a late slot the third CCK expires halfway through the
        // final base clock. Keep that half-clock in the IPL sample.
        let copper = if self.copper_at_slot_end && phase != 0 && self.copper.irq_delay == 1 {
            0
        } else {
            self.copper.irq_mask
        };
        let delayed = self.memory.cia.get_mut().delayed_interrupts()
            | self.blitter.delayed_interrupt()
            | self.floppy.delayed_interrupt()
            | self.audio.delayed_interrupts()
            | copper;
        let mut pending = requests;
        let slots = line_clock / 2;
        if self.copper.enabled && slots >= u64::from(self.chipset.line_slots(0)) {
            let h = self.chipset.locate(slots).1;
            pending |= self.next_line_slot(previous, h).interrupts;
        }
        self.chipset.cpu_level(pending, delayed, line_clock)
    }

    #[cfg(test)]
    pub(crate) fn advance_blitter(&mut self, clocks: u32) -> u16 {
        self.advance_blitter_at(0, clocks)
    }

    pub(crate) fn advance_blitter_at(&mut self, clock: u64, clocks: u32) -> u16 {
        let spill =
            (clock >= u64::from(self.chipset.line_slots(0)) * 2).then_some(self.line_start + clock);
        let requests = self.blitter.advance(
            self.memory.chip_ram_mut(),
            self.chipset.dmaen(custom::DMA_BLITTER),
            self.chipset.aga,
            clocks,
            spill,
        );
        self.memory.custom_regs[usize::from(custom::DMACONR / 2)] =
            self.blitter.status(self.chipset.dmacon);
        requests
    }

    fn sprite_reserved(
        &self,
        chips: &super::CustomChipState,
        pf: &super::PlayfieldState,
        sprites: &SpriteEngine,
        h: u16,
    ) -> bool {
        self.memory.timed_sprite_dma()
            && sprites.fetch_slot(chips, h).is_some()
            && !SpriteEngine::dma_blocked(chips, pf, h)
    }

    // Strobe, refresh, sprites, bitplanes and Copper all precede the blitter
    // and CPU. Both arbiters must see the same owner across HSYNC.
    pub(crate) fn reserved_slot(&self, line: &BitplaneLine, h: u16, next_line: bool) -> bool {
        if !next_line && h + 1 == self.chipset.line_slots(0)
            || matches!(h, 1 | 3 | 5)
            || self.floppy.owns_slot(h)
            || self.audio.owns_slot(h)
        {
            return true;
        }
        if next_line {
            self.next_line_slot(line.spill.as_deref(), h).reserved
        } else {
            line.dma.plane(h).is_some()
                || self.copper.wants_bus(h, self.chipset.long_line)
                || self.sprite_reserved(self.chipset, self.playfield, self.sprites, h)
        }
    }

    // A CPU transfer can cross HSYNC before the scanline runner commits
    // the next line. Resolve bus ownership on a copy so that the runner
    // still applies Copper writes and bitplane reads exactly once.
    fn raster(&self) -> SpillRaster {
        let mut chips = self.chipset.clone();
        // Track only new requests. The live latch is sampled separately.
        chips.intreq = 0;
        SpillRaster {
            chips,
            pf: self.playfield.clone(),
            copper: self.copper.clone(),
            sprites: self.sprites.clone(),
            clock: 0,
        }
    }

    fn next_line_slot(&self, previous: Option<&SpillRaster>, h: u16) -> SlotPrediction {
        let mut raster = previous.cloned().unwrap_or_else(|| self.raster());
        self.project_line(&mut raster, h)
    }

    fn project_line(&self, raster: &mut SpillRaster, h: u16) -> SlotPrediction {
        raster.clock += u64::from(raster.chips.line_slots(0)) * 2;
        let reads = ChipRamRead::projected(self.memory.chip_ram(), self.blitter);
        // The real scanline runner latches DIW before advancing VPOS.
        raster.pf.diw_active = raster.pf.vertical_window(&raster.chips);
        let restart = raster.chips.advance_scanline();
        let length = raster.chips.line_slots(0);
        let mut display = BitplaneDma::default();
        if restart {
            raster.copper.restart_vertical_blank();
            raster.sprites.vertical_blank();
        }
        // Use the same DDF comparator as the real line. A Copper MOVE
        // before DDFSTRT can enable planes that were off at HSYNC.
        let mut clock = 0;
        for slot in 0..h.min(length - 1) {
            // Carry sprite control pairs forward only when retaining a
            // complete line. A new VSTOP can reserve slots many lines later.
            if h == length && self.memory.timed_sprite_dma() {
                raster.sprites.clock_slot_at(
                    &raster.chips,
                    &raster.pf,
                    slot,
                    &reads,
                    self.line_start + raster.clock + u64::from(slot) * 2,
                );
            }
            if !super::CopperState::clock_slot(slot, raster.chips.long_line) {
                continue;
            }
            if !raster.copper.enabled || raster.copper.state == CopperExecState::Idle {
                if h == length && raster.chips.dmaen(custom::DMA_SPRITE) {
                    continue;
                }
                break;
            }
            let end = u32::from(slot) * 2 + 2;
            display.prepare(&raster.pf, &raster.chips, clock..end);
            clock = end;
            if display.plane(slot).is_some() {
                continue;
            }
            self.project_copper_slot(
                raster,
                &mut display,
                slot,
                h,
                &reads,
                self.line_start + raster.clock + u64::from(slot) * 2,
            );
        }
        display.prepare(&raster.pf, &raster.chips, clock..u32::from(h) * 2 + 1);
        SlotPrediction {
            reserved: h + 1 == length
                || display.plane(h).is_some()
                || raster.copper.wants_bus(h, raster.chips.long_line)
                || self.sprite_reserved(&raster.chips, &raster.pf, &raster.sprites, h),
            interrupts: raster.chips.intreq,
        }
    }

    fn project_copper_slot(
        &self,
        raster: &mut SpillRaster,
        display: &mut BitplaneDma,
        slot: u16,
        h: u16,
        reads: &ChipRamRead<'_>,
        clock: u64,
    ) {
        let SpillRaster {
            chips,
            pf,
            copper,
            sprites,
            ..
        } = raster;
        let Some(CopperAction::WriteRegister { offset, value }) = copper.dma_slot_at(
            reads,
            chips.vpos,
            slot,
            chips.long_line,
            self.blitter.busy,
            clock,
        ) else {
            return;
        };
        match offset {
            custom::DMACON => {
                chips.write_register(offset, value);
                display.set_enabled(slot, chips.dmaen(custom::DMA_BITPLANE));
                copper.enabled = chips.dmaen(custom::DMA_COPPER);
            }
            custom::BPLCON0 => {
                display.set_plane_enable(slot + 1, pf.bplcon0, value);
                pf.bplcon0 = value;
            }
            custom::FMODE => pf.fmode = value,
            custom::DDFSTRT => pf.ddfstrt = value,
            custom::DDFSTOP => {
                pf.ddfstop = value;
                display.set_stop(slot, value);
            }
            custom::DIWSTRT | custom::DIWSTOP | custom::DIWHIGH => pf.write_window(offset, value),
            custom::SPR0POS..=custom::SPR7DATB => sprites.write_register(chips, offset, value),
            custom::SPR0PTH..=custom::SPR7PTL => {
                sprites.write_pointer(offset, value, self.memory.timed_sprite_dma());
            }
            custom::COP1LCH..=custom::COP2LCL => {
                copper.write_list_pointer(offset, value, self.memory.chip_ram().len());
            }
            custom::INTREQ if (h - slot) * 2 >= u16::from(crate::cia::PAULA_DELAY) => {
                // Only the IPL sample observes this prediction.
                // The raster runner commits the register write later.
                chips.write_register(offset, value);
            }
            _ => {}
        }
    }

    fn fetch_plane(&mut self, line: &mut BitplaneLine, h: u16, plane: usize, clock: u32) {
        let modulo = if plane.is_multiple_of(2) {
            custom::BPL1MOD
        } else {
            custom::BPL2MOD
        };
        let chip_ram = self.memory.chip_ram();
        let reads = ChipRamRead::new(chip_ram, self.blitter);
        let read_clock = self.line_start + u64::from(clock);
        let modulo = self.memory.read_custom_reg(modulo);
        line.fetch(h, plane, self.playfield, chip_ram, modulo, |address| {
            reads.word_before_write(address, read_clock)
        });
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
            let (lines, h) = self.chipset.locate(u64::from(clock / 2));
            let next_line = lines > 0;
            let blit = advance_devices && self.blitter.active();
            let sprites = SpriteEngine::overlaps_dma_window(clock, end)
                && self.memory.timed_sprite_dma()
                && self.chipset.dmaen(custom::DMA_SPRITE);
            let audio = advance_devices && self.audio.active();
            let disk = advance_devices && self.floppy.has_grants();
            if !audio && !disk && !blit && (next_line || !line.dma.active() && !copper && !sprites)
            {
                if advance_devices {
                    self.floppy.advance_ipl(end - clock);
                    self.copper.advance_ipl(end - clock);
                }
                break;
            }
            let stalled =
                blit && self.blitter.needs_free_slot() && self.reserved_slot(line, h, next_line);
            // The 020 can write AUDxPER between the two halves of a
            // colour clock. Paula reloads at the end of the slot, when
            // the next DMA request becomes visible (audio.cpp AUDxPER).
            let dma_edge = if self.chipset.aga {
                (clock + elapsed).is_multiple_of(2)
            } else {
                clock.is_multiple_of(2)
            };
            if audio && dma_edge {
                self.audio.log.now = self.line_start + u64::from(clock);
                let adkcon = self.memory.read_custom_reg(custom::ADKCONR);
                requests |= self.audio.tick_dma(
                    h,
                    self.memory.chip_ram(),
                    self.chipset.intreq | requests,
                    adkcon,
                    !self.memory.timed_cpu_bus(),
                );
            }
            if disk && clock.is_multiple_of(2) && self.floppy.disk_slot(h) {
                self.floppy.drain_word(self.memory.chip_ram_mut());
            }
            if !next_line && self.copper_at_slot_end {
                self.copper.advance_ipl(elapsed);
            }
            if !next_line && h + 1 < self.chipset.line_slots(0) {
                let first_half = clock.is_multiple_of(2);
                let copper_due = if self.copper_at_slot_end {
                    (clock + elapsed).is_multiple_of(2)
                } else {
                    first_half
                };
                if sprites && dma_edge {
                    let reads = ChipRamRead::new(self.memory.chip_ram(), self.blitter);
                    self.sprites.clock_slot_at(
                        self.chipset,
                        self.playfield,
                        h,
                        &reads,
                        self.line_start + u64::from(clock),
                    );
                }
                if let Some(plane) = line.dma.plane(h) {
                    if first_half {
                        self.fetch_plane(line, h, plane, clock);
                    }
                } else if copper
                    && copper_due
                    && crate::copper::CopperState::clock_slot(h, self.chipset.long_line)
                {
                    self.copper_slot(h, line, clock);
                }
            }
            if stalled {
                requests |= self.blitter.advance_irq(elapsed);
            } else if advance_devices && self.blitter.active() {
                requests |= self.advance_blitter_at(u64::from(clock), elapsed);
            }
            if advance_devices {
                self.floppy.advance_ipl(elapsed);
            }
            if !next_line && !self.copper_at_slot_end {
                self.copper.advance_ipl(elapsed);
            }
            clock += elapsed;
            if next_line
                && advance_devices
                && clock.is_multiple_of(2)
                && self.chipset.locate(u64::from(clock / 2)).1 == 0
            {
                self.begin_stalled_line(line);
            }
        }
        requests
    }

    // A nasty blit can hold the CPU through multiple lines.
    // Latch fresh Paula grants and carry the Copper across VSYNC.
    fn begin_stalled_line(&mut self, line: &mut BitplaneLine) {
        self.audio.hsync();
        let raster = line
            .spill
            .get_or_insert_with(|| alloc::boxed::Box::new(self.raster()));
        let length = raster.chips.line_slots(1);
        self.project_line(raster, length);
    }

    fn copper_slot(&mut self, h: u16, line: &mut BitplaneLine, clock: u32) {
        self.audio.log.now = self.line_start + u64::from(clock);
        let reads = ChipRamRead::new(self.memory.chip_ram(), self.blitter);
        let Some(CopperAction::WriteRegister { offset, value }) = self.copper.dma_slot_at(
            &reads,
            self.chipset.vpos,
            h,
            self.chipset.long_line,
            self.blitter.busy,
            self.line_start + u64::from(clock),
        ) else {
            return;
        };
        // FS-UAE BPLxPTH/BPLxPTL: a pointer write immediately preceding
        // a fetch from the same plane is lost on the chip bus.
        if custom::bitplane_pointers(self.chipset.aga).contains(&offset)
            && line.dma.plane(h + 1) == Some(usize::from((offset - custom::BPL1PTH) / 4))
        {
            return;
        }
        if matches!(offset, custom::BPL1MOD | custom::BPL2MOD) {
            line.dma
                .before_modulo_write(h, offset, self.memory.read_custom_reg(offset));
        }
        // FS-UAE 3.2.35 INTREQ_0 publishes the register immediately,
        // then sends the change to IPL three colour clocks later.
        if offset == custom::INTREQ && value & custom::INT_SETCLR != 0 {
            let rising = value & 0x3fff & !self.chipset.intreq;
            if rising != 0 {
                self.copper.irq_mask = rising;
                self.copper.irq_delay = crate::cia::PAULA_DELAY;
            }
        }
        if !self.memory.accepts_custom_write(offset) {
            return;
        }
        self.memory.custom_regs[usize::from(offset / 2)] = value;
        if matches!(offset, custom::CLXCON | custom::CLXCON2) {
            // WinUAE 07491870 delays a Copper MOVE to Denise as well.
            self.write_at_slot(line, h + 1, offset, value);
            return;
        }
        if offset == custom::BPLCON0 {
            self.chipset.external_sync(value, u64::from(h));
            // BPLCON_DENISE_DELAY adds one slot for a Copper MOVE.
            self.write_at_slot(line, h + 1, offset, value);
            return;
        }
        self.write_at_slot(line, h, offset, value);
    }

    // WinUAE 07491870 custom.cpp CLXDAT draws up to the beam before
    // sampling the latch. Earlier pixels also keep the previous masks.
    pub(crate) fn detect_collisions(&mut self, line: &mut BitplaneLine, h: u16) {
        let first = self.chipset.video_standard().first_visible_line();
        if !self.memory.timed_sprite_dma() || self.chipset.vpos < first {
            return;
        }
        let mut pixels = [SpritePixel::default(); crate::playfield::DISPLAY_WIDTH as usize];
        if self.chipset.dmaen(custom::DMA_SPRITE) {
            for i in 0..crate::sprites::NUM_SPRITES {
                self.sprites
                    .overlay(i, line, self.playfield, self.chipset.aga, &mut pixels);
            }
        }
        self.playfield
            .collide_until(line, h, &pixels, self.chipset.aga);
    }

    pub(crate) fn write_at_slot(
        &mut self,
        line: &mut BitplaneLine,
        h: u16,
        offset: u16,
        value: u16,
    ) {
        if matches!(offset, custom::BPLCON0 | custom::BPLCON2)
            || self.chipset.aga && matches!(offset, custom::BPLCON3 | custom::BPLCON4)
        {
            line.record_display(h, self.playfield, offset, value);
        }
        if matches!(offset, custom::CLXCON | custom::CLXCON2) {
            self.detect_collisions(line, h);
        }
        // FS-UAE 3.2.35 record_color_change2 records the bus position
        // for both CPU and Copper. The latch changes now, but pixels
        // before the strobe must still use the previous palette.
        if (custom::COLOR00..=custom::COLOR31).contains(&offset) {
            self.chipset.write_register(offset, value);
            self.copper_writes.push(PaletteWrite {
                hpos: h,
                index: usize::from((offset - custom::COLOR00) / 2),
                value,
                bplcon3: self.playfield.bplcon3,
            });
            return;
        }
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

    // FS-UAE 3.2.35 INTREQ_0, send_intreq_do. The CPU can read the
    // new INTREQ immediately but still samples the lower IPL for six clocks.
    #[test]
    fn copper_request_reaches_ipl_three_slots_after_the_move() {
        use crate::custom;
        let mut e = Emulator::new(MemoryConfig::a500());
        e.memory.chip_ram_mut()[..4].copy_from_slice(&[0x00, 0x9c, 0x88, 0x00]);
        e.chipset.intena = custom::INT_MASTER | custom::INT_RBF;
        e.copper.enabled = true;
        e.copper.strobe_cop1();
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        bus.advance_dma(&mut line, 0, 6, true);
        assert_eq!(bus.memory.read_custom_reg(custom::INTREQR), custom::INT_RBF);
        assert_eq!(bus.chipset.cpu_level(0, bus.copper.irq_mask, 6), 0);
        bus.advance_dma(&mut line, 6, 8, true);
        assert_eq!(bus.chipset.cpu_level(0, bus.copper.irq_mask, 8), 0);
        bus.advance_dma(&mut line, 8, 10, true);
        assert_eq!(bus.chipset.cpu_level(0, bus.copper.irq_mask, 10), 5);
    }

    // FS-UAE 3.2.35 CPUEMU_21. The Copper finishes the MOVE at
    // the late CCK edge, then Paula waits three further colour clocks.
    #[test]
    fn late_copper_interrupt_reaches_the_second_half_of_the_cpu_clock() {
        use crate::custom;
        let mut e = Emulator::new(MemoryConfig::a1200());
        e.cpu_clock.origin = 1;
        e.memory.chip_ram_mut()[..4].copy_from_slice(&[0x00, 0x9c, 0x80, 0x10]);
        e.chipset.intena = custom::INT_MASTER | custom::INT_COPER;
        e.chipset.dmacon = custom::DMA_MASTER | custom::DMA_COPPER;
        e.copper.enabled = true;
        e.copper.strobe_cop1();
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        bus.advance_dma(&mut line, 0, 11, true);
        assert_eq!(bus.chipset.intreq, custom::INT_COPER);
        assert_eq!(bus.cpu_level(0, 11, 0, None), 0);
        assert_eq!(bus.cpu_level(0, 11, 1, None), 3);
        bus.advance_dma(&mut line, 11, 12, true);
        assert_eq!(bus.cpu_level(0, 12, 0, None), 3);
    }

    // FS-UAE 3.2.35 blitter_interrupt, followed by send_intreq_do.
    // The last AGA transfer ends between two raster clock samples.
    #[test]
    fn blitter_completion_counts_the_aga_alignment_before_paula() {
        use crate::custom;
        for split in [0, 1, 4, 9] {
            let mut e = Emulator::new(MemoryConfig::a1200());
            e.chipset.dmacon = custom::DMA_MASTER | custom::DMA_BLITTER;
            e.blitter.start_legacy_size_blit(0x41);
            let mut bus = e.split_bus().1;
            assert_eq!(bus.advance_blitter(split), 0);
            assert_eq!(bus.advance_blitter(10 - split), 0);
            assert_eq!(bus.advance_blitter(1), custom::INT_BLIT);
            assert_eq!(bus.blitter.delayed_interrupt(), custom::INT_BLIT);
            bus.advance_blitter(5);
            assert_eq!(bus.blitter.delayed_interrupt(), custom::INT_BLIT);
            bus.advance_blitter(1);
            assert_eq!(bus.blitter.delayed_interrupt(), 0);
        }
    }

    // FS-UAE 3.2.35 INTREQ_0. The final prefetch can see a Copper
    // request across HSYNC before the renderer runs the next line.
    #[test]
    fn spill_polls_the_new_copper_request_after_paula_delay() {
        use crate::custom;
        let mut e = Emulator::new(MemoryConfig::a500());
        e.memory.chip_ram_mut()[..4].copy_from_slice(&[0x00, 0x9c, 0x88, 0x00]);
        e.chipset.intena = custom::INT_MASTER | custom::INT_RBF;
        e.copper.enabled = true;
        e.copper.strobe_cop1();
        let mut bus = e.split_bus().1;
        assert_eq!(bus.cpu_level(0, 454 + 8, 0, None), 0);
        assert_eq!(bus.cpu_level(0, 454 + 10, 0, None), 5);
        assert_eq!((bus.copper.pc, bus.chipset.intreq), (0, 0));
    }

    // FS-UAE 3.2.35 events_dmal_hsync and COP_start_delay. A transfer
    // held across two HSYNCs must see new grants and the VSYNC restart.
    #[test]
    fn stalled_cpu_sees_fresh_audio_and_copper_slots_on_each_line() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 310;
        e.copper.state = crate::copper::CopperExecState::Idle;
        e.copper.enabled = true;
        e.chipset.dmacon = crate::custom::DMA_MASTER | crate::custom::DMA_AUD0;
        e.audio.update_dma(&e.chipset, false);
        e.chipset.dmacon = 0;
        e.audio.update_dma(&e.chipset, false);
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        bus.advance_devices(&mut line, 0, 0..454, [0; 2]);
        assert!(bus.reserved_slot(&line, 13, true));
        assert!(!bus.reserved_slot(&line, 0, true));
        bus.advance_devices(&mut line, 454, 454..908, [0; 2]);
        assert!(!bus.reserved_slot(&line, 13, true));
        assert!(bus.reserved_slot(&line, 0, true));
        assert_eq!(bus.chipset.vpos, 310);
        assert_eq!(bus.copper.pc, 0);
    }

    // FS-UAE 3.2.35 COPJMP2 and decide_line. During a long CPU wait
    // the Copper retargets its own jump and moves DDFSTRT by eight slots.
    #[test]
    fn projected_copper_uses_its_new_list_and_fetch_window() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 50;
        e.chipset.dmacon = 0x380;
        e.playfield.diw_active = true;
        e.playfield.write_window(crate::custom::DIWSTOP, 0xfdd1);
        e.playfield.ddfstrt = 0x38;
        e.playfield.ddfstop = 0xd0;
        e.playfield.bplcon0 = 0x4200;
        e.copper.enabled = true;
        e.copper.strobe_cop1();
        let ram = e.memory.chip_ram_mut();
        ram[..8].copy_from_slice(&[0, 0x86, 0, 0x20, 0, 0x8a, 0, 0]);
        ram[0x20..0x28].copy_from_slice(&[0, 0x92, 0, 0x40, 0xff, 0xff, 0xff, 0xfe]);
        let line = BitplaneLine::new();
        let bus = e.split_bus().1;
        assert!(!bus.reserved_slot(&line, 57, true));
        assert!(bus.reserved_slot(&line, 65, true));
        assert_eq!((bus.copper.cop2lc, bus.playfield.ddfstrt), (0, 0x38));
    }

    // FS-UAE 3.2.35 do_sprites_1. A sprite starting before PAL line 25
    // still reserves the control pair at its newly fetched VSTOP.
    #[test]
    fn projected_sprite_stop_survives_a_multiline_wait() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 24;
        e.chipset.dmacon = 0x2a0;
        e.copper.enabled = true;
        e.copper.strobe_cop1();
        let ram = e.memory.chip_ram_mut();
        ram[..8].copy_from_slice(&[1, 0x22, 0, 0x20, 0xff, 0xff, 0xff, 0xfe]);
        ram[0x20..0x24].copy_from_slice(&[12, 0x38, 27, 0x81]);
        let bus = e.split_bus().1;
        let mut raster = bus.raster();
        bus.project_line(&mut raster, crate::events::LINE_CLOCKS);
        assert!(!bus.next_line_slot(Some(&raster), 21).reserved);
        bus.project_line(&mut raster, crate::events::LINE_CLOCKS);
        for h in [21, 23] {
            assert!(bus.next_line_slot(Some(&raster), h).reserved);
        }
        assert_eq!(bus.sprites.sprites[0].pt, 0);
    }

    // FS-UAE 3.2.35 do_sprites_1 and dma_cycle. On PAL line 25
    // SPR3CTL owns slot 35. A CPU request there must wait for 36.
    #[test]
    fn sprite_slots_reserve_and_fetch_each_word_once() {
        check_sprite_slots(MemoryConfig::a500());
    }

    #[test]
    fn a1200_sprite_slots_block_the_cpu_from_the_last_vblank_line() {
        check_sprite_slots(MemoryConfig::a1200());
    }

    #[test]
    fn aga_sprite_stop_keeps_the_whole_control_slot_reserved() {
        let mut e = Emulator::new(MemoryConfig::a1200());
        e.chipset.vpos = 40;
        e.chipset.dmacon = 0x220;
        e.sprites.sprites[0].ctl = 40 << 8;
        e.memory.chip_ram_mut()[..4].copy_from_slice(&[41, 0, 42, 0]);
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        bus.advance_dma(&mut line, 42, 47, true);
        assert!(bus.reserved_slot(&line, 23, false));
        bus.advance_dma(&mut line, 47, 48, true);
        assert_eq!(bus.sprites.sprites[0].ctl, 42 << 8);
        assert_eq!(bus.sprites.sprites[0].pt, 4);
    }

    #[test]
    fn aga_zero_plane_window_still_blocks_sprite_data_but_not_start() {
        let mut e = Emulator::new(MemoryConfig::a1200());
        e.chipset.vpos = 256;
        e.chipset.dmacon = 0x320;
        e.sprites.sprites[7].ctl = 0xd9a6;
        e.playfield.write_window(crate::custom::DIWSTRT, 0x2481);
        e.playfield.write_window(crate::custom::DIWSTOP, 0x2fc1);
        e.playfield.diw_active = true;
        e.playfield.ddfstrt = 0x30;
        e.playfield.fmode = 15;
        let mut line = BitplaneLine::new();
        let mut bus = e.split_bus().1;
        assert!(!bus.reserved_slot(&line, 51, false));
        bus.advance_dma(&mut line, 0, 104, true);
        assert!(bus.sprites.sprites[7].active);
        assert_eq!(bus.sprites.sprites[7].pt, 0);
        bus.chipset.vpos = 303;
        assert!(bus.reserved_slot(&line, 51, false));
        bus.advance_dma(&mut line, 0, 104, true);
        assert_eq!(bus.sprites.sprites[7].pt, 16);
    }

    fn check_sprite_slots(config: MemoryConfig) {
        let mut e = Emulator::new(config);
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

    // FS-UAE 3.2.35 decide_blitter / canblit. In field 381 a blit
    // spans the DIW start line. Plane 4 and 2 reserve slots 41 and 43
    // of the next line before the CPU retires the pending ADD.W.
    #[test]
    fn spill_uses_the_vertical_window_latched_at_hsync() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.dmacon = 0x300;
        e.playfield.write_window(crate::custom::DIWSTRT, 0x2881);
        e.playfield.write_window(crate::custom::DIWSTOP, 0xfdd1);
        e.playfield.ddfstrt = 0x28;
        e.playfield.ddfstop = 0xd8;
        e.playfield.bplcon0 = 0x5000;
        for (vpos, active, expected) in [(40, false, true), (253, true, false)] {
            e.chipset.vpos = vpos;
            e.playfield.diw_active = active;
            let line = BitplaneLine::new();
            let bus = e.split_bus().1;
            for h in 40..44 {
                assert_eq!(
                    bus.reserved_slot(&line, h, true),
                    expected && h % 2 == 1,
                    "line {vpos}, slot {h}"
                );
            }
            assert_eq!(bus.playfield.diw_active, active);
        }
    }

    // Workbench 1.3D, fields 3753 and 3788. A MOVEM crosses from line
    // 43 into 44 while the Copper enables a two-plane hires display.
    #[test]
    fn spill_predicts_copper_mode_at_the_next_fetch_comparator() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 43;
        e.chipset.dmacon = 0x380;
        e.playfield.write_window(crate::custom::DIWSTRT, 0x2c81);
        e.playfield.write_window(crate::custom::DIWSTOP, 0x40c1);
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
            e.playfield.write_window(crate::custom::DIWSTRT, 0x1a81);
            e.playfield.write_window(crate::custom::DIWSTOP, 0x40c1);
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
