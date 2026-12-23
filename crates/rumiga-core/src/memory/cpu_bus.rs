// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Timing for one CPU step. Only the instruction runner owns a clock.
//! Host inspection, DMA and direct memory access never incur CPU stalls.

use super::{AmigaMemory, CIA_B_BASE, CIA_END};
use crate::{
    cia::E_CLOCK, custom, emulator::CustomBus, events::LINE_CLOCKS, playfield::BitplaneLine,
};
use m68k::{AddressBus, CpuType};

// The reset prefetch precedes the first observed instruction. Raw CPU
// resets can also leave the two reads for the first step to perform.
pub const RESET_FETCH_CLOCKS: u64 = 8;
const TRANSFER: u32 = 4;

impl AmigaMemory {
    pub(crate) fn timed_cpu_bus(&self) -> bool {
        self.config.cpu_type == CpuType::M68000 && !self.config.gayle_cia_decode
    }
}

pub struct CpuBus<'a> {
    devices: CustomBus<'a>,
    line: &'a mut BitplaneLine,
    start: u64,
    advanced: u64,
    access: u64,
    waits: u32,
    requests: u16,
    timed: bool,
    ipl: Option<u8>,
    hold_ipl: bool,
    cia_clear: Option<(usize, u64)>,
    intena: Option<(u64, u16)>,
}

impl<'a> CpuBus<'a> {
    pub(crate) fn new(
        devices: CustomBus<'a>,
        line: &'a mut BitplaneLine,
        start: u64,
        refill_opcode: bool,
    ) -> Self {
        let timed = devices.memory.timed_cpu_bus();
        Self {
            devices,
            line,
            start,
            advanced: start,
            access: if refill_opcode {
                start.saturating_sub(RESET_FETCH_CLOCKS)
            } else {
                start
            },
            waits: 0,
            requests: 0,
            timed,
            ipl: None,
            hold_ipl: false,
            cia_clear: None,
            intena: None,
        }
    }

    fn advance_to(&mut self, time: u64) {
        if time > self.advanced {
            let start = u32::try_from(self.line_clock(self.advanced)).expect("one scanline");
            let end = u32::try_from(self.line_clock(time)).expect("one instruction");
            self.requests |= self
                .devices
                .advance_devices(self.line, self.advanced, start..end);
            self.advanced = time;
        }
    }

    fn sample_ipl(&mut self) {
        if self.hold_ipl || self.access < self.start {
            return;
        }
        // FS-UAE INTENA / send_intena_do. A memory-to-absolute MOVE
        // has two trailing prefetches. Only the second can sample the
        // new enable mask on an uncontended 68000 bus.
        if let Some((at, value)) = self.intena
            && self.access >= at
        {
            self.devices.chipset.write_register(custom::INTENA, value);
            self.intena = None;
        }
        if self.devices.chipset.intena & custom::INT_MASTER == 0 {
            self.ipl = Some(0);
            return;
        }
        self.advance_to(self.access);
        let line_clock = self.line_clock(self.access);
        self.ipl = Some(self.devices.cpu_level(
            self.requests,
            line_clock,
            self.line.spill.as_deref(),
        ));
    }

    fn transfer(&mut self, addr: u32, write: bool) {
        if !self.timed {
            return;
        }
        self.sample_ipl();
        let begin = self.access;
        self.access += u64::from(TRANSFER);
        if (CIA_B_BASE..CIA_END).contains(&addr) {
            self.advance_to(begin);
            let align = self.devices.memory.cia.get_mut().wait(begin);
            let extra = u32::from(align + E_CLOCK) - TRANSFER;
            self.waits += extra;
            self.access += u64::from(extra);
            let data_clock = begin + u64::from(align) + u64::from(TRANSFER);
            self.advance_to(data_clock);
            if write {
                self.devices
                    .memory
                    .cia
                    .get_mut()
                    .reschedule(AmigaMemory::cia_register(addr), data_clock);
            }
        } else if begin >= self.start && self.devices.memory.on_chip_bus(addr, write) {
            let wait = self.chip_wait(begin);
            self.waits += wait;
            self.access += u64::from(wait);
            if write || self.devices.blitter.active() {
                self.advance_to(self.access - 2);
            }
            if addr >= super::SLOW_RAM_BASE {
                self.sample_register(addr, write);
            }
        }
    }

