// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Timing for one CPU step. Only the instruction runner owns a clock.
//! Host inspection, DMA and direct memory access never incur CPU stalls.

use super::{AmigaMemory, CIA_B_BASE, CIA_END};
use crate::blitter::BlitterState;
use crate::{chipset::CustomChipState, cia::E_CLOCK, custom, events::LINE_CLOCKS};
use m68k::{AddressBus, CpuType};

impl AmigaMemory {
    pub(crate) fn advance_blitter(
        &mut self,
        blitter: &mut BlitterState,
        chipset: &CustomChipState,
        display: crate::playfield::BitplaneDma,
        start: u32,
        clocks: u32,
    ) -> u16 {
        let enabled = chipset.dmaen(custom::DMA_BLITTER);
        let requests = if enabled && blitter.busy && display.active() {
            // ROM execution and STOP can span a complete fetch group.
            // Idle blitter slots and pending IRQs still consume wall time.
            let mut requests = 0;
            let mut clock = start;
            let end = start + clocks;
            while clock < end {
                let elapsed = (2 - (clock & 1)).min(end - clock);
                let hpos = u16::try_from(clock / 2).expect("one scanline");
                if clock.is_multiple_of(2) && display.occupies(hpos) && blitter.wants_bus() {
                    blitter.defer_slot();
                }
                requests |= blitter.advance(&mut self.chip_ram, true, elapsed);
                clock += elapsed;
            }
            requests
        } else {
            blitter.advance(&mut self.chip_ram, enabled, clocks)
        };
        self.custom_regs[usize::from(custom::DMACONR / 2)] = blitter.status(chipset.dmacon);
        requests
    }
}

// The first dispatch already has two words in the 68000 prefetch queue
// in FS-UAE. Rumiga refills it lazily on the first step.
pub const RESET_FETCH_CLOCKS: u64 = 8;
const TRANSFER: u32 = 4;

pub struct CpuBus<'a> {
    memory: &'a mut AmigaMemory,
    chipset: &'a mut CustomChipState,
    blitter: &'a mut BlitterState,
    copper: &'a crate::copper::CopperState,
    display: crate::playfield::BitplaneDma,
    start: u64,
    advanced: u64,
    access: u64,
    waits: u32,
    requests: u16,
    timed: bool,
    ipl: Option<u32>,
    hold_ipl: bool,
}

impl<'a> CpuBus<'a> {
    pub(crate) fn new(
        memory: &'a mut AmigaMemory,
        chipset: &'a mut CustomChipState,
        blitter: &'a mut BlitterState,
        copper: &'a crate::copper::CopperState,
        display: crate::playfield::BitplaneDma,
        start: u64,
        empty_queue: bool,
    ) -> Self {
        let timed = memory.config.cpu_type == CpuType::M68000 && !memory.config.gayle_cia_decode;
        Self {
            memory,
            chipset,
            blitter,
            copper,
            display,
            start,
            advanced: start,
            access: if empty_queue {
                start.saturating_sub(RESET_FETCH_CLOCKS)
            } else {
                start
            },
            waits: 0,
            requests: 0,
            timed,
            ipl: None,
            hold_ipl: false,
        }
    }

    fn advance_to(&mut self, time: u64) {
        if time > self.advanced {
            if self.chipset.vpos == 0
                && self.line_clock(self.advanced) < 2
                && self.line_clock(time) >= 2
            {
                self.requests |= custom::INT_VERTB;
            }
            if self.blitter.active() {
                let elapsed = u32::try_from(time - self.advanced).expect("one instruction");
                let start = u32::try_from(self.line_clock(self.advanced)).expect("one scanline");
                self.requests |= self.memory.advance_blitter(
                    self.blitter,
                    self.chipset,
                    self.display,
                    start,
                    elapsed,
                );
            }
            self.requests |= self.memory.cia.get_mut().advance(self.advanced, time);
            self.advanced = time;
        }
    }

