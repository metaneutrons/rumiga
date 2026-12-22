// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Ordered work between two scanline boundaries.

use super::{
    CustomBus, DISPLAY_WIDTH, EARLY_VIDEO_SCANLINE_DUMP, Emulator, VideoScanlineSnapshot,
    translate_amiga_keycode,
};
use crate::events::EventType;
use crate::memory::{CpuBus, RESET_FETCH_CLOCKS};
use crate::{chipset::HPOS_MAX, custom, playfield, sprites::SpriteEngine};
use m68k::{NoOpHleHandler, StepResult};

const CYCLES_PER_LINE: u32 = crate::events::LINE_CLOCKS as u32 * 2;

fn horizontal_position(clocks: u32) -> u16 {
    u16::try_from(clocks / 2).unwrap_or(HPOS_MAX).min(HPOS_MAX)
}

impl CustomBus<'_> {
    pub(super) fn field_boundary(&self) -> super::FieldBoundary {
        super::FieldBoundary {
            intena: self.memory.read_custom_reg(custom::INTENAR),
            intreq: self.memory.read_custom_reg(custom::INTREQR),
            dmacon: self.chipset.dmacon,
            lists: [self.copper.cop1lc, self.copper.cop2lc],
            copper_pc: self.copper.pc,
        }
    }

    pub(crate) fn clock_disk(&mut self, h: u16) {
        if self.floppy.timed_read() {
            if self.floppy.rotate(
                h,
                self.chipset.vpos,
                self.chipset.dmaen(custom::DMA_DISK),
                self.memory.read_custom_reg(custom::ADKCONR) & 0x400 != 0,
            ) {
                self.memory.cia.get_mut().cia_b.set_flag();
            }
            self.memory.dskbytr.set(self.floppy.dskbytr_val);
        }
    }

    // FS-UAE 3.2.35 hsync_handler_post schedules CIAA_tod_inc within
    // the first CPU clock of the sync-end line. A transfer may cross
    // that edge before the instruction retires and vpos advances.
    pub(crate) fn advance_devices(
        &mut self,
        line: &mut playfield::BitplaneLine,
        clock: u64,
        clocks: core::ops::Range<u32>,
    ) -> u16 {
        // A CPU instruction can cross HSYNC and consume a disk slot
        // before the scanline runner catches up. Grant the FIFO once.
        let mut requests = if clocks.start < CYCLES_PER_LINE && clocks.end >= CYCLES_PER_LINE {
            let previous = self.advance_dma(line, clocks.start, CYCLES_PER_LINE, true);
            if self.chipset.last_field_line() {
                // INTENAR reflects the actual data strobe. The chipset
                // applies the queued CPU write at instruction retirement.
                line.boundary = Some(self.field_boundary());
            }
            self.clock_disk(crate::events::LINE_CLOCKS);
            previous | self.advance_dma(line, CYCLES_PER_LINE, clocks.end, true)
        } else {
            self.advance_dma(line, clocks.start, clocks.end, true)
        };
        requests |= self.floppy.take_interrupts();
        if let Some(edge) = self.chipset.vertb_clock()
            && clocks.start < edge
            && edge <= clocks.end
        {
            requests |= custom::INT_VERTB;
        }
        let cia = self.memory.cia.get_mut();
        let sync_end = self.chipset.video_standard().vsync_end_line();
        if let Some(lines) = sync_end.checked_sub(self.chipset.vpos)
            && clocks.contains(&(u32::from(lines) * CYCLES_PER_LINE))
            && self.chipset.sync_latch.is_none()
        {
            cia.cia_a.tick_tod();
        }
        let end = clock + u64::from(clocks.end - clocks.start);
        // FS-UAE CIA_vsync_prehandler changes the E-clock reference at
        // the field edge, even if a CPU transfer starts on that edge.
        if self.chipset.last_field_line()
            && clocks.start < CYCLES_PER_LINE
            && clocks.end >= CYCLES_PER_LINE
        {
            let edge = clock + u64::from(CYCLES_PER_LINE - clocks.start);
            requests |= cia.advance(clock, edge);
            cia.sync_bus(edge);
            requests | cia.advance(edge, end)
        } else {
            requests | cia.advance(clock, end)
        }
    }
}

