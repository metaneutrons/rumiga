// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Ordered work between two scanline boundaries.

use super::{
    DISPLAY_WIDTH, EARLY_VIDEO_SCANLINE_DUMP, Emulator, VideoScanlineSnapshot,
    snapshot_bitplane_words, translate_amiga_keycode,
};
use crate::memory::{CpuBus, RESET_FETCH_CLOCKS};
use crate::{chipset::HPOS_MAX, copper::CopperAction, custom, playfield, sprites::SpriteEngine};
use m68k::{NoOpHleHandler, StepResult};

const CYCLES_PER_LINE: u32 = crate::events::LINE_CLOCKS as u32 * 2;

fn horizontal_position(clocks: u32) -> u16 {
    u16::try_from(clocks / 2).unwrap_or(HPOS_MAX).min(HPOS_MAX)
}

impl Emulator {
    /// Execute one scanline worth of emulation.
    pub fn run_scanline(&mut self) {
        self.run_scanline_observed(&mut |_, _| {});
    }

    pub(super) fn run_scanline_observed(&mut self, observe: &mut impl FnMut(&Self, u64)) {
        self.audio.filter_active = (self.memory.cia_a_pra & 2) != 0;
        self.chipset.hpos = horizontal_position(self.cpu_lead);
        self.sync_readable_regs();
        self.transmit_key();
        self.copper_writes.clear();
        self.run_cpu_budget(observe);
        self.sync_playfield();
        self.render_line(self.chipset.vpos);
        let vertical_blank = self.chipset.advance_scanline();
        // Sample LACE before the Copper can change BPLCON0 on line zero.
        if vertical_blank && self.playfield.bplcon0 & 4 != 0 {
            self.chipset.long_field = !self.chipset.long_field;
        }
        self.memory.cia.get_mut().cia_b.tick_tod();
        self.tick_drive();

        // Floppy DMA: advance the selected drive according to the configured speed.
        if self.chipset.dmaen(crate::custom::DMA_DISK) {
            let cycles = self.floppy.dma_word_cycles_for_scanline();
            self.run_floppy_dma_cycles(cycles);
        }

        if vertical_blank {
            self.begin_vertical_blank();
        }
        // Sync INTREQR/INTENAR so the CPU reads correct values in interrupt handlers
        self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq;
        self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena;
        self.update_interrupt_level();
    }

    fn update_interrupt_level(&mut self) {
        self.cpu.int_level = self.chipset.cpu_level(
            0,
            self.memory.cia.get_mut().delayed_interrupts() | self.blitter.delayed_interrupt(),
            u64::from(self.chipset.hpos) * 2,
        );
    }

    fn run_cpu_budget(&mut self, observe: &mut impl FnMut(&Self, u64)) {
        let mut cycles_used = self.cpu_lead;
        self.run_copper(0, cycles_used);
        let mut handler = NoOpHleHandler;
        let mut vblank = self.chipset.vpos == 0;
        while cycles_used < CYCLES_PER_LINE {
            // FS-UAE custom.cpp: OCS VERTB follows line zero by one colour clock.
            if vblank && cycles_used >= 2 {
                self.chipset.intreq |= custom::INT_VERTB;
                vblank = false;
            }
            self.process_gayle_ide_interrupts();

            // Sync interrupt registers so CPU reads see current state
            self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq & 0x7FFF;
            self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena & 0x7FFF;

            self.update_interrupt_level();

            let now = self.total_cycles + u64::from(cycles_used);
            let clock = now + RESET_FETCH_CLOCKS;
            if self.cpu.is_stopped() && !self.cpu.check_interrupts() {
                // STOP still samples interrupts. Advance to the next colour
                // clock while unmasked sources can wake this CPU.
                let idle = if self.cpu.int_mask == 0x0700 && !vblank && !self.copper.enabled {
                    CYCLES_PER_LINE - cycles_used
                } else {
                    2.min(CYCLES_PER_LINE - cycles_used)
                };
                self.chipset.intreq |= self
                    .memory
                    .cia
                    .get_mut()
                    .advance(clock, clock + u64::from(idle));
                if self.blitter.active() {
                    self.chipset.intreq |= self.memory.advance_blitter(
                        &mut self.blitter,
                        &self.chipset,
                        self.playfield.dma_slots(&self.chipset),
                        cycles_used,
                        idle,
                    );
                }
                self.run_copper(cycles_used, cycles_used + idle);
                cycles_used += idle;
                self.chipset.hpos = horizontal_position(cycles_used);
                continue;
            }

            observe(self, now);
            self.write_trace_line();
            let display = self.playfield.dma_slots(&self.chipset);
            let mut bus = CpuBus::new(
                &mut self.memory,
                &mut self.chipset,
                &mut self.blitter,
                &self.copper,
                display,
                clock,
                self.cpu.prefetch_count == 0,
            );
            let step = self.cpu.step_with_hle_handler(&mut bus, &mut handler);
            let nominal = match step {
                StepResult::Ok { cycles } if cycles > 0 => cycles.unsigned_abs(),
                _ => CYCLES_PER_LINE - cycles_used,
            };
            let (elapsed, interrupts) = bus.finish(nominal);
            // A transfer in this instruction may already have sampled or
            // acknowledged VERTB. Do not generate the edge a second time.
            if interrupts & custom::INT_VERTB != 0 {
                vblank = false;
            }
            self.chipset.intreq |= interrupts;
            self.run_copper(cycles_used, cycles_used + elapsed);
            cycles_used += elapsed;
            // Update HPOS based on cycles consumed (2 CPU cycles = 1 color clock)
            self.chipset.hpos = horizontal_position(cycles_used);
            // Sync beam position so CPU reads of VHPOSR see advancing hpos
            self.memory.custom_regs[(custom::VHPOSR / 2) as usize] =
                self.chipset.read_register(custom::VHPOSR);
            self.dispatch_guest_writes();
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
            let prb = self.memory.cia.borrow().cia_b.prb;
            self.floppy.disk_select(prb);
            self.update_disk_status();
        }
    }