    // FS-UAE custom.cpp dma_cycle. Refresh, display and Copper have priority.
    // With BLITPRI clear the CPU wins after three contested slots.
    fn chip_wait(&mut self, begin: u64) -> u32 {
        let mut wait = 0;
        let mut contested = 0;
        let dma = self.devices.blitter.active() && self.devices.chipset.dmaen(custom::DMA_BLITTER);
        loop {
            let time = begin + u64::from(wait);
            let line_clock = self.line_clock(time);
            let h = (line_clock / 2) % u64::from(LINE_CLOCKS);
            let h = u16::try_from(h).expect("horizontal position");
            if dma
                || self.devices.chipset.dmaen(custom::DMA_DISK)
                || self.devices.audio.active()
                || self.devices.copper.enabled
                || self
                    .devices
                    .chipset
                    .dmaen(custom::DMA_BITPLANE | custom::DMA_SPRITE)
            {
                self.advance_to(time);
            }
            let next_line = line_clock >= u64::from(LINE_CLOCKS) * 2;
            let requested = dma && self.devices.blitter.wants_bus();
            if !self.devices.reserved_slot(self.line, h, next_line) {
                // FS-UAE dma_cycle grants the fourth slot before running
                // the blitter, even when it would have been an idle phase.
                let yield_cpu =
                    contested >= 3 && self.devices.chipset.dmacon & custom::DMA_BLITPRI == 0;
                if dma && yield_cpu && self.devices.blitter.needs_free_slot() {
                    self.devices.blitter.defer_slot();
                    break;
                }
                if !requested {
                    break;
                }
            }
            // FS-UAE decide_blitter counts a blocked area transfer,
            // but not an idle phase stalled by another DMA owner.
            // decide_blitter_line counts both kinds of stall.
            if requested || (dma && self.devices.blitter.line_mode()) {
                contested += 1;
            }
            wait += 2;
        }
        wait
    }

    fn sample_register(&mut self, addr: u32, write: bool) {
        let decoded = self.devices.memory.decode_address(addr);
        if !(super::CUSTOM_BASE..super::CUSTOM_END).contains(&decoded) {
            return;
        }
        let offset = u16::try_from(decoded & 0x1fe).expect("custom offset");
        if write {
            if matches!(offset, custom::BPL1MOD | custom::BPL2MOD) {
                let h = u16::try_from(self.data_hpos()).expect("one instruction");
                self.line.dma.before_modulo_write(
                    h,
                    offset,
                    self.devices.memory.read_custom_reg(offset),
                );
            }
            return;
        }
        let index = usize::from(offset / 2);
        // FS-UAE wait_cpu_cycle_read samples halfway through the transfer.
        let data_clock = self.access - 2;
        match offset {
            custom::INTREQR => {
                self.advance_to(data_clock);
                self.devices.memory.custom_regs[index] |= self.requests;
                let slot =
                    u16::try_from(self.data_hpos() % u64::from(LINE_CLOCKS)).expect("line slot");
                if self.devices.floppy.completes_read_at(slot) {
                    self.devices.memory.custom_regs[index] |= custom::INT_DSKBLK;
                }
            }
            custom::VPOSR | custom::VHPOSR => {
                self.devices.memory.custom_regs[index] =
                    self.devices.chipset.beam_sample(offset, self.data_hpos());
            }
            _ => {}
        }
    }

    fn line_clock(&self, time: u64) -> u64 {
        let offset = (self.start - RESET_FETCH_CLOCKS) % (u64::from(LINE_CLOCKS) * 2);
        offset + time.saturating_sub(self.start)
    }

    fn data_hpos(&self) -> u64 {
        self.line_clock(self.access - 2) / 2
    }