impl Emulator {
    /// Execute one scanline worth of emulation.
    pub fn run_scanline(&mut self) {
        self.run_scanline_observed(&mut |_, _| {});
    }

    pub(super) fn run_scanline_observed(
        &mut self,
        observe: &mut impl FnMut(&Self, u64),
    ) -> Option<super::FieldBoundary> {
        self.audio.filter_active = (self.memory.cia_a_pra & 2) != 0;
        self.chipset.hpos = horizontal_position(self.cpu_lead);
        if self.chipset.vpos == 0 && self.events.take_due(EventType::VSync) {
            self.chipset.intreq |= custom::INT_VERTB;
        }
        self.sync_readable_regs();
        self.transmit_key();
        self.copper_writes.clear();
        let mut line = playfield::BitplaneLine::new();
        self.run_cpu_budget(observe, &mut line);
        self.sync_playfield();
        self.render_line(self.chipset.vpos, &mut line);
        self.playfield.diw_active = self.playfield.vertical_window(&self.chipset);
        let vertical_blank = self.chipset.advance_scanline();
        // Sample LACE before the Copper can change BPLCON0 on line zero.
        if vertical_blank && self.playfield.bplcon0 & 4 != 0 {
            self.chipset.long_field = !self.chipset.long_field;
        }
        self.memory.cia.get_mut().cia_b.tick_tod();
        self.floppy.tick_scanline();
        self.update_disk_status();

        // Floppy DMA: advance the selected drive according to the configured speed.
        if !self.floppy.timed_read() && self.chipset.dmaen(crate::custom::DMA_DISK) {
            let cycles = self.floppy.dma_word_cycles_for_scanline();
            self.run_floppy_dma_cycles(cycles);
        }

        if vertical_blank {
            self.floppy.vsync();
            self.begin_vertical_blank();
        }
        // Sync INTREQR/INTENAR so the CPU reads correct values in interrupt handlers
        self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq;
        self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena;
        self.update_interrupt_level();
        line.boundary
    }

    fn update_interrupt_level(&mut self) {
        // A running, timed CPU retains the last IPL sample until a bus
        // poll replaces it. STOP and untimed CPUs need the live pins.
        if self.memory.timed_cpu_bus() && !self.cpu.is_stopped() {
            return;
        }
        let level = self.chipset.cpu_level(
            0,
            self.memory.cia.get_mut().delayed_interrupts()
                | self.blitter.delayed_interrupt()
                | self.floppy.delayed_interrupt(),
            u64::from(self.chipset.hpos) * 2,
        );
        self.cpu.set_irq(level);
    }

