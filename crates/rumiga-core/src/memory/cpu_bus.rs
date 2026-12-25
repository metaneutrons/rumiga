// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Timing for one CPU step. Only the instruction runner owns a clock.
//! Host inspection, DMA and direct memory access never incur CPU stalls.

use super::{
    AmigaMemory, CHIP_WINDOW_END, CIA_B_BASE, CIA_BANK_START, CIA_END, CUSTOM_BASE, CUSTOM_END,
    CpuClock, PCMCIA_COMMON_START,
    fetch_020::{AfterTransfer, COLOUR, FAST_READ, refill_shift},
    instruction_cache::FetchMode,
};
use crate::{
    cia::E_CLOCK, custom, emulator::CustomBus, events::LINE_CLOCKS, playfield::BitplaneLine,
};
use m68k::{AddressBus, CpuType};

// The reset prefetch precedes the first observed instruction. Raw CPU
// resets can also leave the two reads for the first step to perform.
pub const RESET_FETCH_CLOCKS: u64 = 8;
const TRANSFER: u32 = 4;
const CHIP16: core::ops::Range<u32> = 0x00d0_0000..CUSTOM_END;

impl AmigaMemory {
    pub(crate) fn sync_cia_bus(&mut self, base_clock: u64) {
        let period = self.config.cia_period();
        let ticks = base_clock * u64::from(period / E_CLOCK);
        self.cia.get_mut().sync_bus(ticks, period);
    }

    pub(crate) fn timed_sprite_dma(&self) -> bool {
        self.timed_cpu_bus() || self.stock_020()
    }

    pub(crate) fn timed_cpu_bus(&self) -> bool {
        self.config.cpu_type == CpuType::M68000 && !self.config.gayle_cia_decode
    }
}

#[derive(Clone, Copy)]
enum Access020 {
    // A stopped CPU resumes directly with exception entry.
    Wake,
    Pending {
        pc: u32,
        clock: CpuClock,
    },
    Active {
        clock: CpuClock,
        ticks: u32,
        overlap: u32,
        tail: AfterTransfer,
    },
}

// The interpreter delivers the interrupt in the same step as the
// interrupted instruction. Time the frame separately, after the
// instruction's own refill. A format-0 frame has three writes and
// one vector read. Master mode can add three throwaway writes.
#[derive(Clone, Copy)]
struct EntryTransfer {
    chip: bool,
    split: bool,
}

#[derive(Default)]
struct InterruptEntry {
    return_pc: Option<u32>,
    transfers: [Option<EntryTransfer>; 7],
}