    fn run_copper(&mut self, from: u32, to: u32) {
        // A Copper MOVE takes effect at its beam position. Keep the colour
        // changes for the pixel loop, including the bank selected at the MOVE.
        if self.copper.enabled {
            // FS-UAE update_copper: one word every other colour clock.
            // Leave the final strobe slot to Agnus.
            let vpos = self.chipset.vpos;
            for clock in (from.next_multiple_of(4)..to.min(CYCLES_PER_LINE - 2)).step_by(4) {
                if !self.copper.enabled || self.copper.state == crate::copper::CopperExecState::Idle
                {
                    break;
                }
                let h = horizontal_position(clock);
                if self.playfield.dma_slots(&self.chipset).occupies(h) {
                    continue;
                }
                let Some(CopperAction::WriteRegister { offset, value }) =
                    self.copper
                        .dma_slot(self.memory.chip_ram(), vpos, h, self.blitter.busy)
                else {
                    continue;
                };
                self.memory.custom_regs[usize::from(offset / 2)] = value;
                if offset == custom::BPLCON0 {
                    self.chipset.external_sync(value, u64::from(h));
                }
                if (custom::COLOR00..=custom::COLOR31).contains(&offset) {
                    self.chipset.write_register(offset, value);
                    self.copper_writes.push(playfield::PaletteWrite {
                        hpos: h,
                        index: usize::from((offset - custom::COLOR00) / 2),
                        value,
                        bplcon3: self.playfield.bplcon3,
                    });
                } else {
                    self.dispatch_register_write(offset, value);
                }
            }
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

    fn render_line(&mut self, vpos: u16) {
        // Render this scanline AFTER copper sets up registers for this line.
        let bitplane_dma = self.playfield.dma_line(&self.chipset);
        let num_planes = self.playfield.num_planes();
        let active_height = self.active_height();
        let framebuffer_line = vpos
            .checked_sub(self.video_standard().first_visible_line())
            .filter(|line| *line < active_height);
        if let Some(framebuffer_line) = framebuffer_line {
            let saved_bplcon0 = self.playfield.bplcon0;
            if bitplane_dma && num_planes > 0 {
                self.capture_line(vpos, framebuffer_line, num_planes);
            }
            let chip_ram = self.memory.chip_ram();
            if !bitplane_dma {
                self.playfield.bplcon0 = 0;
            }

            let mut line_buffer = [0u16; DISPLAY_WIDTH];
            self.playfield.render_with_palette(
                vpos,
                chip_ram,
                &mut line_buffer,
                &self.copper_writes,
            );
            self.playfield.bplcon0 = saved_bplcon0;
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
            if bitplane_dma {
                self.playfield.finish_fetches(self.memory.chip_ram(), 0);
            }
            for write in &self.copper_writes {
                self.playfield.apply_palette_write(*write);
            }
        }
        if bitplane_dma {
            self.apply_modulos(num_planes.min(6));
        }
    }

    fn capture_line(&mut self, vpos: u16, framebuffer_line: u16, num_planes: usize) {
        let chip_ram = self.memory.chip_ram();
        let (hstart, hstop, vstart, vstop) = self.playfield.display_window();
        let bplpt = self.playfield.bplpt;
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
            bplpt,
            bitplane_words: snapshot_bitplane_words(chip_ram, bplpt, num_planes),
            num_planes,
        };
        if self.early_video_scanlines.len() < EARLY_VIDEO_SCANLINE_DUMP {
            self.early_video_scanlines.push(snapshot);
        }
        self.first_video_scanline.get_or_insert(snapshot);
        self.last_video_scanline = Some(snapshot);
    }

    fn render_sprites(&mut self, vpos: u16, line_buffer: &mut [u16]) {
        let chip_ram = self.memory.chip_ram();
        for i in 0..self.sprites.sprites.len() {
            let sprite = &self.sprites.sprites[i];
            let was_active = sprite.active;
            if !was_active {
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
            self.sprites.fetch_data(i, chip_ram, self.playfield.fmode);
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
            if was_active && vpos + 1 == SpriteEngine::vstop(&self.sprites.sprites[i]) {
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

    fn tick_drive(&mut self) {
        // Tick floppy drive spin-up delays and update status
        self.floppy.tick_scanline();
        self.update_disk_status();

        // Approximate the index pulse once per frame for a spinning disk.
        if self.floppy.any_drive_selected()
            && self.floppy.motor_on()
            && self.floppy.has_disk()
            && self.chipset.vpos == 0
        {
            let mut cia = self.memory.cia.borrow_mut();
            cia.cia_b.set_flag();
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
        // CIA-A TOD clocked by VSync (once per frame)
        let cia = self.memory.cia.get_mut();
        cia.vsync(self.total_cycles + RESET_FETCH_CLOCKS);
        cia.cia_a.tick_tod();
        // Reset mouse deltas at frame boundary
        self.mouse_dx = 0;
        self.mouse_dy = 0;
    }
}