    fn run_cpu_budget(
        &mut self,
        observe: &mut impl FnMut(&Self, u64),
        line: &mut playfield::BitplaneLine,
    ) {
        let mut cycles_used = self.cpu_lead;
        self.split_bus().1.advance_dma(line, 0, cycles_used, false);
        let mut handler = NoOpHleHandler;
        while cycles_used < CYCLES_PER_LINE {
            self.process_gayle_ide_interrupts();

            // Sync interrupt registers so CPU reads see current state
            self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq & 0x7FFF;
            self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena & 0x7FFF;

            self.update_interrupt_level();

            let now = self.total_cycles + u64::from(cycles_used);
            let clock = now + RESET_FETCH_CLOCKS;
            let stopped = self.cpu.is_stopped();
            let idle = stopped && !self.cpu.check_interrupts();
            let (elapsed, interrupts) = if idle {
                // FS-UAE do_specialties polls every two colour clocks.
                // Carry the whole interval across HSYNC like a CPU step.
                let clocks = if self.cpu.int_mask == 0x0700 && !self.copper.enabled {
                    CYCLES_PER_LINE - cycles_used
                } else if self.memory.timed_cpu_bus() {
                    4
                } else {
                    2.min(CYCLES_PER_LINE - cycles_used)
                };
                let requests = self.split_bus().1.advance_devices(
                    line,
                    clock,
                    cycles_used..cycles_used + clocks,
                );
                (clocks, requests)
            } else {
                observe(self, now);
                self.write_trace_line();
                let (cpu, devices) = self.split_bus();
                // STOP empties the queue, but waking starts with exception
                // entry. There is no initial opcode refill to discount.
                let refill_opcode = cpu.prefetch_count == 0 && !stopped;
                let mut bus = CpuBus::new(devices, line, clock, refill_opcode);
                let step = cpu.step_with_hle_handler(&mut bus, &mut handler);
                let nominal = match step {
                    StepResult::Ok { cycles } if cycles > 0 => cycles.unsigned_abs(),
                    _ => CYCLES_PER_LINE - cycles_used,
                };
                bus.finish(nominal)
            };
            let crossed_vertb = interrupts & custom::INT_VERTB != 0
                && self.chipset.last_field_line()
                && self.chipset.intreq & custom::INT_VERTB == 0;
            self.chipset.intreq |= interrupts;
            cycles_used += elapsed;
            // Update HPOS based on cycles consumed (2 CPU cycles = 1 color clock)
            self.chipset.hpos = horizontal_position(cycles_used);
            if !idle {
                self.memory.custom_regs[(custom::VHPOSR / 2) as usize] =
                    self.chipset.read_register(custom::VHPOSR);
                self.dispatch_guest_writes();
            }
            // The step has crossed the next field's VERTB edge. Publish it
            // when the raster catches up, unless this step acknowledged it.
            if crossed_vertb && self.chipset.intreq & custom::INT_VERTB != 0 {
                self.chipset.intreq &= !custom::INT_VERTB;
                self.events.schedule(EventType::VSync, 0);
            }
        }
        // The beam advances one line even if the last instruction spilled
        // into the next. Charge the spill before issuing another instruction.
        self.cpu_lead = cycles_used - CYCLES_PER_LINE;
        self.total_cycles += u64::from(CYCLES_PER_LINE);
    }