    fn register_written(&mut self, addr: u32, pending: usize) {
        // CIAB drives the select and step pins at the E-clock data
        // transfer. The instruction may retire on the other side of HSYNC.
        if self.timed
            && (CIA_B_BASE..CIA_END).contains(&addr)
            && self.devices.memory.cia_b_prb_dirty
        {
            let chips = &self.devices.chipset;
            let vpos = if self.line_clock(self.advanced) < u64::from(LINE_CLOCKS) * 2 {
                chips.vpos
            } else if chips.last_field_line() {
                0
            } else {
                chips.vpos + 1
            };
            let prb = self.devices.memory.cia.get_mut().cia_b.prb;
            self.devices.floppy.select_at(prb, vpos);
        }
        if self.timed
            && self.devices.memory.reg_write_log.len() > pending
            && let Some(&(offset, value)) = self.devices.memory.reg_write_log.last()
        {
            let h = u16::try_from(self.data_hpos()).expect("one instruction");
            if offset == custom::INTENA {
                self.intena = Some((self.access - 2 + u64::from(crate::cia::PAULA_DELAY), value));
            }
            if offset == custom::INTREQ && value & custom::INT_SETCLR == 0 {
                if value & (custom::INT_PORTS | custom::INT_EXTER) != 0 {
                    self.cia_clear = Some((pending, self.access - 2));
                }
                // Paula may raise another request between the CPU data
                // strobe and instruction retirement. Clear the audio latch
                // now so a later DMA request survives that same write.
                let audio = value
                    & (custom::INT_AUD0 | custom::INT_AUD1 | custom::INT_AUD2 | custom::INT_AUD3);
                if audio != 0 {
                    self.requests &= !audio;
                    self.devices.chipset.write_register(offset, audio);
                    self.devices.memory.reg_write_log[pending].1 &= !audio;
                }
            }
            if matches!(offset, custom::DSKLEN | custom::DSKSYNC) {
                self.devices.clock_disk(h % LINE_CLOCKS);
                self.devices.memory.reg_write_log.pop();
                self.devices.dispatch_register_write(offset, value);
            } else if matches!(
                offset,
                custom::AUD0PER | custom::AUD1PER | custom::AUD2PER | custom::AUD3PER
            ) {
                // FS-UAE AUDxPER advances sound up to the write. A byte
                // edge during the trailing prefetch loads the new period.
                self.devices.memory.reg_write_log.pop();
                self.devices.dispatch_register_write(offset, value);
            } else if offset == custom::BLTSIZE {
                // The two startup slots follow the size transfer, even
                // when the instruction has another prefetch to perform.
                self.advance_to(self.access);
                self.devices.memory.reg_write_log.pop();
                self.devices.dispatch_register_write(offset, value);
            } else if offset == custom::DMACON {
                // All DMA channels see the data strobe, including a pending
                // blit and the bitplane enable comparator.
                let was_enabled = self.devices.copper.enabled;
                self.devices.memory.reg_write_log.pop();
                self.devices.write_at_slot(self.line, h, offset, value);
                if !was_enabled && self.devices.copper.enabled {
                    // FS-UAE compute_spcflag_copper starts at (h + 2) & !1.
                    // Exclude the strobe slot itself, but arbitrate the
                    // trailing instruction prefetch against the Copper.
                    self.devices.copper.enabled = false;
                    self.advance_to(self.access);
                    self.devices.copper.enabled = true;
                }
            } else if (custom::BPL1PTH..=custom::BPL6PTL).contains(&offset)
                || matches!(offset, custom::DDFSTRT | custom::DDFSTOP)
            {
                // Replaying the write at retirement would undo intervening fetches.
                self.devices.memory.reg_write_log.pop();
                self.devices.write_at_slot(self.line, h, offset, value);
            }
        }
        if self.timed
            && addr >= super::SLOW_RAM_BASE
            && self.devices.memory.decode_address(addr) & !1
                == super::CUSTOM_BASE + u32::from(custom::BPLCON0)
        {
            let value = self.devices.memory.custom_regs[usize::from(custom::BPLCON0 / 2)];
            self.devices.chipset.external_sync(value, self.data_hpos());
        }
    }