    fn sample_ipl(&mut self) {
        if self.hold_ipl
            || self.access < self.start
            || self.chipset.intena & custom::INT_SETCLR == 0
        {
            return;
        }
        self.advance_to(self.access);
        let line_clock = self.line_clock(self.access);
        self.ipl = Some(self.chipset.cpu_level(
            self.requests,
            self.memory.cia.get_mut().delayed_interrupts() | self.blitter.delayed_interrupt(),
            line_clock,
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
            let align = self.memory.cia.get_mut().wait(begin);
            let extra = u32::from(align + E_CLOCK) - TRANSFER;
            self.waits += extra;
            self.access += u64::from(extra);
            let data_clock = begin + u64::from(align) + u64::from(TRANSFER);
            self.advance_to(data_clock);
            if write {
                self.memory
                    .cia
                    .get_mut()
                    .reschedule(AmigaMemory::cia_register(addr), data_clock);
            }
        } else if begin >= self.start && self.memory.on_chip_bus(addr, write) {
            let wait = self.chip_wait(begin);
            self.waits += wait;
            self.access += u64::from(wait);
            if self.blitter.active() {
                self.advance_to(self.access - 2);
            }
            if !write && addr >= super::SLOW_RAM_BASE {
                self.sample_register(addr);
            }
        }
    }

    // FS-UAE custom.cpp dma_cycle. Refresh, display and Copper have priority.
    // With BLITPRI clear the CPU wins after three contested slots.
    fn chip_wait(&mut self, begin: u64) -> u32 {
        let mut wait = 0;
        let dma = self.blitter.busy && self.chipset.dmaen(custom::DMA_BLITTER);
        loop {
            let time = begin + u64::from(wait);
            let h = ((time - RESET_FETCH_CLOCKS) / 2) % u64::from(LINE_CLOCKS);
            let h = u16::try_from(h).expect("horizontal position");
            let display_slot = self.display.occupies(h);
            let reserved = h == crate::chipset::HPOS_MAX
                || display_slot
                || matches!(h, 1 | 3 | 5)
                || (self.copper.enabled
                    && self.copper.occupies_slot(
                        self.memory.chip_ram(),
                        self.chipset.vpos,
                        self.chipset.hpos,
                        h,
                        self.blitter.busy,
                        self.display,
                    ));
            if dma {
                self.advance_to(time);
            }
            // advance_blitter handles display stalls for all bus users.
            if dma && !display_slot && self.blitter.wants_bus() {
                let yield_cpu = wait >= 6 && self.chipset.dmacon & custom::DMA_BLITPRI == 0;
                // Arbitration here only covers the current line. The line
                // scheduler owns the next DMA configuration and Copper list.
                let boundary = self.line_clock(time) >= u64::from(LINE_CLOCKS) * 2;
                if reserved || yield_cpu || boundary {
                    self.blitter.defer_slot();
                    if !reserved {
                        break;
                    }
                }
            } else if !reserved {
                break;
            }
            wait += 2;
        }
        wait
    }

    fn sample_register(&mut self, addr: u32) {
        let decoded = self.memory.decode_address(addr);
        if !(super::CUSTOM_BASE..super::CUSTOM_END).contains(&decoded) {
            return;
        }
        let offset = u16::try_from(decoded & 0x1fe).expect("custom offset");
        let index = usize::from(offset / 2);
        // FS-UAE wait_cpu_cycle_read samples halfway through the transfer.
        let data_clock = self.access - 2;
        match offset {
            custom::INTREQR => {
                self.advance_to(data_clock);
                self.memory.custom_regs[index] |= self.requests;
            }
            custom::VPOSR | custom::VHPOSR => {
                self.memory.custom_regs[index] = self.chipset.beam_sample(offset, self.data_hpos());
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

    fn register_written(&mut self, addr: u32) {
        if self.timed
            && addr >= super::SLOW_RAM_BASE
            && self.memory.decode_address(addr) & !1
                == super::CUSTOM_BASE + u32::from(custom::BPLCON0)
        {
            let value = self.memory.custom_regs[usize::from(custom::BPLCON0 / 2)];
            self.chipset.external_sync(value, self.data_hpos());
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
        (elapsed, self.requests)
    }
}

impl AddressBus for CpuBus<'_> {
    fn sampled_ipl(&self, current: u32) -> u32 {
        self.ipl.unwrap_or(current)
    }

    fn ipl_hold_sample(&mut self) {
        self.hold_ipl = true;
    }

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
        self.memory.read_byte(addr)
    }

    fn read_word(&mut self, addr: u32) -> u16 {
        self.transfer(addr, false);
        self.memory.read_word(addr)
    }

    fn read_long(&mut self, addr: u32) -> u32 {
        (u32::from(self.read_word(addr)) << 16) | u32::from(self.read_word(addr.wrapping_add(2)))
    }

    fn write_byte(&mut self, addr: u32, value: u8) {
        self.transfer(addr, true);
        self.memory.write_byte(addr, value);
        self.register_written(addr);
    }

    fn write_word(&mut self, addr: u32, value: u16) {
        self.transfer(addr, true);
        self.memory.write_word(addr, value);
        self.register_written(addr);
    }

    fn write_long(&mut self, addr: u32, value: u32) {
        let [a, b, c, d] = value.to_be_bytes();
        self.write_word(addr, u16::from_be_bytes([a, b]));
        self.write_word(addr.wrapping_add(2), u16::from_be_bytes([c, d]));
    }
}