    fn dispatch_guest_writes(&mut self) {
        // Dispatch register writes immediately. The buffer is moved out so the drain
        // of the memory log does not overlap the dispatch calls, then put back with
        // its capacity, which is what keeps this loop allocation-free.
        let mut writes = core::mem::take(&mut self.guest_reg_writes);
        writes.clear();
        writes.extend(self.memory.drain_reg_writes());
        #[allow(
            clippy::iter_with_drain,
            reason = "into_iter would consume the buffer and reintroduce the per-scanline allocation this retains"
        )]
        for (offset, value) in writes.drain(..) {
            self.dispatch_register_write(offset, value);
        }
        self.guest_reg_writes = writes;
        // Handle CIA-B PRB writes (disk drive selection/motor/step)
        if self.memory.cia_b_prb_dirty {
            self.memory.cia_b_prb_dirty = false;
            if !self.memory.timed_cpu_bus() {
                let prb = self.memory.cia.get_mut().cia_b.prb;
                self.floppy.select_at(prb, self.chipset.vpos);
            }
            self.update_disk_status();
        }
    }

    fn sync_playfield(&mut self) {
        // Sync playfield state from shadow registers (copper has updated them)
        let regs = &self.memory.custom_regs;
        self.playfield.bplcon0 = regs[(custom::BPLCON0 / 2) as usize];
        self.playfield.bplcon1 = regs[(custom::BPLCON1 / 2) as usize];
        self.playfield.bplcon2 = regs[(custom::BPLCON2 / 2) as usize];
        self.playfield.diwstrt = regs[(custom::DIWSTRT / 2) as usize];
        self.playfield.diwstop = regs[(custom::DIWSTOP / 2) as usize];
        self.playfield.diwhigh = regs[(custom::DIWHIGH / 2) as usize];
        self.playfield.ddfstrt = regs[(custom::DDFSTRT / 2) as usize];
        self.playfield.ddfstop = regs[(custom::DDFSTOP / 2) as usize];
    }

    fn render_line(&mut self, vpos: u16, line: &mut playfield::BitplaneLine) {
        // Preserve the untimed path for non-OCS modes only.
        if line.planes == 0
            && !self.playfield.ocs_fetch_mode()
            && self.playfield.dma_line(&self.chipset)
        {
            line.fetch_untimed(&mut self.playfield, self.memory.chip_ram());
            self.apply_modulos(line.planes.min(6));
        }
        let active_height = self.active_height();
        let framebuffer_line = vpos
            .checked_sub(self.video_standard().first_visible_line())
            .filter(|line| *line < active_height);
        if let Some(framebuffer_line) = framebuffer_line {
            if line.planes > 0 {
                self.capture_line(vpos, framebuffer_line, line);
            }
            let mut line_buffer = [0u16; DISPLAY_WIDTH];
            self.playfield
                .render_with_palette(line, &mut line_buffer, &self.copper_writes);
            if self.chipset.dmaen(custom::DMA_SPRITE) {
                self.render_sprites(vpos, &mut line_buffer);
            }
            let offset = usize::from(framebuffer_line) * DISPLAY_WIDTH;
            self.framebuffer[offset..offset + DISPLAY_WIDTH].copy_from_slice(&line_buffer);
            if self.chipset.last_field_line() {
                // A fixed-size buffer can outlive a long field. Pad the
                // unused rows with the final border instead of stale pixels.
                let end = usize::from(active_height) * DISPLAY_WIDTH;
                for row in self.framebuffer[offset + DISPLAY_WIDTH..end]
                    .as_chunks_mut::<DISPLAY_WIDTH>()
                    .0
                {
                    row.copy_from_slice(&line_buffer);
                }
            }
        } else {
            for write in &self.copper_writes {
                self.playfield.apply_palette_write(*write);
            }
        }
    }

    fn capture_line(&mut self, vpos: u16, framebuffer_line: u16, line: &playfield::BitplaneLine) {
        let (hstart, hstop, vstart, vstop) = self.playfield.display_window();
        let snapshot = VideoScanlineSnapshot {
            vpos,
            framebuffer_line,
            hstart,
            hstop,
            vstart,
            vstop,
            bplcon0: self.playfield.bplcon0,
            bplcon1: self.playfield.bplcon1,
            ddfstrt: self.playfield.ddfstrt,
            ddfstop: self.playfield.ddfstop,
            bpl1mod: self.memory.custom_regs[(custom::BPL1MOD / 2) as usize],
            bpl2mod: self.memory.custom_regs[(custom::BPL2MOD / 2) as usize],
            bplpt: line.pointers,
            bitplane_words: core::array::from_fn(|plane| {
                core::array::from_fn(|word| line.words[word][plane])
            }),
            num_planes: line.planes,
        };
        if self.early_video_scanlines.len() < EARLY_VIDEO_SCANLINE_DUMP {
            self.early_video_scanlines.push(snapshot);
        }
        self.first_video_scanline.get_or_insert(snapshot);
        self.last_video_scanline = Some(snapshot);
    }

    fn render_sprites(&mut self, vpos: u16, line_buffer: &mut [u16]) {
        let chip_ram = self.memory.chip_ram();
        let timed = self.memory.timed_cpu_bus();
        for i in 0..self.sprites.sprites.len() {
            let sprite = &self.sprites.sprites[i];
            let was_active = sprite.active;
            if !timed && !was_active {
                if !sprite.armed {
                    self.sprites.fetch_data(i, chip_ram, self.playfield.fmode);
                    self.sprites.sprites[i].armed = true;
                    continue;
                }
                if vpos != SpriteEngine::vstart(sprite) {
                    continue;
                }
                self.sprites.sprites[i].active = true;
            }
            if !timed {
                self.sprites.fetch_data(i, chip_ram, self.playfield.fmode);
            }
            self.sprites.render_into_line(
                line_buffer,
                &self.playfield.color_aga,
                &self.playfield.color,
                i,
                playfield::DISPLAY_LEFT_HPOS,
                2,
                self.playfield.bplcon4,
                self.playfield.fmode,
            );
            // Deactivate at vstop
            if !timed && was_active && vpos + 1 == SpriteEngine::vstop(&self.sprites.sprites[i]) {
                self.sprites.sprites[i].active = false;
                self.sprites.sprites[i].armed = false;
            }
        }
    }

    #[allow(clippy::cast_possible_wrap)]
    fn apply_modulos(&mut self, num_planes: usize) {
        let bpl1mod = self.memory.custom_regs[(custom::BPL1MOD / 2) as usize] as i16;
        let bpl2mod = self.memory.custom_regs[(custom::BPL2MOD / 2) as usize] as i16;
        for (i, pointer) in self.playfield.bplpt[..num_planes].iter_mut().enumerate() {
            let modulo = if i % 2 == 0 { bpl1mod } else { bpl2mod };
            *pointer = pointer.wrapping_add_signed(i32::from(modulo));
        }
    }

    fn transmit_key(&mut self) {
        // FS-UAE CIA_hsync_posthandler uses a continuous line counter,
        // including line zero at power-on, independently of field length.
        if !(self.total_cycles / u64::from(CYCLES_PER_LINE)).is_multiple_of(16) {
            return;
        }
        let cia = self.memory.cia.get_mut();
        if cia.keyboard_retry != 0 {
            return;
        }
        let byte = match cia.keyboard_startup {
            0 => 0, // resync
            1 => translate_amiga_keycode(0xfd),
            2 => translate_amiga_keycode(0xfe),
            _ => {
                let Some((code, pressed)) = self.key_events.pop() else {
                    return;
                };
                translate_amiga_keycode(if pressed { code } else { code | 0x80 })
            }
        };
        cia.keyboard_startup = (cia.keyboard_startup + 1).min(3);
        // The instruction spanning HSYNC already advanced the other CIA
        // sources through the overrun. Age only a newly raised serial edge.
        let pending = cia.cia_a.irq_delay != 0;
        cia.send_keyboard_byte(byte);
        if !pending
            && cia.cia_a.irq_delay != 0
            && cia
                .cia_a
                .advance_irq(u8::try_from(self.cpu_lead).unwrap_or(u8::MAX))
        {
            self.chipset.intreq |= custom::INT_PORTS;
        }
    }

    fn begin_vertical_blank(&mut self) {
        self.copper.restart_vertical_blank();
        self.frame_ready = true;
        // Reset sprites for new frame — they re-fetch pos/ctl from DMA
        for sprite in &mut self.sprites.sprites {
            sprite.active = false;
            sprite.armed = false;
        }
        self.memory.cia.get_mut().vsync();
        // Reset mouse deltas at frame boundary
        self.mouse_dx = 0;
        self.mouse_dy = 0;
    }
}

#[cfg(test)]
mod interrupt_tests {
    use super::*;
    use crate::memory::MemoryConfig;
    use m68k::AddressBus;

    // FS-UAE 3.2.35 send_intreq_do calls rethink_cias three colour
    // clocks after the data strobe. An uncleared CIA still drives Paula.
    #[test]
    fn held_cia_reasserts_after_the_intreq_write_delay() {
        for (elapsed, held, expected) in [(6, true, 0), (8, true, custom::INT_PORTS), (8, false, 0)]
        {
            let mut e = Emulator::new(MemoryConfig::a500());
            e.memory.cia.get_mut().cia_a.icr_ir = held;
            e.chipset.intreq = custom::INT_PORTS | custom::INT_VERTB;
            let mut line = playfield::BitplaneLine::new();
            let mut bus = CpuBus::new(e.split_bus().1, &mut line, RESET_FETCH_CLOCKS, false);
            bus.write_word(0xdf_f09c, custom::INT_PORTS | custom::INT_VERTB);
            let (_, requests) = bus.finish(elapsed);
            e.chipset.intreq |= requests;
            e.dispatch_guest_writes();
            assert_eq!(e.chipset.intreq, expected);
        }
    }
}