    // The CPU reports nominal instruction clocks including ordinary bus
    // transfers. Add only the extra clocks consumed by the device.
    pub(crate) fn finish(mut self, nominal: u32) -> (u32, u16) {
        // Delayed internal sync can reach beyond a nominal instruction.
        // Never bill the same timer interval again on the next step.
        let advanced = u32::try_from(self.advanced - self.start).expect("one instruction");
        let elapsed = (nominal + self.waits).max(advanced);
        self.advance_to(self.start + u64::from(elapsed));
        // The register log is applied after device requests at retirement.
        // Do not let an earlier INTREQ clear erase a held CIA line that
        // Paula has already sampled again since the data strobe.
        if let Some((index, strobe)) = self.cia_clear
            && self.advanced >= strobe + u64::from(crate::cia::PAULA_DELAY)
        {
            let cia = self.devices.memory.cia.get_mut();
            let held = (u16::from(cia.cia_a.irq_pending()) * custom::INT_PORTS)
                | (u16::from(cia.cia_b.irq_pending()) * custom::INT_EXTER);
            self.devices.memory.reg_write_log[index].1 &= !(self.requests & held);
        }
        (elapsed, self.requests)
    }
}

impl AddressBus for CpuBus<'_> {
    fn sampled_ipl(&self) -> Option<u8> {
        self.ipl
    }

    // FS-UAE 3.2.35 op_4e72_13 consumes the prefetched SR and
    // samples IPL after eight internal clocks with the new SR.
    fn enter_stop_68000(&mut self) -> u8 {
        if !self.timed {
            return 4;
        }
        let clocks = 8;
        self.sync(u32::from(clocks));
        self.ipl_poll_internal();
        clocks
    }

    // FS-UAE 3.2.35 op_6700_13 and op_6701_13 omit ipl_fetch on
    // fallthrough. The separate op_67ff_13 path still polls.
    fn ipl_branch_fallthrough(&mut self, displacement_byte: u8) {
        if self.timed && displacement_byte != 0xff {
            self.ipl = None;
            self.hold_ipl = true;
        }
    }

    // FS-UAE 3.2.35 polls again on the final transfer, including
    // both MOVE.B/W store orders (op_10c0_13, op_1100_13, op_30c0_13,
    // op_3100_13). Let the final write or prefetch replace earlier
    // samples. Explicit branch and internal poll points still hold IPL.
    fn ipl_hold_sample(&mut self) {}

    fn ipl_poll_internal(&mut self) {
        self.hold_ipl = false;
        if self.timed {
            self.sample_ipl();
        }
        self.hold_ipl = true;
    }

    fn ipl_release_sample(&mut self) {
        self.hold_ipl = false;
    }

    fn sync(&mut self, clocks: u32) {
        self.access += u64::from(clocks);
    }

    fn read_byte(&mut self, addr: u32) -> u8 {
        self.transfer(addr, false);
        self.devices.memory.read_byte(addr)
    }

    fn read_word(&mut self, addr: u32) -> u16 {
        self.transfer(addr, false);
        self.devices.memory.read_word(addr)
    }

    fn read_long(&mut self, addr: u32) -> u32 {
        (u32::from(self.read_word(addr)) << 16) | u32::from(self.read_word(addr.wrapping_add(2)))
    }

    fn write_byte(&mut self, addr: u32, value: u8) {
        self.transfer(addr, true);
        let pending = self.devices.memory.reg_write_log.len();
        self.devices.memory.write_byte(addr, value);
        self.register_written(addr, pending);
    }

    fn write_word(&mut self, addr: u32, value: u16) {
        self.transfer(addr, true);
        let pending = self.devices.memory.reg_write_log.len();
        self.devices.memory.write_word(addr, value);
        self.register_written(addr, pending);
    }

    fn write_long(&mut self, addr: u32, value: u32) {
        let [a, b, c, d] = value.to_be_bytes();
        self.write_word(addr, u16::from_be_bytes([a, b]));
        self.write_word(addr.wrapping_add(2), u16::from_be_bytes([c, d]));
    }
}
