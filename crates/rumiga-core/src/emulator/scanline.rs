// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Ordered work between two scanline boundaries.

use super::{
    CustomBus, DISPLAY_WIDTH, EARLY_VIDEO_SCANLINE_DUMP, Emulator, VideoScanlineSnapshot,
    translate_amiga_keycode,
};
use crate::events::EventType;
use crate::memory::{CpuBus, RESET_FETCH_CLOCKS};
use crate::sprites::SpritePixel;
use crate::{custom, playfield, sprites::SpriteEngine};
use m68k::{NoOpHleHandler, StepResult};

#[cfg(test)]
const CYCLES_PER_LINE: u32 = crate::events::LINE_CLOCKS as u32 * 2;

fn horizontal_position(clocks: u32, line: u16) -> u16 {
    u16::try_from(clocks / 2).unwrap_or(line).min(line - 1)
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

    /// Clock the drive up to a colour clock counted from the current line.
    pub(crate) fn clock_disk_at(&mut self, slots: u64) {
        let (lines, h) = self.chipset.locate(slots);
        self.clock_disk(h, self.chipset.line_slots(lines));
    }

    fn clock_disk(&mut self, h: u16, line: u16) {
        if h == line {
            self.floppy.tick_scanline();
            self.update_disk_status();
        }
        if self.floppy.timed_read() {
            if self.floppy.rotate(
                h,
                line,
                self.chipset.vpos,
                self.chipset.dmaen(custom::DMA_DISK),
                self.memory.read_custom_reg(custom::ADKCONR) & 0x400 != 0,
            ) {
                self.memory.cia.get_mut().cia_b.set_flag();
            }
            self.memory.dskbytr.set(self.floppy.dskbytr_val);
        }
    }

    // Disk events are relative to the drive's current line. A transfer
    // spanning HSYNC can see a sync mark before the next CPU dispatch.
    fn disk_sync_until(&mut self, line: &mut playfield::BitplaneLine, end: u32, base: u16) -> u16 {
        let mut sync = 0;
        let length = self.chipset.line_slots(u64::from(base != 0));
        while let Some(h) = line.disk_sync
            && u32::from(h) * 2 <= end
        {
            self.clock_disk(h - base, length);
            line.disk_sync = self.floppy.sync_slot(length).map(|slot| base + slot);
            sync = custom::INT_DSKSYN;
        }
        sync
    }

    fn advance_line_dma(
        &mut self,
        line: &mut playfield::BitplaneLine,
        clocks: &core::ops::Range<u32>,
    ) -> u16 {
        let slots = self.chipset.line_slots(0);
        let length = u32::from(slots) * 2;
        let mut sync = self.disk_sync_until(line, clocks.end.min(length), 0);
        // A CPU instruction can cross HSYNC and consume a disk slot
        // before the scanline runner catches up. Grant the FIFO once.
        let requests = if clocks.start < length && clocks.end >= length {
            let mut previous = self.advance_dma(line, clocks.start, length, true);
            // FS-UAE DISK_hsync precedes the field callback. DMA can
            // shift the final bit of DSKSYNC on the last line.
            self.clock_disk(slots, slots);
            previous |= self.floppy.take_interrupts();
            if self.chipset.last_field_line() {
                // INTENAR reflects the actual data strobe. The chipset
                // applies the queued CPU write at instruction retirement.
                let mut boundary = self.field_boundary();
                boundary.intreq |= previous | sync;
                line.boundary = Some(boundary);
            }
            self.audio.hsync();
            line.disk_sync = self
                .floppy
                .sync_slot(self.chipset.line_slots(1))
                .map(|h| slots + h);
            previous | self.advance_past_vsync(line, length..clocks.end, previous | sync)
        } else {
            self.advance_past_vsync(line, clocks.clone(), sync)
        };
        if clocks.end > length {
            sync |= self.disk_sync_until(line, clocks.end, slots);
        }
        // dmal_func drains the disk FIFO on the grant edge. An
        // instruction can retire on that edge, before the next DMA step.
        // disk_slot excludes words already drained in this scanline.
        if self.floppy.has_grants() && clocks.end.is_multiple_of(2) {
            let slot = self.chipset.locate(u64::from(clocks.end / 2)).1;
            if self.floppy.disk_slot(slot) {
                self.floppy.drain_word(self.memory.chip_ram_mut());
            }
        }
        requests | sync | self.floppy.take_interrupts()
    }

    // The CPU can wait for a blit from an earlier line until the next
    // field. The scanline runner still catches up with the Copper, so it
    // takes the sample at VSYNC. Note which devices raised a request later.
    fn advance_past_vsync(
        &mut self,
        line: &mut playfield::BitplaneLine,
        clocks: core::ops::Range<u32>,
        pending: u16,
    ) -> u16 {
        let edge = self.chipset.span(self.chipset.lines_to_vsync()) * 2;
        let split = edge.clamp(clocks.start, clocks.end);
        let requests = self.advance_dma(line, clocks.start, split, true);
        let late = self.advance_dma(line, split, clocks.end, true);
        line.late_requests |= late & !(self.chipset.intreq | pending | requests);
        requests | late
    }

    // FS-UAE 3.2.35 hsync_handler_post schedules CIAA_tod_inc within
    // the first CPU clock of the sync-end line. A transfer may cross
    // that edge before the instruction retires and vpos advances. A
    // blitter stall can start in the field before the sync-end line.
    pub(crate) fn advance_devices(
        &mut self,
        line: &mut playfield::BitplaneLine,
        clock: u64,
        clocks: core::ops::Range<u32>,
        phases: [u32; 2],
    ) -> u16 {
        let mut requests = self.advance_line_dma(line, &clocks);
        let edge = self.chipset.vertb_clock();
        if clocks.start < edge && edge <= clocks.end {
            requests |= custom::INT_VERTB;
        }
        // FS-UAE CIA_vsync_prehandler changes the E-clock reference at
        // the field edge, even if a CPU transfer starts on that edge.
        let vsync = edge - 2;
        if vsync != 0 && clocks.start < vsync && vsync <= clocks.end {
            self.memory
                .sync_cia_bus(clock + u64::from(vsync - clocks.start));
        }
        let cia = self.memory.cia.get_mut();
        let sync_end = self.chipset.raster().vsync_end_line();
        let lines = if self.chipset.vpos <= sync_end {
            sync_end - self.chipset.vpos
        } else {
            self.chipset.lines_to_vsync() + sync_end
        };
        if clocks.contains(&(self.chipset.span(lines) * 2)) && self.chipset.sync_latch.is_none() {
            cia.cia_a.tick_tod();
        }
        // The beam uses whole base clocks. CIA timers can tick in the
        // second half of one. Keep that offset at both ends of a step,
        // including a zero-base-clock step with a half-clock carry.
        let start = clock * 2 + u64::from(phases[0]);
        let end = (clock + u64::from(clocks.end - clocks.start)) * 2 + u64::from(phases[1]);
        let length = u32::from(self.chipset.line_slots(0)) * 2;
        if clocks.start < length && clocks.end >= length {
            let edge = (clock + u64::from(length - clocks.start)) * 2;
            requests |= cia.advance_ticks(start, edge);
            cia.cia_b.tick_tod();
            requests |= cia.advance_ticks(edge, end);
        } else {
            requests |= cia.advance_ticks(start, end);
        }
        // FS-UAE send_intreq_do rechecks the held CIA lines when
        // the INTREQ clear reaches Paula's internal interrupt latch.
        if self.chipset.aga && requests & (custom::INT_PORTS | custom::INT_EXTER) != 0 {
            for (until, _, changed) in self.chipset.ipl_writes {
                if end < until {
                    requests &=
                        !(changed & !self.chipset.intreq & (custom::INT_PORTS | custom::INT_EXTER));
                }
            }
        }
        requests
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
    ) -> (Option<super::FieldBoundary>, u16) {
        // CIA-A /LED is low while the power LED and the filter are on.
        let input = !self.memory.cia.get_mut().cia_a.ddra;
        self.audio.filter_active = (self.memory.cia_a_pra | input) & 2 == 0;
        self.chipset.hpos = horizontal_position(self.cpu_lead, self.chipset.line_slots(0));
        if self.chipset.vpos == 0 && self.events.take_due(EventType::VSync) {
            self.chipset.intreq |= custom::INT_VERTB;
        }
        if self.cpu_lead < self.line_length() && self.events.take_due(EventType::Blitter) {
            self.chipset.intreq |= custom::INT_BLIT;
        }
        self.sync_readable_regs();
        self.transmit_key();
        self.copper_writes.clear();
        let mut line = playfield::BitplaneLine::new();
        line.slots = self.chipset.line_slots(0);
        self.run_cpu_budget(observe, &mut line);
        self.sync_playfield();
        self.render_line(self.chipset.vpos, &mut line);
        self.playfield.diw_active = self.playfield.vertical_window(&self.chipset);
        let vertical_blank = self.chipset.advance_scanline();
        if vertical_blank {
            let long = self.chipset.long_field;
            self.shown_field = Some(super::ShownField {
                raster: self.chipset.raster(),
                long,
                interlaced: self.shown_field.is_some_and(|field| field.long != long),
            });
        }
        // Sample LACE before the Copper can change BPLCON0 on line zero.
        if vertical_blank && self.playfield.bplcon0 & 4 != 0 {
            self.chipset.long_field = !self.chipset.long_field;
        }

        // Floppy DMA: advance the selected drive according to the configured speed.
        if !self.floppy.timed_read() && self.chipset.dmaen(crate::custom::DMA_DISK) {
            let cycles = self.floppy.dma_word_cycles_for_scanline();
            self.run_floppy_dma_cycles(cycles);
        }

        if vertical_blank {
            self.chipset.latch_raster();
            self.floppy.vsync();
            self.begin_vertical_blank();
        }
        // Sync INTREQR/INTENAR so the CPU reads correct values in interrupt handlers
        self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq;
        self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena;
        self.update_interrupt_level(self.total_cycles + u64::from(self.cpu_lead));
        (line.boundary, line.late_requests)
    }

    fn line_length(&self) -> u32 {
        u32::from(self.chipset.line_slots(0)) * 2
    }

    fn update_interrupt_level(&mut self, now: u64) {
        if self.chipset.ipl_writes[0].0 != 0 {
            self.chipset
                .advance_ipl((now + RESET_FETCH_CLOCKS) * 2 + u64::from(self.cpu_clock.phase));
        }
        // A running, timed CPU retains the last IPL sample until a bus
        // poll replaces it. STOP and untimed CPUs need the live pins.
        if self.memory.timed_cpu_bus() && !self.cpu.is_stopped() {
            return;
        }
        let clock = u64::from(self.chipset.hpos) * 2;
        let phase = self.cpu_clock.phase;
        let level = self.split_bus().1.cpu_level(0, clock, phase, None);
        self.cpu.set_irq(level);
    }

    fn run_cpu_budget(
        &mut self,
        observe: &mut impl FnMut(&Self, u64),
        line: &mut playfield::BitplaneLine,
    ) {
        let slots = self.chipset.line_slots(0);
        let length = self.line_length();
        let mut cycles_used = self.cpu_lead;
        line.disk_sync = self.floppy.sync_slot(slots);
        self.split_bus().1.advance_dma(line, 0, cycles_used, false);
        // A blitter stall can consume a whole additional scanline. No CPU
        // step crosses this HSYNC, so advance_devices cannot clock the drive.
        if cycles_used >= length {
            self.memory.cia.get_mut().cia_b.tick_tod();
            self.split_bus().1.clock_disk(slots, slots);
        }
        // The CPU and blitter share the committed RAM. Keep the old
        // words for display fetches until the raster catches up.
        if cycles_used <= length {
            self.blitter.finish_spill();
        }
        while cycles_used < length {
            self.process_gayle_ide_interrupts();

            // Sync interrupt registers so CPU reads see current state
            self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq & 0x7FFF;
            self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena & 0x7FFF;

            let now = self.total_cycles + u64::from(cycles_used);
            self.update_interrupt_level(now);
            let clock = now + RESET_FETCH_CLOCKS;
            let stopped = self.cpu.is_stopped();
            let idle = stopped && !self.cpu.check_interrupts();
            let (elapsed, interrupts) = if idle {
                self.idle_cpu(line, clock, cycles_used)
            } else {
                observe(self, self.cpu_clock.timestamp(now));
                self.write_trace_line();
                self.run_cpu_step(line, clock, length - cycles_used)
            };
            cycles_used += elapsed;
            self.finish_cpu_step(line, cycles_used, interrupts, idle);
        }
        // The beam advances one line even if the last instruction spilled
        // into the next. Charge the spill before issuing another instruction.
        // Only a new CPU step can have added writes. Index them once
        // even when a priority blit holds the CPU across many lines.
        if self.cpu_lead < length {
            self.blitter.index_spill();
        }
        self.cpu_lead = cycles_used - length;
        self.total_cycles += u64::from(length);
    }

    fn idle_cpu(
        &mut self,
        line: &mut playfield::BitplaneLine,
        clock: u64,
        cycles_used: u32,
    ) -> (u32, u16) {
        // FS-UAE do_specialties polls every two colour clocks.
        // Carry the whole interval across HSYNC like a CPU step.
        let clocks = if self.cpu.int_mask == 0x0700 && !self.copper.enabled {
            self.line_length() - cycles_used
        } else if self.memory.timed_cpu_bus() || self.memory.stock_020() {
            4
        } else {
            2.min(self.line_length() - cycles_used)
        };
        let phase = self.cpu_clock.phase;
        let requests = self.split_bus().1.advance_devices(
            line,
            clock,
            cycles_used..cycles_used + clocks,
            [phase; 2],
        );
        (clocks, requests)
    }

    fn run_cpu_step(
        &mut self,
        line: &mut playfield::BitplaneLine,
        clock: u64,
        remaining: u32,
    ) -> (u32, u16) {
        let mut cpu_clock = self.cpu_clock;
        self.memory.begin_instruction(self.cpu.pc);
        let (cpu, devices) = self.split_bus();
        // STOP empties the queue, but waking starts with exception
        // entry. There is no initial opcode refill to discount.
        let refill_opcode = cpu.prefetch_count == 0 && !cpu.is_stopped();
        let mut bus = CpuBus::new(devices, line, clock, refill_opcode);
        bus.begin_step(cpu, cpu_clock);
        let step = cpu.step_with_hle_handler(&mut bus, &mut NoOpHleHandler);
        // Only CPU cycles need conversion. Device waits and idle intervals
        // are already expressed in base clocks. Carry across HSYNC and VSYNC.
        if let StepResult::Ok { cycles } = step
            && cycles > 0
        {
            let elapsed = bus.cpu_elapsed(cpu, &mut cpu_clock, cycles.unsigned_abs());
            let result = bus.finish(elapsed, cpu_clock.phase);
            self.cpu_clock = cpu_clock;
            result
        } else {
            bus.finish(remaining, cpu_clock.phase)
        }
    }

    fn finish_cpu_step(
        &mut self,
        line: &playfield::BitplaneLine,
        cycles_used: u32,
        interrupts: u16,
        idle: bool,
    ) {
        let crossed_vertb = interrupts & custom::INT_VERTB != 0
            && self.chipset.vpos != 0
            && self.chipset.intreq & custom::INT_VERTB == 0;
        let deferred_blit = line.spill.is_some()
            && interrupts & custom::INT_BLIT != 0
            && self.chipset.intreq & custom::INT_BLIT == 0;
        self.chipset.intreq |= interrupts;
        // Two base clocks per colour clock on both machines.
        self.chipset.hpos = horizontal_position(cycles_used, self.chipset.line_slots(0));
        if !idle {
            self.memory.custom_regs[(custom::VHPOSR / 2) as usize] =
                self.chipset.read_register(custom::VHPOSR);
            self.dispatch_guest_writes();
        }
        // The CPU may have waited for completion beyond a field edge.
        // Publish BLIT on the line where the stalled CPU resumes.
        if deferred_blit && self.chipset.intreq & custom::INT_BLIT != 0 {
            self.chipset.intreq &= !custom::INT_BLIT;
            self.events.schedule(EventType::Blitter, 0);
        }
        // The step has crossed the next field's VERTB edge. Publish it
        // when the raster catches up, unless this step acknowledged it.
        if crossed_vertb && self.chipset.intreq & custom::INT_VERTB != 0 {
            self.chipset.intreq &= !custom::INT_VERTB;
            self.events.schedule(EventType::VSync, 0);
        }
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
            && !self.playfield.timed_fetch_mode(self.chipset.aga)
            && self.playfield.dma_line(&self.chipset)
        {
            line.fetch_untimed(&mut self.playfield, self.memory.chip_ram());
            self.apply_modulos(line.planes.min(6));
        }
        self.clear_previous_raster(vpos);
        let raster = self.chipset.raster();
        let active_height = raster.active_height();
        let framebuffer_line = vpos
            .checked_sub(raster.first_visible_line())
            .filter(|line| *line < active_height);
        if let Some(framebuffer_line) = framebuffer_line {
            if line.planes > 0 {
                self.capture_line(vpos, framebuffer_line, line);
            }
            let mut sprites = [SpritePixel::default(); DISPLAY_WIDTH];
            if self.chipset.dmaen(custom::DMA_SPRITE) {
                self.sprite_indices(vpos, line, &mut sprites);
            }
            let offset = usize::from(framebuffer_line) * DISPLAY_WIDTH;
            let (earlier, current) = self.framebuffer.split_at_mut(offset);
            let mut writes = self.copper_writes.as_slice();
            if let Some((_, previous)) = earlier.split_last_chunk_mut::<DISPLAY_WIDTH>() {
                let long = self.chipset.previous_long;
                writes = self
                    .playfield
                    .finish_right_edge(previous, writes, line, long);
            }
            self.playfield.render_with_palette(
                line,
                &mut current[..DISPLAY_WIDTH],
                writes,
                &sprites,
                self.chipset.aga,
            );
            if self.chipset.last_field_line() {
                // A fixed-size buffer can outlive a long field. Pad the
                // unused rows with the final border instead of stale pixels.
                let end = usize::from(active_height) * DISPLAY_WIDTH;
                for start in (offset + DISPLAY_WIDTH..end).step_by(DISPLAY_WIDTH) {
                    self.framebuffer
                        .copy_within(offset..offset + DISPLAY_WIDTH, start);
                }
            }
        } else {
            self.playfield
                .horizontal_window(line.slots, self.chipset.aga);
            for write in &self.copper_writes {
                self.playfield.apply_palette_write(*write);
            }
        }
    }

    // The lines of the previous raster do not line up with the new ones.
    fn clear_previous_raster(&mut self, vpos: u16) {
        if vpos == 0 && self.raster() != self.chipset.raster() {
            self.framebuffer.fill(0);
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

    fn sprite_indices(
        &mut self,
        vpos: u16,
        line: &playfield::BitplaneLine,
        indices: &mut [SpritePixel],
    ) {
        let chip_ram = self.memory.chip_ram();
        let timed = self.memory.timed_sprite_dma();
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
            self.sprites
                .overlay(i, line, &self.playfield, self.chipset.aga, indices);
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
        // Lines start at multiples of the average length, rounded down.
        let pair = u64::from(self.chipset.line_slots(0) + self.chipset.line_slots(1));
        if !((self.total_cycles + 1) / pair).is_multiple_of(16) {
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
            && cia.cia_a.advance_irq(
                u8::try_from(self.cpu_lead * 2 + self.cpu_clock.phase).unwrap_or(u8::MAX),
            )
        {
            self.chipset.intreq |= custom::INT_PORTS;
        }
    }

    fn begin_vertical_blank(&mut self) {
        self.copper.restart_vertical_blank();
        self.frame_ready = true;
        // Reset sprites for new frame — they re-fetch pos/ctl from DMA
        self.sprites.vertical_blank();
        self.memory.cia.get_mut().vsync();
        // Reset mouse deltas at frame boundary
        self.mouse_dx = 0;
        self.mouse_dy = 0;
    }
}

#[cfg(test)]
mod a1200;

#[cfg(test)]
mod palette;

#[cfg(test)]
mod collision_tests;

#[cfg(test)]
mod raster_tests;

#[cfg(test)]
mod sprite_tests;

#[cfg(test)]
mod interrupt_tests {
    use super::*;
    use crate::memory::MemoryConfig;
    use crate::video::VideoStandard;
    use m68k::AddressBus;

    // FS-UAE 3.2.35, A1200 PAL, custom.cpp dma_cycle. A CPU
    // transfer can wait for BLITPRI through several display fetches.
    #[test]
    fn stalled_cpu_preserves_bitplane_data_at_the_fetch_slot() {
        let mut e = Emulator::new(MemoryConfig::a1200());
        e.chipset.vpos = 43;
        e.chipset.dmacon =
            custom::DMA_MASTER | custom::DMA_BITPLANE | custom::DMA_BLITTER | custom::DMA_BLITPRI;
        e.playfield.write_window(crate::custom::DIWSTRT, 0x2c71);
        e.playfield.write_window(crate::custom::DIWSTOP, 0x2cd1);
        e.playfield.ddfstrt = 0x38;
        e.playfield.ddfstop = 0xa0;
        e.playfield.bplcon0 = 0x1201;
        e.playfield.fmode = 3;
        e.playfield.bplpt[0] = 0x100;
        e.memory.chip_ram_mut()[0x100..0x108].copy_from_slice(&[0, 1, 0, 2, 0, 3, 0, 4]);
        e.blitter.bltcon0 = 0x01ff;
        e.blitter.bltdpt = 0x102;
        e.blitter.start_legacy_size_blit(0x41);
        let mut previous = playfield::BitplaneLine::new();
        // Word 1 changes before the first wide fetch (slot 63).
        // Word 2 changes after it, while the CPU is still stalled.
        let mut bus = e.split_bus().1;
        let start = CYCLES_PER_LINE;
        bus.advance_dma(&mut previous, start, start + 140, true);
        bus.blitter.bltdpt = 0x104;
        bus.blitter.start_legacy_size_blit(0x41);
        bus.advance_dma(&mut previous, start + 140, start * 2, true);
        assert_eq!(&e.memory.chip_ram()[0x102..0x106], &[0xff; 4]);
        e.total_cycles = u64::from(start);
        e.cpu_lead = start;
        e.chipset.advance_scanline();
        let mut captured = playfield::BitplaneLine::new();
        e.run_cpu_budget(&mut |_, _| unreachable!(), &mut captured);
        assert_eq!(
            core::array::from_fn(|i| captured.words[i][0]),
            [1, 0xffff, 3, 4]
        );
        assert_eq!(&e.memory.chip_ram()[0x102..0x106], &[0xff; 4]);
    }

    // FS-UAE 3.2.35 DISK_handler, PAL DD. The first 31 cells
    // of this line leave one bit of $4489 for slot 7 of the next.
    #[test]
    fn disk_sync_is_visible_inside_a_transfer_across_hsync() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.mount_boot_floppy(0, alloc::vec![0; 901_120]);
        e.floppy.selected = 0xe;
        e.floppy.drives[0].motor = true;
        e.floppy.drives[0].mfm_track = alloc::vec![0, 0x4489];
        e.floppy.write_dsksync(0x4489);
        let mut line = playfield::BitplaneLine::new();
        let mut bus = e.split_bus().1;
        let edge = CYCLES_PER_LINE + 14;
        for (start, end, expected) in [
            (0, edge - 2, 0),
            (edge - 2, edge, custom::INT_DSKSYN),
            (edge, edge + 4, 0),
        ] {
            let irq = bus.advance_devices(&mut line, u64::from(start), start..end, [0; 2]);
            assert_eq!(irq & custom::INT_DSKSYN, expected);
        }
    }

    // FS-UAE 3.2.35 disk_doupdate_read, wordsync_detected and
    // DISK_hsync. A match in a DMA read reaches INTREQ before VSYNC.
    #[test]
    fn disk_dma_sync_on_the_last_line_precedes_the_field_sample() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 311;
        e.mount_boot_floppy(0, alloc::vec![0; 901_120]);
        e.floppy.selected = 0xe;
        e.floppy.drives[0].motor = true;
        e.floppy.drives[0].mfm_track = alloc::vec![0x4489, 0];
        e.floppy.write_dsksync(0x4489);
        e.floppy.write_dsklen(0x8002, 0x400);
        e.floppy.write_dsklen(0x8002, 0x400);
        let mut line = playfield::BitplaneLine::new();
        e.split_bus()
            .1
            .advance_devices(&mut line, 0, 0..CYCLES_PER_LINE, [0; 2]);
        assert_ne!(line.boundary.unwrap().intreq & custom::INT_DSKSYN, 0);
    }

    // FS-UAE 3.2.35 INTREQ_0. In field 2917 the acknowledge precedes
    // the AUD3 transfer in slot 19, both inside a single MOVE.W.
    #[test]
    fn audio_request_after_intreq_write_survives_retirement() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.dispatch_register_write(custom::DMACON, 0x8208);
        e.audio.hsync();
        e.chipset.intreq = custom::INT_AUD3;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = CpuBus::new(e.split_bus().1, &mut line, RESET_FETCH_CLOCKS + 34, false);
        bus.write_word(0xdf_f09c, custom::INT_AUD3);
        let (_, requests) = bus.finish(6, 0);
        e.chipset.intreq |= requests;
        e.dispatch_guest_writes();
        assert_eq!(e.chipset.intreq & custom::INT_AUD3, custom::INT_AUD3);
    }

    // FS-UAE 3.2.35 AUDxLCL and audio_getpt. AUD3 reloads its pointer in
    // slot 19, after the strobe but before the same MOVE.W retires.
    #[test]
    fn a_pointer_write_reaches_the_transfer_that_follows_it() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.dispatch_register_write(custom::DMACON, 0x8208);
        e.audio.hsync();
        let mut line = playfield::BitplaneLine::new();
        let mut bus = CpuBus::new(e.split_bus().1, &mut line, RESET_FETCH_CLOCKS + 34, false);
        bus.write_word(0xdf_f0d2, 0x4321);
        bus.finish(6, 0);
        assert_eq!(e.audio.channels[3].phase, crate::audio::AudioPhase::First);
        assert_eq!(e.audio.channels[3].ptr, 0x4320);
    }

    // FS-UAE 3.2.35 custom_wget_1, write-only registers on OCS. CLR.W
    // reads AUDxVOL first and so briefly sets it to the last bus word.
    #[test]
    fn reading_an_audio_register_writes_the_last_bus_word() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.memory.data_bus = 0x1234;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = CpuBus::new(e.split_bus().1, &mut line, RESET_FETCH_CLOCKS, false);
        assert_eq!(bus.read_word(0xdf_f0a8), 0xffff);
        bus.finish(0, 0);
        assert_eq!(e.audio.channels[0].volume, 0x34);
    }

    // FS-UAE 3.2.35 AUDxPER. A byte boundary two slots after
    // the write reloads the new period before the trailing prefetch.
    #[test]
    fn period_reload_uses_the_data_strobe() {
        let mut e = Emulator::new(MemoryConfig::a500());
        let ch = &mut e.audio.channels[0];
        ch.phase = crate::audio::AudioPhase::Playing(0);
        ch.period = 455;
        ch.period_counter = 3;
        ch.high_byte = false;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = CpuBus::new(e.split_bus().1, &mut line, RESET_FETCH_CLOCKS + 332, false);
        bus.write_word(0xdf_f0a6, 456);
        bus.finish(6, 0);
        assert_eq!(e.audio.channels[0].period_counter, 456);
    }

    // FS-UAE 3.2.35 op_33e8_13 fetches twice after the write.
    // send_intena_do enables the already pending AUD2 at the second poll.
    #[test]
    fn intena_reaches_the_second_prefetch_after_a_write() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.intena = custom::INT_MASTER;
        e.chipset.intreq = custom::INT_AUD2;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = CpuBus::new(e.split_bus().1, &mut line, RESET_FETCH_CLOCKS + 80, false);
        bus.write_word(0xdf_f09a, custom::INT_SETCLR | custom::INT_AUD2);
        bus.read_word(0x1000);
        assert_eq!(bus.sampled_ipl(), Some(0));
        bus.read_word(0x1002);
        assert_eq!(bus.sampled_ipl(), Some(4));
    }

    // FS-UAE 3.2.35 CIA_vsync_prehandler and VERTB. A blitter wait
    // starts one line before the last and ends in the next field.
    #[test]
    fn stalled_transfer_rephases_cia_and_sees_vertb_after_wrap() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 310;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = e.split_bus().1;
        let end = 2 * CYCLES_PER_LINE;
        let t = 8;
        let irq = bus.advance_devices(&mut line, t, 0..end, [0; 2]);
        assert_eq!(irq & custom::INT_VERTB, 0);
        let edge = t + u64::from(end);
        assert_eq!(bus.memory.cia.get_mut().wait(edge, crate::cia::E_CLOCK), 0);
        let irq = bus.advance_devices(&mut line, edge, end..end + 2, [0; 2]);
        assert_ne!(irq & custom::INT_VERTB, 0);
    }

    #[test]
    fn interlaced_fields_alternate_between_both_rows() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.run_frame();
        let control = usize::from(custom::BPLCON0 / 2);
        e.memory.custom_regs[control] = 0x0204;
        let mut rows = [None; 5];
        for (n, row) in rows.iter_mut().enumerate() {
            if n == 4 {
                e.memory.custom_regs[control] = 0x0200;
            }
            e.run_frame();
            *row = e.interlaced_row();
        }
        // LACE takes effect at the next vertical sync, in both directions.
        assert_eq!(rows, [None, Some(0), Some(1), Some(0), Some(1)]);
        e.run_frame();
        assert_eq!(e.interlaced_row(), None);
    }

    // The picture of the last field stays until the next one starts.
    #[test]
    fn a_raster_switch_keeps_the_finished_picture() {
        let mut config = MemoryConfig::a1200();
        config.video_standard = VideoStandard::Ntsc;
        let mut e = Emulator::new(config);
        e.run_frame();
        e.dispatch_register_write(custom::COLOR00, 0x0fff);
        e.run_frame();
        let ntsc = e.frame_period();
        e.dispatch_register_write(custom::BEAMCON0, custom::BEAMCON0_PAL);
        e.run_frame();
        assert_eq!((e.raster(), e.active_height()), (VideoStandard::Ntsc, 243));
        assert_ne!(e.framebuffer()[0], 0);
        assert!(e.frame_period() > ntsc, "the next field is longer");
        let digest = e.state_digest();
        let mut e = Emulator::restore(e.suspend().into_state()).unwrap();
        assert_eq!(e.state_digest(), digest);
        e.run_frame();
        assert_eq!((e.raster(), e.active_height()), (VideoStandard::Pal, 288));
        assert_ne!(e.framebuffer()[287 * DISPLAY_WIDTH], 0);
        // The crystal and the disk controller stay NTSC.
        assert_eq!(e.video_standard(), VideoStandard::Ntsc);
    }

    // FS-UAE 3.2.35 decide_blitter, A500 PAL. A high-priority A->D
    // copy outlasts the field. INT_BLIT must not appear at VSYNC just
    // because the CPU read waiting on that copy has already retired.
    #[test]
    fn blit_completion_is_not_visible_in_the_preceding_field() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.chipset.vpos = 310;
        let mut rom = alloc::vec![0; 256 * 1024];
        // MOVE.L DMACONR,D0 followed by BRA.S to itself.
        rom[..16].copy_from_slice(&[
            0, 4, 0, 0, 0, 0xfc, 0, 8, 0x20, 0x39, 0, 0xdf, 0xf0, 2, 0x60, 0xfe,
        ]);
        e.load_rom(&rom);
        e.dispatch_register_write(custom::DMACON, 0x8640);
        e.dispatch_register_write(custom::BLTCON0, 0x09f0);
        e.dispatch_register_write(custom::BLTSIZE, 8 << 6);
        for _ in 0..2 {
            e.run_scanline();
            assert_eq!(e.chipset.intreq & custom::INT_BLIT, 0);
            let state = e.suspend().into_state();
            assert_ne!(state.blitter.spill_writes, []);
            e = Emulator::restore(state).unwrap();
        }
        assert_eq!(e.chipset.vpos, 0);
        assert!(e.events.is_pending(EventType::Blitter));
        for _ in 0..3 {
            e.run_scanline();
        }
        assert_ne!(e.chipset.intreq & custom::INT_BLIT, 0);
        assert!(!e.events.is_pending(EventType::Blitter));
        assert_eq!(e.suspend().state().blitter.spill_writes, []);
    }

    // FS-UAE 3.2.35, NTSC Turrican II, fields 2766 and 4069. The CPU waits
    // for a blit across VSYNC. The sample has the Paula requests raised by
    // then, and none that the same instruction only meets in the next field.
    #[test]
    fn field_sample_splits_the_requests_of_one_stall_at_vsync() {
        for (period, sampled) in [(150, custom::INT_AUD0), (300, 0)] {
            let mut e = Emulator::new(MemoryConfig::a500());
            e.chipset.vpos = 310;
            let mut rom = alloc::vec![0; 256 * 1024];
            // MOVE.L DMACONR,D0 followed by BRA.S to itself.
            rom[..16].copy_from_slice(&[
                0, 4, 0, 0, 0, 0xfc, 0, 8, 0x20, 0x39, 0, 0xdf, 0xf0, 2, 0x60, 0xfe,
            ]);
            e.load_rom(&rom);
            e.dispatch_register_write(custom::DMACON, 0x8640);
            e.dispatch_register_write(custom::BLTCON0, 0x09f0);
            e.dispatch_register_write(custom::BLTSIZE, 8 << 6);
            e.dispatch_register_write(custom::AUD0PER, period);
            e.dispatch_register_write(custom::AUD0DAT, 0);
            e.chipset.intreq = 0;
            let sample = e.run_frame_observed(|_, _| {});
            assert_eq!(sample.intreq & custom::INT_AUD0, sampled, "{period}");
        }
    }

    // FS-UAE 3.2.35 DISK_hsync runs on every line, including an entire
    // line spent waiting for the blitter. At normal DD speed 227 slots
    // advance the spindle by 31 cells with 1413 ticks left over.
    #[test]
    fn full_line_cpu_stall_clocks_the_drive_once_per_hsync() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.insert_floppy(0, alloc::vec![0; 901_120]);
        e.floppy.drives[0].motor = true;
        e.cpu_lead = 2 * CYCLES_PER_LINE;
        for expected in [(31, 1413), (63, 997)] {
            e.run_scanline();
            let drive = &e.floppy.drives[0];
            assert_eq!((drive.mfm_pos, drive.bit_ticks), expected);
        }
    }

    // FS-UAE DISK_hsync changes /RDY before an instruction that spans
    // HSYNC can sample CIA-A PRA in the new line.
    #[test]
    fn drive_ready_changes_during_the_crossing_instruction() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.insert_floppy(0, alloc::vec![0; 901_120]);
        e.floppy.selected = 0xe;
        e.floppy.drives[0].motor = true;
        e.floppy.drives[0].dskready_up_time = 1;
        e.update_disk_status();
        let mut line = playfield::BitplaneLine::new();
        let mut bus = e.split_bus().1;
        bus.advance_devices(&mut line, 0, 0..CYCLES_PER_LINE - 2, [0; 2]);
        assert_ne!(bus.memory.disk_status & 0x20, 0);
        bus.advance_devices(
            &mut line,
            u64::from(CYCLES_PER_LINE - 2),
            CYCLES_PER_LINE - 2..CYCLES_PER_LINE + 4,
            [0; 2],
        );
        assert_eq!(bus.memory.disk_status & 0x20, 0);
    }

    // FS-UAE 3.2.35 cia.cpp checkalarm and RethinkICRB. The TOD carry
    // starts the 15-clock propagation delay at HSYNC, even inside a step.
    #[test]
    fn tod_carry_interrupt_is_timed_from_the_line_edge() {
        let mut e = Emulator::new(MemoryConfig::a500());
        let cia = &mut e.memory.cia.get_mut().cia_b;
        cia.tod_running = true;
        cia.tod = [0xff, 0x0f, 0];
        cia.icr_mask = 4;
        let mut line = playfield::BitplaneLine::new();
        let mut bus = e.split_bus().1;
        let edge = CYCLES_PER_LINE;
        let before = bus.advance_devices(&mut line, 0, edge - 4..edge + 14, [0; 2]);
        assert_eq!(before & custom::INT_EXTER, 0);
        let after = bus.advance_devices(&mut line, 18, edge + 14..edge + 15, [0; 2]);
        assert_ne!(after & custom::INT_EXTER, 0);
    }

    // FS-UAE 3.2.35 hsync_handler_post, NTSC Turrican II. The CPU waits
    // for a nasty blit from the last lines of a field until line 23.
    #[test]
    fn a_stall_across_vsync_keeps_the_cia_a_tod_pulse() {
        for standard in [VideoStandard::Pal, VideoStandard::Ntsc] {
            let mut e = Emulator::new(MemoryConfig {
                video_standard: standard,
                ..MemoryConfig::a500()
            });
            e.memory.cia.get_mut().cia_a.tod_running = true;
            e.chipset.vpos = standard.last_line() - 1;
            let end = e.chipset.span(2 + standard.vsync_end_line()) * 2;
            let mut line = playfield::BitplaneLine::new();
            let mut bus = e.split_bus().1;
            bus.advance_devices(&mut line, 0, 0..end, [0; 2]);
            assert_eq!(bus.memory.cia.get_mut().cia_a.tod[0], 0);
            bus.advance_devices(&mut line, u64::from(end), end..end + 4, [0; 2]);
            assert_eq!(bus.memory.cia.get_mut().cia_a.tod[0], 1);
        }
    }

    // FS-UAE 3.2.35 set_hpos, 1200 fields of Kickstart 1.3 with ntsc_mode.
    // Two 262-line fields hold 131 lines of 228 colour clocks each.
    #[test]
    fn ntsc_fields_include_the_long_lines() {
        let mut e = Emulator::new(MemoryConfig {
            video_standard: VideoStandard::Ntsc,
            ..MemoryConfig::a500()
        });
        for field in 1..=2 {
            e.run_frame();
            assert_eq!(e.total_cycles, field * (227 * 262 + 131) * 2);
        }
    }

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
            let (_, requests) = bus.finish(elapsed, 0);
            e.chipset.intreq |= requests;
            e.dispatch_guest_writes();
            assert_eq!(e.chipset.intreq, expected);
        }
    }
}