pub struct CpuBus<'a> {
    pub(super) devices: CustomBus<'a>,
    line: &'a mut BitplaneLine,
    start: u64,
    advanced: u64,
    advanced_phase: u32,
    access: u64,
    waits: u32,
    requests: u16,
    timed: bool,
    access_020: Option<Access020>,
    interrupt: Option<InterruptEntry>,
    mode: FetchMode,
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
            advanced_phase: 0,
            access: if refill_opcode {
                start.saturating_sub(RESET_FETCH_CLOCKS)
            } else {
                start
            },
            waits: 0,
            requests: 0,
            timed,
            access_020: None,
            interrupt: None,
            mode: FetchMode::default(),
            ipl: None,
            hold_ipl: false,
            cia_clear: None,
            intena: None,
        }
    }

    fn advance_to(&mut self, time: u64) {
        self.advance_to_phase(time, 0);
    }

    fn advance_to_phase(&mut self, time: u64, phase: u32) {
        if (time, phase) > (self.advanced, self.advanced_phase) {
            let start = u32::try_from(self.line_clock(self.advanced)).expect("one scanline");
            let end = u32::try_from(self.line_clock(time)).expect("one instruction");
            self.requests |= self.devices.advance_devices(
                self.line,
                self.advanced,
                start..end,
                [self.advanced_phase, phase],
            );
            self.advanced = time;
            self.advanced_phase = phase;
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
        self.ipl =
            Some(
                self.devices
                    .cpu_level(self.requests, line_clock, 0, self.line.spill.as_deref()),
            );
    }

    fn transfer(&mut self, addr: u32, write: bool) {
        if !self.timed {
            return;
        }
        self.sample_ipl();
        let begin = self.access;
        self.access += u64::from(TRANSFER);
        if (CIA_B_BASE..CIA_END).contains(&addr) {
            let extra = self.cia_transfer(addr, begin, write) - TRANSFER;
            self.waits += extra;
            self.access += u64::from(extra);
        } else if begin >= self.start && self.devices.memory.on_chip_bus(addr, write) {
            let wait = self.chip_wait(begin);
            self.waits += wait;
            self.access += u64::from(wait);
            if write || self.devices.blitter.active() {
                self.advance_to(self.access - 2);
            }
            if addr >= super::SLOW_RAM_BASE {
                self.sample_register(addr, write, self.access - 2);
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
                // Arbitrate before consuming the slot. A 020 request
                // can land in its second half, after a disk FIFO word
                // would otherwise already have left the queue.
                let slot_start = if self.timed {
                    time
                } else {
                    time - (line_clock & 1)
                };
                self.advance_to(slot_start);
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

    fn custom_offset(&self, addr: u32) -> Option<u16> {
        let decoded = self.devices.memory.decode_address(addr);
        (super::CUSTOM_BASE..super::CUSTOM_END)
            .contains(&decoded)
            .then(|| u16::try_from(decoded & 0x1fe).expect("custom offset"))
    }

    // FS-UAE 3.2.35 custom_wget_1. On OCS a CPU read strobes
    // a write-only register with the preceding bus word. CLR relies on
    // it by accident, as the 68000 reads before it writes. The
    // read itself sees open bus on an uncontested CPU slot.
    fn strobe_ocs_register(&mut self, addr: u32, byte: bool) -> bool {
        if !self.timed || addr < super::SLOW_RAM_BASE || self.devices.chipset.aga {
            return false;
        }
        let Some(offset @ (custom::COLOR00..=custom::COLOR31 | custom::AUD0LCH..=custom::AUD3DAT)) =
            self.custom_offset(addr)
        else {
            return false;
        };
        self.advance_to(self.access - 2);
        let h = u16::try_from(self.data_hpos()).expect("one instruction");
        let bus = self.devices.memory.data_bus;
        let value = if byte {
            u16::from_be_bytes([bus.to_be_bytes()[1]; 2])
        } else {
            bus
        };
        self.devices.memory.custom_regs[usize::from(offset / 2)] = value;
        self.devices.audio.log.now = self.devices.line_start + self.line_clock(self.access - 2);
        self.devices.write_at_slot(self.line, h, offset, value);
        self.devices.memory.data_bus = u16::MAX;
        true
    }

    fn palette_read(&self, addr: u32) -> Option<u16> {
        let pf = &*self.devices.playfield;
        if !custom::palette_read_mode(self.devices.chipset.aga, pf.bplcon2) {
            return None;
        }
        let offset = self.custom_offset(addr)?;
        (custom::COLOR00..=custom::COLOR31)
            .contains(&offset)
            .then(|| {
                self.devices
                    .read_palette(usize::from((offset - custom::COLOR00) / 2))
            })
    }

    // Without a timed raster the latch holds whole lines only.
    fn latch_untimed_collisions(&mut self, addr: u32) {
        if !self.devices.memory.timed_sprite_dma()
            && self.custom_offset(addr) == Some(custom::CLXDAT)
        {
            self.devices.memory.custom_regs[usize::from(custom::CLXDAT / 2)] =
                self.devices.playfield.collisions.take();
        }
    }

    fn load_word(&mut self, addr: u32) -> u16 {
        self.latch_untimed_collisions(addr);
        self.palette_read(addr)
            .unwrap_or_else(|| self.devices.memory.read_word(addr))
    }

    fn sample_register(&mut self, addr: u32, write: bool, data_clock: u64) {
        let Some(offset) = self.custom_offset(addr) else {
            return;
        };
        let hpos = self.line_clock(data_clock) / 2;
        if write {
            if matches!(offset, custom::BPL1MOD | custom::BPL2MOD) {
                let h = u16::try_from(hpos).expect("one instruction");
                self.line.dma.before_modulo_write(
                    h,
                    offset,
                    self.devices.memory.read_custom_reg(offset),
                );
            }
            return;
        }
        let index = usize::from(offset / 2);
        match offset {
            custom::DSKBYTR if self.devices.memory.stock_020() => {
                self.devices
                    .clock_disk(u16::try_from(hpos).expect("one instruction") % LINE_CLOCKS);
            }
            custom::DMACONR if self.devices.memory.stock_020() => {
                // FS-UAE custom.cpp DMACONR samples the live blitter
                // at the read strobe. The flags persist until the next
                // sample or control write and never enable DMA channels.
                self.advance_to(data_clock);
                let status = self.devices.blitter.status(self.devices.chipset.dmacon);
                self.devices.chipset.dmacon = status;
                self.devices.memory.custom_regs[index] = status;
            }
            custom::CLXDAT => {
                self.advance_to(data_clock);
                let h = u16::try_from(hpos).expect("one instruction");
                // WinUAE 07491870, PAL A500 and A1200. The latch lags the
                // color output by one colour clock.
                self.devices
                    .detect_collisions(self.line, h.saturating_sub(1));
                self.devices.memory.custom_regs[index] = self.devices.playfield.collisions.take();
            }
            custom::INTREQR => {
                self.advance_to(data_clock);
                self.devices.memory.custom_regs[index] |= self.requests;
                let slot = u16::try_from(hpos % u64::from(LINE_CLOCKS)).expect("line slot");
                if self.devices.floppy.completes_read_at(slot) {
                    self.devices.memory.custom_regs[index] |= custom::INT_DSKBLK;
                }
            }
            custom::VPOSR | custom::VHPOSR => {
                self.devices.memory.custom_regs[index] =
                    self.devices.chipset.beam_sample(offset, hpos);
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
        if (self.timed || matches!(self.access_020, Some(Access020::Active { .. })))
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
            if !self.timed {
                // Untimed stores are normally handled at retirement.
                // This store already reached the pins at the CIA strobe.
                self.devices.memory.cia_b_prb_dirty = false;
                self.devices.update_disk_status();
            }
        }
        if let Some(Access020::Active { clock, ticks, .. }) = self.access_020
            && self.devices.chipset.aga
            && (CUSTOM_BASE..CUSTOM_END).contains(&self.devices.memory.decode_address(addr))
            && self.devices.memory.reg_write_log.len() > pending
            && let Some(&(offset, value)) = self.devices.memory.reg_write_log.last()
        {
            let strobe = self.start * 2 + u64::from(clock.phase + ticks - COLOUR / 2);
            match offset {
                custom::COPJMP1 | custom::COPJMP2
                    if self.devices.copper.enabled
                        && self.devices.copper.state == crate::copper::CopperExecState::Execute =>
                {
                    // A CPU strobe during WAIT starts at the current
                    // even slot, or at the next even slot for an odd write.
                    self.devices.memory.reg_write_log.pop();
                    self.devices.dispatch_register_write(offset, value);
                }
                custom::INTENA | custom::INTREQ => {
                    if offset == custom::INTREQ && value & custom::INT_SETCLR == 0 {
                        // Acknowledge requests that arrived before the strobe.
                        self.devices.chipset.intreq |= self.requests;
                        self.requests = 0;
                    }
                    let old_enable = self.devices.chipset.intena;
                    let old_request = self.devices.chipset.intreq;
                    self.devices.memory.reg_write_log.pop();
                    self.devices.dispatch_register_write(offset, value);
                    self.devices
                        .chipset
                        .delay_ipl_write(strobe, old_enable, old_request);
                }
                custom::ADKCON | custom::AUD0LCH..=custom::AUD3DAT => {
                    // These take effect at the strobe. The last half of a
                    // 020 transfer can cross the next Paula reload.
                    self.devices.audio.log.now =
                        self.devices.line_start + self.line_clock(strobe / 2);
                    self.devices.memory.reg_write_log.pop();
                    self.devices.dispatch_register_write(offset, value);
                }
                custom::BPL1PTH..=custom::BPL8PTL
                | custom::BPLCON1
                | custom::BPLCON2
                | custom::BPLCON3
                | custom::BPLCON4
                | custom::COLOR00..=custom::COLOR31 => {
                    let h =
                        u16::try_from(self.line_clock(strobe / 2) / 2).expect("one instruction");
                    self.devices.memory.reg_write_log.pop();
                    self.devices.write_at_slot(self.line, h, offset, value);
                }
                custom::CLXCON | custom::CLXCON2 => {
                    // The masks apply to the pixels fetched up to here.
                    self.advance_to(strobe / 2);
                    let h =
                        u16::try_from(self.line_clock(strobe / 2) / 2).expect("one instruction");
                    self.devices.memory.reg_write_log.pop();
                    self.devices.write_at_slot(self.line, h, offset, value);
                }
                custom::DMACON => {
                    let h =
                        u16::try_from(self.line_clock(strobe / 2) / 2).expect("one instruction");
                    self.devices.memory.reg_write_log.pop();
                    // On enable compute_spcflag_copper excludes the
                    // slot in which DMACON was written.
                    let enabled = self.devices.copper.enabled;
                    let paused = self.devices.blitter.busy
                        && !self.devices.chipset.dmaen(custom::DMA_BLITTER)
                        && !self.line_clock(strobe / 2).is_multiple_of(2)
                        && !self.devices.reserved_slot(
                            self.line,
                            h % LINE_CLOCKS,
                            h >= LINE_CLOCKS,
                        );
                    self.devices.write_at_slot(self.line, h, offset, value);
                    // decide_blitter processes the entire strobe slot on
                    // resume, even when the 020 reached its second half.
                    if paused && self.devices.chipset.dmaen(custom::DMA_BLITTER) {
                        let clock = self.line_clock(strobe / 2);
                        self.requests |= self.devices.advance_blitter_at(clock, 1);
                    }
                    if !enabled && self.devices.copper.enabled {
                        self.devices.copper.enabled = false;
                        let end = clock.phase + ticks;
                        self.advance_to_phase(self.start + u64::from(end / 2), end & 1);
                        self.devices.copper.enabled = true;
                    }
                }
                custom::BLTSIZE | custom::BLTSIZV | custom::BLTSIZH => {
                    // The size transfer precedes exception entry even
                    // when both occur in one interpreter step. Start
                    // counting DMA slots after the transfer completes.
                    let end = clock.phase + ticks;
                    self.advance_to_phase(self.start + u64::from(end / 2), end & 1);
                    self.devices.memory.reg_write_log.pop();
                    self.devices.dispatch_register_write(offset, value);
                }
                custom::DSKLEN | custom::DSKSYNC => {
                    // DISK_update advances the old state up to the write.
                    // An unchanged DSKSYNC does not clock the drive.
                    if offset == custom::DSKLEN || self.devices.floppy.dsksync != value {
                        let h = u16::try_from(self.line_clock(strobe / 2) / 2)
                            .expect("one instruction");
                        self.devices.clock_disk(h % LINE_CLOCKS);
                    }
                    self.devices.memory.reg_write_log.pop();
                    self.devices.dispatch_register_write(offset, value);
                }
                _ => {}
            }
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
            } else if matches!(offset, custom::ADKCON | custom::AUD0LCH..=custom::AUD3DAT) {
                self.devices.audio.log.now =
                    self.devices.line_start + self.line_clock(self.access - 2);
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
            } else if custom::bitplane_pointers(self.devices.chipset.aga).contains(&offset)
                || matches!(
                    offset,
                    custom::DDFSTRT
                        | custom::DDFSTOP
                        | custom::BPLCON1
                        | custom::BPLCON2
                        | custom::BPLCON3
                        | custom::CLXCON
                        | custom::COLOR00..=custom::COLOR31
                )
            {
                // Replaying the write at retirement would undo intervening fetches.
                self.devices.memory.reg_write_log.pop();
                self.devices.write_at_slot(self.line, h, offset, value);
            }
        }
        if addr >= super::SLOW_RAM_BASE
            && self.devices.memory.decode_address(addr) & !1
                == super::CUSTOM_BASE + u32::from(custom::BPLCON0)
        {
            let value = self.devices.memory.custom_regs[usize::from(custom::BPLCON0 / 2)];
            let h = if self.timed {
                self.data_hpos()
            } else if let Some(Access020::Active { clock, ticks, .. }) = self.access_020 {
                let strobe = self.start + u64::from((clock.phase + ticks - COLOUR / 2) / 2);
                self.line_clock(strobe) / 2
            } else {
                return;
            };
            self.devices.chipset.external_sync(value, h);
            // Timestamp the Denise change independently of the Agnus
            // register update at retirement.
            self.line.record_display(
                u16::try_from(h).expect("one instruction"),
                self.devices.playfield,
                custom::BPLCON0,
                value,
            );
        }
    }

    pub(crate) fn begin_step(&mut self, cpu: &m68k::CpuCore, clock: CpuClock) {
        if !self.devices.memory.stock_020() {
            return;
        }
        self.advanced_phase = clock.phase;
        if cpu.is_stopped() {
            self.access_020 = Some(Access020::Wake);
            return;
        }
        self.mode = cpu.into();
        self.access_020 = Some(Access020::Pending { pc: cpu.pc, clock });
    }

    // CPUEMU_21 op_4e73: restore the mode before prefetch, even
    // when an interrupt follows the RTE in the same interpreter step.
    // Sample IPL again after the frame and before the target refill.
    fn rte_word(&mut self, addr: u32, value: u16) {
        let Some(Access020::Active {
            clock,
            ticks,
            overlap,
            tail: AfterTransfer::RteFrame { format_addr },
        }) = self.access_020
        else {
            return;
        };
        if addr.wrapping_add(6) == format_addr {
            self.mode = self.mode.with_sr(value);
        } else if addr == format_addr {
            let internal = 6_u32 + 4;
            let sample =
                self.start * 2 + u64::from(clock.phase + ticks + internal.saturating_sub(overlap));
            self.advance_to_phase(sample / 2, (sample & 1) as u32);
            self.devices.chipset.advance_ipl(sample);
            self.ipl = Some(self.devices.cpu_level(
                self.requests,
                self.line_clock(sample / 2),
                (sample & 1) as u32,
                self.line.spill.as_deref(),
            ));
            self.access_020 = Some(Access020::Active {
                clock,
                ticks,
                overlap,
                tail: AfterTransfer::Branch { internal },
            });
        }
    }

    fn transfer_plan_020(
        &mut self,
        access: Access020,
        addr: u32,
        write: bool,
    ) -> Option<(CpuClock, u32, AfterTransfer)> {
        match access {
            Access020::Wake => None,
            Access020::Pending { pc, clock } => {
                let (head, tail) = self.data_access(pc, clock, write, self.mode)?;
                if matches!(tail, AfterTransfer::RteProbe) {
                    // m68k 58948fa decode.rs probes SP+6 before pulling
                    // the frame. FS-UAE op_4e73_21 only charges the final
                    // format read and overlaps it with 6+4 internal ticks.
                    self.access_020 = Some(Access020::Active {
                        clock,
                        ticks: 0,
                        overlap: 0,
                        tail: AfterTransfer::RteFrame { format_addr: addr },
                    });
                    return None;
                }
                Some((clock, head, tail))
            }
            Access020::Active {
                clock,
                ticks,
                tail,
                overlap,
            } => {
                let (head, next) = tail.next(self, clock, ticks, overlap);
                Some((clock, head, next))
            }
        }
    }

    fn record_entry_transfer_020(
        &mut self,
        access: Access020,
        addr: u32,
        write: bool,
        split: bool,
    ) -> bool {
        let memory = &*self.devices.memory;
        // CPUEMU_21 op_4e40 goes directly to Exception_normal.
        // TRAP uses the same format-0 frame, vector and handler refill
        // as a waking interrupt, without an interrupted instruction.
        if write
            && self.interrupt.is_none()
            && let Access020::Pending { pc, .. } = access
            && matches!(memory.program_bytes(pc), Some([0x4e, 0x40..=0x4f, ..]))
        {
            self.access_020 = Some(Access020::Wake);
            self.interrupt = Some(InterruptEntry::default());
        }
        if let Some(entry) = &mut self.interrupt {
            if let Some(slot) = entry.transfers.iter_mut().find(|t| t.is_none()) {
                *slot = Some(EntryTransfer {
                    chip: memory.on_chip_bus(addr, write),
                    split,
                });
            }
            return true;
        }
        false
    }

    fn transfer_020(&mut self, addr: u32, write: bool, split: bool) {
        let Some(access) = self.access_020 else {
            return;
        };
        if self.record_entry_transfer_020(access, addr, write, split) {
            return;
        }
        let memory = &*self.devices.memory;
        let cia = (CIA_BANK_START..CIA_END).contains(&addr);
        // FS-UAE fill_ce_banks. Empty $C0..$DF banks still arbitrate
        // on the chip bus. Empty fast RAM and the banks from $E0 (including
        // the Zorro II configuration space) are FAST32.
        let fast = (CHIP_WINDOW_END..PCMCIA_COMMON_START).contains(&addr)
            || (CUSTOM_END..super::ROM_END).contains(&addr);
        if !(memory.on_chip_bus(addr, write) || fast || cia) {
            return;
        }
        let Some((clock, head, tail)) = self.transfer_plan_020(access, addr, write) else {
            return;
        };
        let overlap = if fast {
            FAST_READ * if split { 2 } else { 1 }
        } else if !cia {
            let first = self.chip_slot_020(clock, head);
            if split {
                first + self.chip_slot_020(clock, head + first)
            } else {
                first
            }
        } else if addr >= CIA_B_BASE && matches!(AmigaMemory::cia_chip_select(addr), 1 | 2) {
            let request = self.start * 2 + u64::from(clock.phase + head);
            self.cia_transfer(addr, request, write)
        } else {
            // Gayle rejects aliases outside the two CIA pages.
            0
        };
        let ticks = head + overlap;
        self.sample_020(addr, write, clock, ticks);
        self.access_020 = Some(Access020::Active {
            clock,
            ticks,
            overlap,
            tail,
        });
    }

    fn sample_020(&mut self, addr: u32, write: bool, clock: CpuClock, ticks: u32) {
        if (CUSTOM_BASE..CUSTOM_END).contains(&addr) {
            // The final half colour clock follows the data strobe.
            let strobe = self.start + u64::from((clock.phase + ticks - COLOUR / 2) / 2);
            self.sample_register(addr, write, strobe);
        }
    }

    // FS-UAE mem_access_delay_long_{read,write}_ce020 brackets both
    // CHIP16 strobes with a single STORE/ADD_CE020_CYCLES pair. The
    // second word extends the operand without starting the ALU tail.
    fn chip16_low_word(&mut self, addr: u32, write: bool) -> bool {
        let Some(Access020::Active {
            clock,
            ticks,
            overlap,
            tail,
        }) = self.access_020
        else {
            return false;
        };
        if self.interrupt.is_some() || !CHIP16.contains(&addr) {
            return false;
        }
        let extra = self.chip_slot_020(clock, ticks);
        self.sample_020(addr, write, clock, ticks + extra);
        self.access_020 = Some(Access020::Active {
            clock,
            ticks: ticks + extra,
            overlap: overlap + extra,
            tail,
        });
        true
    }

    fn store_word(&mut self, addr: u32, value: u16) {
        let pending = self.devices.memory.reg_write_log.len();
        self.devices.memory.write_word(addr, value);
        self.register_written(addr, pending);
    }

    // FS-UAE 3.2.35 cia.cpp cia_wait_pre/post. Keep the half base
    // clock until after alignment. Advance to the request first, since
    // a field edge during the ROM fetches can reset the CIA reference.
    fn cia_transfer(&mut self, addr: u32, request: u64, write: bool) -> u32 {
        let period = self.devices.memory.config.cia_period();
        let ticks_per_base = u64::from(period / E_CLOCK);
        self.advance_to_phase(
            request / ticks_per_base,
            u32::from(!request.is_multiple_of(ticks_per_base)),
        );
        let align = self.devices.memory.cia.get_mut().wait(request, period);
        let strobe = request + u64::from(align) + ticks_per_base * u64::from(TRANSFER);
        self.advance_to_phase(
            strobe / ticks_per_base,
            u32::from(!strobe.is_multiple_of(ticks_per_base)),
        );
        if write {
            self.devices.memory.cia.get_mut().reschedule(
                AmigaMemory::cia_register(addr),
                strobe,
                period,
            );
        }
        u32::from(align + period)
    }

    // FS-UAE 3.2.35 custom.cpp sync_ce020 and wait_cpu_cycle_write_ce020.
    // Request the first aligned slot, arbitrate with DMA, then write one
    // colour clock after the grant. The tail lasts half a colour clock.
    pub(super) fn chip_slot_020(&mut self, clock: CpuClock, head: u32) -> u32 {
        let raster = u32::from(!self.start.is_multiple_of(2)) * 2 + clock.phase;
        let request = clock.origin + raster + head;
        let align = request.next_multiple_of(COLOUR) - request;
        let begin = self.start + u64::from((clock.phase + head + align) / 2);
        let wait = self.chip_wait(begin);
        let strobe = begin + u64::from(wait + COLOUR / 2);
        self.advance_to_phase(strobe, (clock.phase + head + align) & 1);
        align + wait * 2 + COLOUR + COLOUR / 2
    }

    // A subroutine can leave ROM through the stack write. Each
    // instruction-cache miss in Chip RAM needs its own DMA grant.
    fn branch_transfer(
        &mut self,
        pc: u32,
        mode: FetchMode,
        clock: &mut CpuClock,
        ticks: u32,
        overlap: u32,
        internal: u32,
    ) -> Option<u32> {
        // op_4e75_21 spends three internal clocks after reading the
        // return PC. Only the unused credit can cover a cached refill.
        let mut next = *clock;
        next.overlap = overlap;
        next.data_overlap = true;
        let ticks = ticks + next.internal(internal);
        self.refill_target(pc, mode, clock, next, ticks)
    }

    pub(super) fn refill_target(
        &mut self,
        pc: u32,
        mode: FetchMode,
        clock: &mut CpuClock,
        mut next: CpuClock,
        ticks: u32,
    ) -> Option<u32> {
        let memory = &mut *self.devices.memory;
        if let Some(extra) = memory.refill(pc, &mut next, mode) {
            return Some(clock.retire(ticks + extra, next.overlap, next.data_overlap));
        }
        if memory.overlay || pc & 1 != 0 {
            return None;
        }
        let target = pc & !3;
        let bytes = memory.chip_ram.get(target as usize..)?;
        let shift = refill_shift(pc, bytes)?;
        let extra = next.refill(target, shift, |addr, delta| {
            if self.devices.memory.instruction_cache.miss(addr, mode) {
                self.chip_slot_020(*clock, ticks + delta)
            } else {
                0
            }
        });
        Some(clock.retire(ticks + extra, next.overlap, next.data_overlap))
    }

    fn instruction_elapsed(
        &mut self,
        cpu: &mut m68k::CpuCore,
        clock: &mut CpuClock,
        nominal: u32,
        interrupted: Option<u32>,
    ) -> u32 {
        if let Some(Access020::Active {
            ticks,
            overlap,
            tail,
            ..
        }) = self.access_020
        {
            if let AfterTransfer::Branch { internal } = tail
                && let Some(elapsed) = self.branch_transfer(
                    interrupted.unwrap_or(cpu.pc),
                    if interrupted.is_some() {
                        self.mode
                    } else {
                        FetchMode::from(&*cpu)
                    },
                    clock,
                    ticks,
                    overlap,
                    internal,
                )
            {
                return elapsed;
            }
            if let Some(elapsed) = tail.finish(self, clock, ticks, overlap) {
                return elapsed;
            }
        }
        self.elapsed(cpu, clock, nominal, self.mode, interrupted)
    }

    pub(crate) fn cpu_elapsed(
        &mut self,
        cpu: &mut m68k::CpuCore,
        clock: &mut CpuClock,
        nominal: u32,
    ) -> u32 {
        let Some(entry) = self.interrupt.take() else {
            return self.instruction_elapsed(cpu, clock, nominal, None);
        };
        // m68k 58948fa service_interrupt adds 44 nominal clocks. The
        // cycle-exact 020 uses the actual frame, vector and handler bus
        // accesses instead (FS-UAE Exception_normal, fill_prefetch_020).
        let initial = *clock;
        let elapsed = if matches!(self.access_020, Some(Access020::Wake)) {
            0
        } else {
            self.instruction_elapsed(cpu, clock, nominal.saturating_sub(44), entry.return_pc)
        };
        let mut ticks = elapsed * 2 + clock.phase - initial.phase;
        let mut overlap = 0;
        for transfer in entry.transfers.into_iter().flatten() {
            overlap = 0;
            for _ in 0..=u8::from(transfer.split) {
                let cost = if transfer.chip {
                    self.chip_slot_020(initial, ticks)
                } else {
                    FAST_READ
                };
                ticks += cost;
                overlap += cost;
            }
        }
        *clock = initial;
        self.branch_transfer(cpu.pc, FetchMode::from(&*cpu), clock, ticks, overlap, 0)
            .unwrap_or_else(|| clock.retire(ticks, 0, false))
    }

    // The CPU reports nominal instruction clocks including ordinary bus
    // transfers. Add only the extra clocks consumed by the device.
    pub(crate) fn finish(mut self, nominal: u32, phase: u32) -> (u32, u16) {
        // Delayed internal sync can reach beyond a nominal instruction.
        // Never bill the same timer interval again on the next step.
        let advanced = u32::try_from(self.advanced - self.start).expect("one instruction");
        let elapsed = (nominal + self.waits).max(advanced);
        self.advance_to_phase(self.start + u64::from(elapsed), phase);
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
    fn interrupt_acknowledge(&mut self, _level: u8) -> u32 {
        if self.access_020.is_some() {
            self.interrupt = Some(InterruptEntry::default());
        }
        u32::MAX
    }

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
        if self.strobe_ocs_register(addr, true) {
            return u8::MAX;
        }
        self.transfer_020(addr, false, false);
        if let Some(color) = self.palette_read(addr) {
            return color.to_be_bytes()[(addr & 1) as usize];
        }
        self.latch_untimed_collisions(addr);
        self.devices.memory.read_byte(addr)
    }

    fn read_word(&mut self, addr: u32) -> u16 {
        self.transfer(addr, false);
        if self.strobe_ocs_register(addr, false) {
            return u16::MAX;
        }
        let frame = matches!(
            self.access_020,
            Some(Access020::Active {
                tail: AfterTransfer::RteFrame { .. },
                ..
            })
        );
        self.transfer_020(addr, false, addr & 3 == 3);
        let value = self.load_word(addr);
        if frame {
            self.rte_word(addr, value);
        }
        value
    }

    fn read_long(&mut self, addr: u32) -> u32 {
        // FS-UAE fill_ce_banks marks $D0..$DF as CHIP16. Sample each
        // word at its own strobe, including aligned VPOSR/VHPOSR pairs.
        if self.access_020.is_some() && !CHIP16.contains(&addr) {
            self.transfer_020(addr, false, addr & 3 != 0);
            return self.devices.memory.read_long(addr);
        }
        let high = self.read_word(addr);
        let next = addr.wrapping_add(2);
        let low = if self.chip16_low_word(next, false) {
            self.load_word(next)
        } else {
            self.read_word(next)
        };
        u32::from(high) << 16 | u32::from(low)
    }

    fn read_immediate_word(&mut self, addr: u32) -> u16 {
        if self.timed {
            return self.read_word(addr);
        }
        self.devices.memory.read_immediate_word(addr)
    }

    fn read_immediate_long(&mut self, addr: u32) -> u32 {
        if self.timed {
            self.read_long(addr)
        } else {
            self.devices.memory.read_immediate_long(addr)
        }
    }

    fn write_byte(&mut self, addr: u32, value: u8) {
        self.transfer(addr, true);
        self.transfer_020(addr, true, false);
        let pending = self.devices.memory.reg_write_log.len();
        self.devices.memory.write_byte(addr, value);
        self.register_written(addr, pending);
    }

    fn write_word(&mut self, addr: u32, value: u16) {
        self.transfer(addr, true);
        // mem_access_delay_word_write_ce020 splits a word
        // straddling a 32-bit bank boundary into two byte transfers.
        self.transfer_020(addr, true, addr & 3 == 3);
        self.store_word(addr, value);
    }

    fn write_long(&mut self, addr: u32, value: u32) {
        if let Some(entry) = &mut self.interrupt {
            entry.return_pc.get_or_insert(value);
        }
        // FS-UAE mem_access_delay_long_write_ce020 splits Chip RAM
        // writes only when they start on the last byte of a longword.
        if self.access_020.is_some() && addr < PCMCIA_COMMON_START - 3 {
            let split = if addr < CHIP_WINDOW_END {
                addr & 3 == 3
            } else {
                addr & 3 != 0
            };
            self.transfer_020(addr, true, split);
            self.devices.memory.write_long(addr, value);
            return;
        }
        let [a, b, c, d] = value.to_be_bytes();
        self.write_word(addr, u16::from_be_bytes([a, b]));
        let next = addr.wrapping_add(2);
        let low = u16::from_be_bytes([c, d]);
        if self.chip16_low_word(next, true) {
            self.store_word(next, low);
        } else {
            self.write_word(next, low);
        }
    }
}
