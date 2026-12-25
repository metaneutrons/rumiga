// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Amiga memory subsystem.
//!
//! Implements the Amiga memory map with chip RAM, slow RAM, fast RAM,
//! Kickstart ROM, custom chip registers, and CIA registers.

#![allow(
    clippy::cast_lossless,
    clippy::if_not_else,
    clippy::map_unwrap_or,
    clippy::option_if_let_else,
    clippy::redundant_locals,
    clippy::too_many_lines
)]

mod cpu_bus;
mod fetch_020;
mod instruction_cache;
pub(crate) use cpu_bus::{CpuBus, RESET_FETCH_CLOCKS};
pub use fetch_020::CpuClock;
pub use instruction_cache::InstructionCache;

use alloc::vec;
use alloc::vec::{Drain, Vec};
use core::cell::{Cell, RefCell};

use m68k::AddressBus;

use crate::a2065::A2065;
use crate::cia::CiaPair;
use crate::custom;
use crate::ide::AtaController;
use crate::network::MacAddress;
use crate::video::VideoStandard;

const CHIP_WINDOW_END: u32 = 0x0020_0000;
const SLOW_RAM_BASE: u32 = 0x00C0_0000;

/// Custom chip register address range.
const CUSTOM_BASE: u32 = 0x00DF_F000;
const CUSTOM_END: u32 = 0x00E0_0000;

/// Address bank routed through Gayle's CIA chip selects.
const CIA_BANK_START: u32 = 0x00BF_0000;
/// CIA-A base address (odd bytes).
const CIA_A_BASE: u32 = 0x00BF_E001;
/// CIA-B base address (even bytes).
const CIA_B_BASE: u32 = 0x00BF_D000;
/// CIA address space end.
const CIA_END: u32 = 0x00C0_0000;

/// Kickstart ROM base (256KB mapped at 0xFC0000 for 512KB ROM, or 0xF80000).
const ROM_BASE_256K: u32 = 0x00FC_0000;
const ROM_BASE_512K: u32 = 0x00F8_0000;
const ROM_END: u32 = 0x0100_0000;
pub(crate) const EC020_ADDRESS_MASK: u32 = 0x00ff_ffff;

/// PCMCIA and Gayle address spaces.
const PCMCIA_COMMON_START: u32 = 0x0060_0000;
const PCMCIA_COMMON_END: u32 = 0x00A0_0000;
const PCMCIA_ATTR_START: u32 = 0x00A0_0000;
const PCMCIA_ATTR_END: u32 = 0x00A8_0000;
const GAYLE_LOW_START: u32 = 0x00D8_0000;
// FS-UAE memory.cpp maps the clock bank over $DC. Without an RTC,
// cia.cpp clock_bget leaves both lanes floating.
const GAYLE_LOW_END: u32 = 0x00DC_0000;
const GAYLE_HIGH_START: u32 = 0x00DD_0000;
const GAYLE_HIGH_END: u32 = 0x00DF_0000;
const GAYLE_IDE_START: u32 = 0x00DA_0000;
const GAYLE_IDE_END: u32 = 0x00DA_4000;
const GAYLE_CS_ADDR: u32 = 0x00DA_8000;
const GAYLE_IRQ_ADDR: u32 = 0x00DA_9000;
const GAYLE_INT_ADDR: u32 = 0x00DA_A000;
const GAYLE_CFG_ADDR: u32 = 0x00DA_B000;
const GAYLE_IRQ_IDE: u8 = 0x80;
const IDE_DATA_REG: usize = 0x00;
const IDE_STATUS_REG: usize = 0x07;
const IDE_SECONDARY_REG: usize = 0x0400;
const IDE_SECONDARY_LAST_REG: usize = IDE_SECONDARY_REG + 5;
const IDE_DEVCON_REG: usize = 0x0406;
const IDE_DRVADDR_REG: usize = 0x0407;

/// Memory configuration for a specific Amiga model.
#[derive(Clone, Debug)]
pub struct MemoryConfig {
    /// Chip RAM size in bytes (512KB, 1MB, or 2MB).
    pub chip_ram_size: u32,
    /// Slow RAM size in bytes (0 or 512KB at 0xC00000).
    pub slow_ram_size: u32,
    /// Fast RAM size in bytes (0–8MB at 0x200000).
    pub fast_ram_size: u32,
    /// ROM size in bytes (256KB or 512KB).
    pub rom_size: u32,
    /// CPU type (M68000, M68020, etc).
    pub cpu_type: m68k::CpuType,
    /// Whether CIA accesses use Gayle/Fat Gary single-CIA chip-select decoding.
    pub gayle_cia_decode: bool,
    /// AGA identification registers (Alice and Lisa).
    pub aga: bool,
    /// Video standard the chipset runs at.
    ///
    /// Both standards were sold for every model this crate models, so this is a
    /// separate choice rather than a consequence of the model profile.
    pub video_standard: VideoStandard,
}

impl MemoryConfig {
    pub(crate) fn stock_020(&self) -> bool {
        self.gayle_cia_decode && fetch_020::is_020(self.cpu_type)
    }

    pub(crate) fn cia_period(&self) -> u8 {
        if self.stock_020() {
            crate::cia::E_CLOCK_020
        } else {
            crate::cia::E_CLOCK
        }
    }

    /// Amiga 500 default: 512KB chip, no slow or fast RAM, 256KB ROM.
    #[must_use]
    pub const fn a500() -> Self {
        Self {
            chip_ram_size: 512 * 1024,
            slow_ram_size: 0,
            fast_ram_size: 0,
            rom_size: 256 * 1024,
            cpu_type: m68k::CpuType::M68000,
            gayle_cia_decode: false,
            aga: false,
            video_standard: VideoStandard::Pal,
        }
    }

    /// Amiga 500+: 1MB chip, no slow, no fast, 512KB ROM.
    #[must_use]
    pub const fn a500_plus() -> Self {
        Self {
            chip_ram_size: 1024 * 1024,
            slow_ram_size: 0,
            fast_ram_size: 0,
            rom_size: 512 * 1024,
            cpu_type: m68k::CpuType::M68000,
            gayle_cia_decode: false,
            aga: false,
            video_standard: VideoStandard::Pal,
        }
    }

    /// Amiga 600: 1MB chip, Gayle IDE/CIA decode, 512KB ROM.
    #[must_use]
    pub const fn a600() -> Self {
        Self {
            chip_ram_size: 1024 * 1024,
            slow_ram_size: 0,
            fast_ram_size: 0,
            rom_size: 512 * 1024,
            cpu_type: m68k::CpuType::M68000,
            gayle_cia_decode: true,
            aga: false,
            video_standard: VideoStandard::Pal,
        }
    }

    /// Amiga 1200: 2MB chip, no slow, no fast, 512KB ROM.
    #[must_use]
    pub const fn a1200() -> Self {
        Self {
            chip_ram_size: 2 * 1024 * 1024,
            slow_ram_size: 0,
            fast_ram_size: 0,
            rom_size: 512 * 1024,
            cpu_type: m68k::CpuType::M68EC020,
            gayle_cia_decode: true,
            aga: true,
            video_standard: VideoStandard::Pal,
        }
    }
}

/// Number of word registers in the custom chip address space ($DFF000–$DFF1FF).
const CUSTOM_REG_COUNT: usize = 256;

/// The Amiga memory subsystem implementing m68k's `AddressBus` trait.
#[allow(clippy::struct_excessive_bools)]
pub struct AmigaMemory {
    config: MemoryConfig,
    // Last 68000 transfer or the A1200 instruction prefetch bus sample.
    pub(crate) data_bus: u16,
    // Whether the current instruction runs from ROM. Set before each step.
    rom_code: bool,
    pub(crate) instruction_cache: InstructionCache,
    /// Amiga chip RAM buffer.
    pub chip_ram: Vec<u8>,
    /// Optional slow RAM at $C00000.
    pub slow_ram: Vec<u8>,
    fast_ram: Vec<u8>,
    rom: Vec<u8>,
    /// Legacy diagnostic for ROM mutation; ROM loading must leave Kickstart bytes intact.
    pub rom_drive_step_patch_applied: bool,
    /// When true, ROM is overlaid at address 0 (after reset, before first write to CIA).
    pub overlay: bool,
    /// Shadow copy of custom chip registers (256 words at offsets $000–$1FE).
    pub custom_regs: [u16; CUSTOM_REG_COUNT],
    /// Log of register writes this scanline: (offset, value) pairs.
    reg_write_log: Vec<(u16, u16)>,
    /// CIA-A PRA shadow (bit 0 = OVL).
    pub cia_a_pra: u8,
    /// Set when CIA-B PRB is written (disk controller needs to process it).
    pub cia_b_prb_dirty: bool,
    /// Disk status bits for CIA-A PRA (bits 2-5), updated by emulator from floppy state.
    pub disk_status: u8,
    /// Left mouse button state.
    pub mouse_left: bool,
    /// Primary fire input on port 2, active low on CIA-A PA7.
    pub(crate) joystick_fire: bool,
    /// CIA pair (A and B) — lives here so `AddressBus` can read/write registers.
    pub cia: RefCell<CiaPair>,
    /// DSKBYTR shadow register for read-clearing behavior.
    pub dskbytr: Cell<u16>,
    /// Gayle INTREQ shadow register.
    pub gayle_irq: u8,
    /// Gayle INTENA shadow register.
    pub gayle_intena: u8,
    /// Gayle CONFIG shadow register.
    pub gayle_config: u8,
    /// Gayle Status shadow register.
    pub gayle_status: u8,
    /// Gayle ID read sequence counter.
    pub gayle_id_cnt: Cell<u8>,
    /// Gayle IDE controller.
    pub ide: RefCell<AtaController>,
    /// Optional A2065-compatible Zorro II Ethernet card.
    pub a2065: RefCell<A2065>,
}

/// Contents of the bus and attached devices, detached from their runtime cells.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct MemoryState {
    pub config: MemoryConfig,
    pub data_bus: u16,
    pub chip_ram: Vec<u8>,
    pub slow_ram: Vec<u8>,
    pub fast_ram: Vec<u8>,
    pub rom: Vec<u8>,
    pub rom_drive_step_patch_applied: bool,
    pub overlay: bool,
    pub custom_regs: [u16; CUSTOM_REG_COUNT],
    pub reg_write_log: Vec<(u16, u16)>,
    pub cia_a_pra: u8,
    pub cia_b_prb_dirty: bool,
    pub disk_status: u8,
    pub mouse_left: bool,
    pub joystick_fire: bool,
    pub cia: CiaPair,
    pub dskbytr: u16,
    pub gayle_irq: u8,
    pub gayle_intena: u8,
    pub gayle_config: u8,
    pub gayle_status: u8,
    pub gayle_id_cnt: u8,
    pub ide: AtaController,
    pub a2065: crate::a2065::A2065State,
}

/// Instruction bus state kept across suspend and resume.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CpuTiming {
    pub clock: CpuClock,
    pub instruction_cache: InstructionCache,
}

impl AmigaMemory {
    pub(crate) fn into_state(self, clock: CpuClock) -> (MemoryState, CpuTiming) {
        let timing = CpuTiming {
            clock,
            instruction_cache: self.instruction_cache,
        };
        let memory = MemoryState {
            config: self.config,
            data_bus: self.data_bus,

            chip_ram: self.chip_ram,
            slow_ram: self.slow_ram,
            fast_ram: self.fast_ram,
            rom: self.rom,
            rom_drive_step_patch_applied: self.rom_drive_step_patch_applied,
            overlay: self.overlay,
            custom_regs: self.custom_regs,
            reg_write_log: self.reg_write_log,
            cia_a_pra: self.cia_a_pra,
            cia_b_prb_dirty: self.cia_b_prb_dirty,
            disk_status: self.disk_status,
            mouse_left: self.mouse_left,
            joystick_fire: self.joystick_fire,
            cia: self.cia.into_inner(),
            dskbytr: self.dskbytr.into_inner(),
            gayle_irq: self.gayle_irq,
            gayle_intena: self.gayle_intena,
            gayle_config: self.gayle_config,
            gayle_status: self.gayle_status,
            gayle_id_cnt: self.gayle_id_cnt.into_inner(),
            ide: self.ide.into_inner(),
            a2065: self.a2065.into_inner().into_state(),
        };
        (memory, timing)
    }
}

impl MemoryState {
    pub(crate) fn into_memory(self, instruction_cache: InstructionCache) -> AmigaMemory {
        AmigaMemory {
            config: self.config,
            data_bus: self.data_bus,
            rom_code: false,
            instruction_cache,
            chip_ram: self.chip_ram,
            slow_ram: self.slow_ram,
            fast_ram: self.fast_ram,
            rom: self.rom,
            rom_drive_step_patch_applied: self.rom_drive_step_patch_applied,
            overlay: self.overlay,
            custom_regs: self.custom_regs,
            reg_write_log: self.reg_write_log,
            cia_a_pra: self.cia_a_pra,
            cia_b_prb_dirty: self.cia_b_prb_dirty,
            disk_status: self.disk_status,
            mouse_left: self.mouse_left,
            joystick_fire: self.joystick_fire,
            cia: self.cia.into(),
            dskbytr: self.dskbytr.into(),
            gayle_irq: self.gayle_irq,
            gayle_intena: self.gayle_intena,
            gayle_config: self.gayle_config,
            gayle_status: self.gayle_status,
            gayle_id_cnt: self.gayle_id_cnt.into(),
            ide: self.ide.into(),
            a2065: self.a2065.into_device().into(),
        }
    }
}

impl CpuTiming {
    pub(crate) fn valid(&self, cpu: m68k::CpuType, config: &MemoryConfig) -> bool {
        self.clock.valid(cpu)
            && if fetch_020::is_020(cpu) {
                self.instruction_cache.valid(
                    ROM_END.saturating_sub(config.rom_size),
                    config.chip_ram_size,
                )
            } else {
                self.instruction_cache == InstructionCache::default()
            }
    }
}

impl MemoryState {
    pub(crate) fn matches_configuration(
        &self,
        cpu: m68k::CpuType,
        chipset: &crate::chipset::ChipsetState,
    ) -> bool {
        let config = &self.config;
        self.chip_ram.len() == config.chip_ram_size as usize
            && self.slow_ram.len() == config.slow_ram_size as usize
            && self.fast_ram.len() == config.fast_ram_size as usize
            && self.rom.len() == config.rom_size as usize
            && !self.chip_ram.is_empty()
            && !self.rom.is_empty()
            && config.cpu_type == cpu
            && config.video_standard == chipset.video_standard
            && config.aga == chipset.aga
    }
}

impl AmigaMemory {
    /// Create a new memory subsystem with the given configuration.
    ///
    /// ROM data must be loaded separately via [`Self::load_rom`].
    #[must_use]
    pub fn new(config: MemoryConfig) -> Self {
        let chip_ram = vec![0u8; config.chip_ram_size as usize];
        let slow_ram = vec![0u8; config.slow_ram_size as usize];
        let fast_ram = vec![0u8; config.fast_ram_size as usize];
        let rom = vec![0xFFu8; config.rom_size as usize];
        let mut custom_regs = [0; CUSTOM_REG_COUNT];
        custom_regs[(custom::BEAMCON0 / 2) as usize] = custom::BEAMCON0_PAL;

        Self {
            config,
            data_bus: u16::MAX,
            rom_code: false,
            instruction_cache: InstructionCache::default(),
            chip_ram,
            slow_ram,
            fast_ram,
            rom,
            rom_drive_step_patch_applied: false,
            overlay: true,
            custom_regs,
            reg_write_log: Vec::new(),
            cia_a_pra: 0,
            cia_b_prb_dirty: false,
            disk_status: 0x3C, // Default: all status bits high (no drive selected state)
            mouse_left: false,
            joystick_fire: false,
            cia: RefCell::new(CiaPair::new()),
            dskbytr: Cell::new(0),
            gayle_irq: 0,
            gayle_intena: 0,
            gayle_config: 0,
            gayle_status: 0,
            gayle_id_cnt: Cell::new(0),
            ide: RefCell::new(AtaController::new()),
            a2065: RefCell::new(A2065::new_disabled()),
        }
    }

    /// Enable an A2065-compatible Ethernet card in the Zorro II autoconfig chain.
    pub fn enable_a2065(&self, mac_address: MacAddress) {
        self.a2065.borrow_mut().enable(mac_address);
    }

    /// Remove the emulated A2065-compatible Ethernet card from the memory map.
    pub fn disable_a2065(&self) {
        self.a2065.borrow_mut().disable();
    }

    /// Load ROM data.
    ///
    /// # Panics
    /// Panics if `data` length doesn't match configured ROM size.
    pub fn load_rom(&mut self, data: &[u8]) {
        assert_eq!(
            data.len(),
            self.config.rom_size as usize,
            "ROM data size mismatch: expected {}, got {}",
            self.config.rom_size,
            data.len()
        );
        self.rom.copy_from_slice(data);
        self.rom_drive_step_patch_applied = false;
    }

    fn gayle_ide_register(addr: u32) -> Option<usize> {
        if !(GAYLE_IDE_START..GAYLE_IDE_END).contains(&addr) {
            return None;
        }

        // FS-UAE/WinUAE-compatible Gayle alias decode. Bits A5 and A13 do not
        // select the ATA register; bit A12 selects the control block.
        let offset = addr & 0xFFFF;
        Some(((offset & !0x2020_u32) >> 2) as usize)
    }

    const fn cia_register(addr: u32) -> u8 {
        ((addr >> 8) & 0x0F) as u8
    }

    const fn cia_chip_select(addr: u32) -> u8 {
        ((addr >> 12) & 0x03) as u8
    }

    const fn cia_write_selects_a(&self, addr: u32) -> bool {
        let cs = Self::cia_chip_select(addr);
        if self.config.gayle_cia_decode {
            cs == 2
        } else {
            cs & 1 == 0
        }
    }

    const fn cia_write_selects_b(&self, addr: u32) -> bool {
        let cs = Self::cia_chip_select(addr);
        if self.config.gayle_cia_decode {
            cs == 1
        } else {
            cs & 2 == 0
        }
    }

    fn read_cia_a_register(&self, reg: u8) -> u8 {
        if reg == 0 {
            // PRA: mix output bits with hardware input bits.
            // Bits 0-1: output (OVL, LED)
            // Bits 2-5: disk status (from emulator's floppy controller)
            // Bits 6-7: joystick fire buttons (active low = 1 when not pressed)
            let cia = self.cia.borrow();
            let output_bits = self.cia_a_pra & cia.cia_a.ddra;
            let mut input_bits: u8 = self.disk_status & 0x3C;
            if !self.mouse_left {
                input_bits |= 0x40; // Bit 6 high when not pressed
            }
            if !self.joystick_fire {
                input_bits |= 0x80;
            }
            output_bits | (input_bits & !cia.cia_a.ddra)
        } else {
            self.cia.borrow_mut().cia_a.read(reg)
        }
    }

    fn read_cia_b_register(&self, reg: u8) -> u8 {
        self.cia.borrow_mut().cia_b.read(reg)
    }

    fn write_cia_a_register(&mut self, reg: u8, value: u8) {
        self.cia.get_mut().write_a(reg, value);
        if reg == 0 {
            self.cia_a_pra = value;
            // CIA-A PRA bit 0: 0 disables overlay (chip RAM at $0).
            self.overlay = value & 1 != 0;
        }
    }

    fn write_cia_b_register(&mut self, reg: u8, value: u8) {
        self.cia.borrow_mut().cia_b.write(reg, value);
        if reg == 1 {
            self.cia_b_prb_dirty = true;
        }
    }

    fn read_cia_word(&self, addr: u32) -> Option<u16> {
        if !(CIA_B_BASE..CIA_END).contains(&addr) {
            return None;
        }

        let reg = Self::cia_register(addr);
        let cs = Self::cia_chip_select(addr);
        let mut value = match cs {
            0 if !self.config.gayle_cia_decode => {
                (u16::from(self.read_cia_b_register(reg)) << 8)
                    | u16::from(self.read_cia_a_register(reg))
            }
            1 => (u16::from(self.read_cia_b_register(reg)) << 8) | 0x00FF,
            2 => 0xFF00 | u16::from(self.read_cia_a_register(reg)),
            _ => 0xFFFF,
        };

        if addr & 1 != 0 {
            value = value.rotate_left(8);
        }
        Some(value)
    }

    fn write_cia_word(&mut self, addr: u32, value: u16) -> bool {
        if !(CIA_B_BASE..CIA_END).contains(&addr) {
            return false;
        }

        let reg = Self::cia_register(addr);
        let value = if addr & 1 != 0 {
            value.rotate_left(8)
        } else {
            value
        };
        let [high, low] = value.to_be_bytes();

        if self.cia_write_selects_b(addr) {
            self.write_cia_b_register(reg, high);
        }
        if self.cia_write_selects_a(addr) {
            self.write_cia_a_register(reg, low);
        }
        true
    }

    fn read_gayle_status(&self) -> u8 {
        let ide = self.ide.borrow();
        let pending_ide_irq = if ide.pending_irq && (ide.devcon & 0x02) == 0 {
            GAYLE_IRQ_IDE
        } else {
            0
        };
        self.gayle_status | (self.gayle_irq & GAYLE_IRQ_IDE) | pending_ide_irq
    }

    fn read_gayle_ide_register(&mut self, reg: usize) -> u8 {
        match reg {
            IDE_DATA_REG..=IDE_STATUS_REG => {
                let mut ide = self.ide.borrow_mut();
                let value = ide.read_register(reg, false);
                if reg == IDE_STATUS_REG {
                    ide.pending_irq = false;
                    drop(ide);
                    self.gayle_irq &= !GAYLE_IRQ_IDE;
                }
                value
            }
            IDE_SECONDARY_REG..=IDE_SECONDARY_LAST_REG => 0xFF,
            IDE_DEVCON_REG => self.ide.borrow_mut().read_register(IDE_STATUS_REG, true),
            IDE_DRVADDR_REG => self.ide.borrow().read_drive_address(),
            _ => 0xFF,
        }
    }

    fn write_gayle_ide_register(&self, reg: usize, value: u8) {
        match reg {
            IDE_DATA_REG..=IDE_STATUS_REG => {
                self.ide.borrow_mut().write_register(reg, false, value);
            }
            IDE_DEVCON_REG => {
                self.ide
                    .borrow_mut()
                    .write_register(IDE_STATUS_REG, true, value);
            }
            _ => {}
        }
    }

    /// Returns a reference to the chip RAM slice.
    #[must_use]
    pub fn chip_ram(&self) -> &[u8] {
        &self.chip_ram
    }

    /// Returns a reference to the ROM data.
    #[must_use]
    pub fn rom_data(&self) -> &[u8] {
        &self.rom
    }

    /// Returns a mutable reference to the chip RAM slice for DMA access.
    /// Slow RAM contents.
    ///
    /// Exposed so a state digest can cover it. Chip RAM was already digested; slow
    /// and fast RAM were not, so two runs could differ there and still agree.
    #[must_use]
    pub fn slow_ram_bytes(&self) -> &[u8] {
        &self.slow_ram
    }

    /// Fast RAM contents.
    #[must_use]
    pub fn fast_ram_bytes(&self) -> &[u8] {
        &self.fast_ram
    }

    pub fn chip_ram_mut(&mut self) -> &mut [u8] {
        &mut self.chip_ram
    }

    /// Drain the register write log, returning an iterator over (offset, value) pairs.
    pub fn drain_reg_writes(&mut self) -> Drain<'_, (u16, u16)> {
        self.reg_write_log.drain(..)
    }

    /// Read a custom chip register by word offset (0x000–0x1FE).
    #[must_use]
    pub const fn read_custom_reg(&self, offset: u16) -> u16 {
        let idx = (offset / 2) as usize;
        if idx < CUSTOM_REG_COUNT {
            self.custom_regs[idx]
        } else {
            0
        }
    }

    // Sample RDRAM at the transfer, before changing the shadow or
    // queuing a raster event.
    pub(crate) fn accepts_custom_write(&self, offset: u16) -> bool {
        !(custom::COLOR00..=custom::COLOR31).contains(&offset)
            || !custom::palette_read_mode(self.config.aga, self.read_custom_reg(custom::BPLCON2))
    }

    /// Write a custom chip register by word offset (0x000–0x1FE).
    pub fn write_custom_reg(&mut self, offset: u16, value: u16) {
        let idx = (offset / 2) as usize;
        if idx < CUSTOM_REG_COUNT && self.accepts_custom_write(offset) {
            self.custom_regs[idx] = value;
            self.reg_write_log.push((offset, value));
        }
    }

    /// ROM base address based on ROM size.
    const fn rom_base(&self) -> u32 {
        if self.config.rom_size == 512 * 1024 {
            ROM_BASE_512K
        } else {
            ROM_BASE_256K
        }
    }

    // FS-UAE 3.2.35 memory.cpp, CE_MEMBANK_CHIP16 on the A500.
    fn on_chip_bus(&self, addr: u32, write: bool) -> bool {
        (addr < CHIP_WINDOW_END && (write || !self.overlay || addr >= self.config.rom_size))
            || (SLOW_RAM_BASE..CUSTOM_END).contains(&addr)
    }

    fn slow_ram_offset(&self, addr: u32) -> Option<usize> {
        let offset = addr.checked_sub(SLOW_RAM_BASE)?;
        (addr < GAYLE_LOW_START && offset < self.config.slow_ram_size).then_some(offset as usize)
    }

    // A500/A500+ Gary decode. Slow RAM overlays the low custom banks.
    // FS-UAE 3.2.35 src/memory.cpp maps C0..DF, then removes D8..DD.
    // Decode before both byte and word dispatch, including the DE bank.
    fn decode_address(&self, addr: u32) -> u32 {
        if !self.config.gayle_cia_decode
            && (((SLOW_RAM_BASE..GAYLE_LOW_START).contains(&addr)
                && self.slow_ram_offset(addr).is_none())
                || (0x00de_0000..CUSTOM_END).contains(&addr))
        {
            CUSTOM_BASE | (addr & 0x1ff)
        } else {
            addr
        }
    }

    pub(crate) fn stock_020(&self) -> bool {
        self.config.stock_020()
    }

    pub(crate) fn begin_instruction(&mut self, pc: u32) {
        let pc = pc & EC020_ADDRESS_MASK;
        self.rom_code = (self.overlay && pc < self.config.rom_size)
            || (0x00E0_0000..0x00E8_0000).contains(&pc)
            || (self.rom_base()..ROM_END).contains(&pc);
    }

    // FS-UAE 3.2.35 memory.cpp dummy_get_safe. A word samples both
    // lanes before the latch changes. The stock A1200 uses a 24-bit bus.
    // Code in ROM reads zero as in WinUAE 07491870 (bd181f51, checked
    // briefly on hardware by its author). FS-UAE predates that rule.
    fn floating_byte(&self, addr: u32) -> u8 {
        if self.stock_020()
            || (!self.config.gayle_cia_decode
                && matches!(
                    self.config.cpu_type,
                    m68k::CpuType::M68000 | m68k::CpuType::M68010
                ))
        {
            if self.rom_code {
                return 0;
            }
            self.data_bus.to_be_bytes()[(addr & 1) as usize]
        } else {
            0xff
        }
    }

    fn latch_data(&mut self, value: u16) {
        if !self.stock_020() {
            self.data_bus = value;
        }
    }

    // FS-UAE newcpu.cpp get_word_ce020_prefetch exposes the high word
    // of the following aligned longword for either half of the current
    // one. get_long_ce020_prefetch retains the first word's bus sample.
    // Only inspect backing storage. Speculative device reads have effects.
    fn latch_prefetch(&mut self, addr: u32) {
        if self.stock_020()
            && let Some(next) = (addr & !3).checked_add(4)
            && let Some([hi, lo, ..]) = self.ram_or_mirror(next).or_else(|| self.main_rom(next))
        {
            self.data_bus = u16::from_be_bytes([*hi, *lo]);
        }
    }

    fn ram_or_mirror(&self, addr: u32) -> Option<&[u8]> {
        if self.overlay && addr < self.config.rom_size {
            return self.rom.get(addr as usize..);
        }
        if addr < CHIP_WINDOW_END {
            let offset = if addr < self.config.chip_ram_size {
                addr
            } else {
                addr % self.config.chip_ram_size
            };
            return self.chip_ram.get(offset as usize..);
        }
        if (0x0020_0000..0x00A0_0000).contains(&addr) {
            return self.fast_ram.get((addr - 0x0020_0000) as usize..);
        }
        if let Some(offset) = self.slow_ram_offset(addr) {
            return self.slow_ram.get(offset..);
        }
        if (0x00E0_0000..0x00E8_0000).contains(&addr) {
            let offset = (addr - 0x00E0_0000) % self.config.rom_size;
            return self.rom.get(offset as usize..);
        }
        None
    }

    fn main_rom(&self, addr: u32) -> Option<&[u8]> {
        (self.rom_base()..ROM_END)
            .contains(&addr)
            .then(|| &self.rom[(addr - self.rom_base()) as usize..])
    }

    /// Read a byte from the memory map.
    fn read_byte_internal(&mut self, addr: u32) -> u8 {
        let addr = self.decode_address(addr);

        if let Some([byte, ..]) = self.ram_or_mirror(addr) {
            return *byte;
        }

        // PCMCIA common: 0x00600000–0x009FFFFF
        if (PCMCIA_COMMON_START..PCMCIA_COMMON_END).contains(&addr) {
            return self.floating_byte(addr);
        }

        // With no card inserted both A1200 PCMCIA windows float.
        if (PCMCIA_ATTR_START..PCMCIA_ATTR_END).contains(&addr) {
            return if self.stock_020() {
                self.floating_byte(addr)
            } else {
                0xff
            };
        }

        // CIA space: 0xBF0000–0xC00000
        if (CIA_B_BASE..CIA_END).contains(&addr) {
            // CIA-A at odd addresses ($BFE001), register select via A8-A11
            if addr & 1 != 0 && addr >= CIA_A_BASE {
                return self.read_cia_a_register(Self::cia_register(addr));
            }
            // CIA-B at even addresses ($BFD000), register select via A8-A11
            if addr & 1 == 0 {
                return self.read_cia_b_register(Self::cia_register(addr));
            }
            return 0xFF;
        }

        // Gayle Low Space: 0x00D80000–0x00DBFFFF
        if self.config.gayle_cia_decode && (GAYLE_LOW_START..GAYLE_LOW_END).contains(&addr) {
            match addr {
                GAYLE_CS_ADDR => return self.read_gayle_status(),
                GAYLE_IRQ_ADDR => return self.gayle_irq,
                GAYLE_INT_ADDR => return self.gayle_intena,
                GAYLE_CFG_ADDR => return self.gayle_config & 0x0F,
                _ => {
                    if let Some(reg) = Self::gayle_ide_register(addr) {
                        return self.read_gayle_ide_register(reg);
                    }
                    return 0x00;
                }
            }
        }

        // Gayle High Space: 0x00DD0000–0x00DEFFFF
        if self.config.gayle_cia_decode && (GAYLE_HIGH_START..GAYLE_HIGH_END).contains(&addr) {
            let offset = addr & 0xFFFF;
            if offset == 0x1000 {
                let cnt = self.gayle_id_cnt.get();
                let val = if cnt == 0 || cnt == 1 || cnt == 3 || cnt == 7 {
                    0x80
                } else {
                    0x00
                };
                self.gayle_id_cnt.set(cnt.wrapping_add(1));
                return val;
            }
            return 0x00;
        }

        // Custom chip registers: 0xDFF000–0xE00000
        if (CUSTOM_BASE..CUSTOM_END).contains(&addr) {
            let offset = (addr - CUSTOM_BASE) & 0x1FE;
            let mut word = self.custom_regs[(offset / 2) as usize];
            if offset == 0x01A {
                word = self.dskbytr.get();
                // Clear bit 15 (BYTERDY) on read
                self.dskbytr.set(word & !0x8000);
            }
            // Even address = high byte, odd address = low byte
            return if addr & 1 == 0 {
                (word >> 8) as u8
            } else {
                (word & 0xFF) as u8
            };
        }

        if let Some(value) = self.a2065.borrow().read_byte(addr) {
            return value;
        }

        if let Some([byte, ..]) = self.main_rom(addr) {
            return *byte;
        }

        // WinUAE 07491870 expansion.cpp expamem_init_clear_zero. Without a
        // board, a 68020 reads ones from the Zorro II configuration window.
        if self.stock_020() && (0x00E8_0000..0x00E9_0000).contains(&addr) {
            return 0xff;
        }
        self.floating_byte(addr)
    }

    /// Write a byte to the memory map.
    fn write_byte_internal(&mut self, addr: u32, value: u8) {
        let addr = self.decode_address(addr);

        // Chip RAM
        if addr < self.config.chip_ram_size {
            self.chip_ram[addr as usize] = value;
            return;
        }

        // Chip RAM mirror
        if addr < CHIP_WINDOW_END {
            let mirrored = addr % self.config.chip_ram_size;
            self.chip_ram[mirrored as usize] = value;
            return;
        }

        // Fast RAM
        if self.config.fast_ram_size > 0 && (0x0020_0000..0x00A0_0000).contains(&addr) {
            let offset = addr - 0x0020_0000;
            if offset < self.config.fast_ram_size {
                self.fast_ram[offset as usize] = value;
                return;
            }
        }

        // PCMCIA common
        if (PCMCIA_COMMON_START..PCMCIA_COMMON_END).contains(&addr) {
            return;
        }

        // PCMCIA attribute
        if (PCMCIA_ATTR_START..PCMCIA_ATTR_END).contains(&addr) {
            return;
        }

        // CIA space
        if (CIA_B_BASE..CIA_END).contains(&addr) {
            let reg = Self::cia_register(addr);
            if self.config.gayle_cia_decode {
                if self.cia_write_selects_b(addr) {
                    self.write_cia_b_register(reg, value);
                }
                if self.cia_write_selects_a(addr) {
                    self.write_cia_a_register(reg, value);
                }
            } else {
                // CIA-A at odd addresses ($BFE001), CIA-B at even addresses ($BFD000).
                if addr & 1 != 0 && addr >= CIA_A_BASE {
                    self.write_cia_a_register(reg, value);
                } else if addr & 1 == 0 {
                    self.write_cia_b_register(reg, value);
                }
            }
            return;
        }

        if let Some(offset) = self.slow_ram_offset(addr) {
            self.slow_ram[offset] = value;
            return;
        }

        // Gayle Low Space: 0x00D80000–0x00DBFFFF
        if self.config.gayle_cia_decode && (GAYLE_LOW_START..GAYLE_LOW_END).contains(&addr) {
            match addr {
                GAYLE_CS_ADDR => {
                    self.gayle_status = value;
                }
                GAYLE_IRQ_ADDR => {
                    self.gayle_irq = (self.gayle_irq & value) | (value & 0x03);
                }
                GAYLE_INT_ADDR => {
                    self.gayle_intena = value;
                }
                GAYLE_CFG_ADDR => {
                    self.gayle_config = value;
                }
                _ => {
                    if let Some(reg) = Self::gayle_ide_register(addr) {
                        self.write_gayle_ide_register(reg, value);
                    }
                }
            }
            return;
        }

        // Gayle High Space: 0x00DD0000–0x00DEFFFF
        if self.config.gayle_cia_decode && (GAYLE_HIGH_START..GAYLE_HIGH_END).contains(&addr) {
            self.gayle_id_cnt.set(0);
            return;
        }

        // Custom chip registers (word-only writes; accumulate byte pairs)
        if (CUSTOM_BASE..CUSTOM_END).contains(&addr) {
            let offset = ((addr - CUSTOM_BASE) & 0x1FE) as u16;
            let idx = (offset / 2) as usize;
            if idx < CUSTOM_REG_COUNT && self.accepts_custom_write(offset) {
                if addr & 1 == 0 {
                    // High byte write — store, wait for low byte
                    self.custom_regs[idx] =
                        (self.custom_regs[idx] & 0x00FF) | (u16::from(value) << 8);
                } else {
                    // Low byte write — complete the word and log it
                    self.custom_regs[idx] = (self.custom_regs[idx] & 0xFF00) | u16::from(value);
                    self.reg_write_log.push((offset, self.custom_regs[idx]));
                }
            }
        }

        let _ = self.a2065.borrow_mut().write_byte(addr, value);

        // ROM writes and unmapped — ignored
    }
}

impl AmigaMemory {
    /// Copy the state of another `AmigaMemory` instance.
    pub fn copy_from(&mut self, other: &Self) {
        self.data_bus = other.data_bus;
        self.instruction_cache.clone_from(&other.instruction_cache);
        self.chip_ram.copy_from_slice(&other.chip_ram);
        self.slow_ram.copy_from_slice(&other.slow_ram);
        self.fast_ram.copy_from_slice(&other.fast_ram);
        self.rom.copy_from_slice(&other.rom);
        self.rom_drive_step_patch_applied = other.rom_drive_step_patch_applied;
        self.overlay = other.overlay;
        self.custom_regs = other.custom_regs;
        self.cia_a_pra = other.cia_a_pra;
        self.cia_b_prb_dirty = other.cia_b_prb_dirty;
        self.disk_status = other.disk_status;
        *self.cia.borrow_mut() = other.cia.borrow().clone();
        self.dskbytr.set(other.dskbytr.get());
        self.gayle_irq = other.gayle_irq;
        self.gayle_intena = other.gayle_intena;
        self.gayle_config = other.gayle_config;
        self.gayle_status = other.gayle_status;
        self.gayle_id_cnt.set(other.gayle_id_cnt.get());
        *self.ide.borrow_mut() = other.ide.borrow().clone();
        *self.a2065.borrow_mut() = other.a2065.borrow().clone();
    }
}

impl AmigaMemory {
    // Diagnostic reads must not replace the word driven by the CPU.
    pub(crate) fn read_word_internal(&mut self, addr: u32) -> u16 {
        let masked = self.decode_address(addr);
        // IDE Data Register read: all Gayle data-port aliases map to register 0.
        if self.config.gayle_cia_decode && Self::gayle_ide_register(masked) == Some(IDE_DATA_REG) {
            return self.ide.borrow_mut().read_data_word();
        }
        if let Some(value) = self.read_cia_word(masked) {
            return value;
        }
        if let Some(value) = self.a2065.borrow().read_word(masked) {
            return value;
        }
        // Custom chip registers: atomic word read
        if (CUSTOM_BASE..CUSTOM_END).contains(&masked) {
            let offset = ((masked - CUSTOM_BASE) & 0x1FE) as u16;
            let idx = (offset / 2) as usize;
            return if idx < CUSTOM_REG_COUNT {
                if offset == 0x01A {
                    let word = self.dskbytr.get();
                    // Clear bit 15 (BYTERDY) on read
                    self.dskbytr.set(word & !0x8000);
                    word
                } else {
                    self.custom_regs[idx]
                }
            } else {
                0
            };
        }
        let hi = self.read_byte_internal(addr);
        let lo = self.read_byte_internal(addr.wrapping_add(1));
        (u16::from(hi) << 8) | u16::from(lo)
    }
}

impl AddressBus for AmigaMemory {
    fn read_byte(&mut self, addr: u32) -> u8 {
        let value = self.read_byte_internal(addr);
        self.latch_data(u16::from_be_bytes([value; 2]));
        value
    }

    fn read_word(&mut self, addr: u32) -> u16 {
        let value = self.read_word_internal(addr);
        self.latch_data(value);
        value
    }

    fn read_long(&mut self, addr: u32) -> u32 {
        let hi = self.read_word(addr);
        let lo = self.read_word(addr.wrapping_add(2));
        (u32::from(hi) << 16) | u32::from(lo)
    }

    fn read_immediate_word(&mut self, addr: u32) -> u16 {
        let value = self.read_word(addr);
        self.latch_prefetch(addr);
        value
    }

    fn read_immediate_long(&mut self, addr: u32) -> u32 {
        let value = self.read_long(addr);
        self.latch_prefetch(addr);
        value
    }

    fn write_byte(&mut self, addr: u32, value: u8) {
        self.latch_data(u16::from_be_bytes([value; 2]));
        self.write_byte_internal(addr, value);
    }

    fn write_word(&mut self, addr: u32, value: u16) {
        self.latch_data(value);
        let masked = self.decode_address(addr);
        // IDE Data Register write: all Gayle data-port aliases map to register 0.
        if self.config.gayle_cia_decode && Self::gayle_ide_register(masked) == Some(IDE_DATA_REG) {
            self.ide.borrow_mut().write_data_word(value);
            return;
        }
        if self.write_cia_word(masked, value) {
            return;
        }
        if self.a2065.borrow_mut().write_word(masked, value) {
            return;
        }
        // Custom chip registers: handle as atomic word write
        if (CUSTOM_BASE..CUSTOM_END).contains(&masked) {
            let offset = ((masked - CUSTOM_BASE) & 0x1FE) as u16;
            let idx = (offset / 2) as usize;
            if idx < CUSTOM_REG_COUNT {
                let val = value;
                self.write_custom_reg(offset, val);

                // Immediately update readable shadow for set/clear registers
                let bits = val & 0x7FFF;
                match offset {
                    0x096 => {
                        // DMACON write → DMACONR readable
                        let r = &mut self.custom_regs[1usize];
                        if val & 0x8000 != 0 {
                            *r |= bits;
                        } else {
                            *r &= !bits;
                        }
                    }
                    0x09A => {
                        // INTENA write → INTENAR readable
                        let r = &mut self.custom_regs[14usize];
                        if val & 0x8000 != 0 {
                            *r |= bits;
                        } else {
                            *r &= !bits;
                        }
                    }
                    0x09C => {
                        // INTREQ write → INTREQR readable
                        let r = &mut self.custom_regs[15usize];
                        if val & 0x8000 != 0 {
                            *r |= bits;
                        } else {
                            *r &= !bits;
                        }
                    }
                    0x09E => {
                        // ADKCON write → ADKCONR readable (offset $010 = index 8)
                        let r = &mut self.custom_regs[8usize];
                        if val & 0x8000 != 0 {
                            *r |= bits;
                        } else {
                            *r &= !bits;
                        }
                    }
                    _ => {}
                }
            }
            return;
        }
        let hi = (value >> 8) as u8;
        let lo = (value & 0xFF) as u8;
        self.write_byte_internal(addr, hi);
        self.write_byte_internal(addr.wrapping_add(1), lo);
    }

    fn write_long(&mut self, addr: u32, value: u32) {
        self.write_word(addr, (value >> 16) as u16);
        self.write_word(addr.wrapping_add(2), (value & 0xFFFF) as u16);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_ram_read_write() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        mem.overlay = false;
        AddressBus::write_byte(&mut mem, 0x0000, 0x42);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x0000), 0x42);
        AddressBus::write_byte(&mut mem, 0x7_FFFF, 0xAB);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x7_FFFF), 0xAB);
    }

    #[test]
    fn chip_ram_mirror() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        mem.overlay = false;
        AddressBus::write_byte(&mut mem, 0x0100, 0x55);
        // 512KB chip RAM mirrors: 0x80100 should mirror to 0x0100
        assert_eq!(AddressBus::read_byte(&mut mem, 0x8_0100), 0x55);
    }

    #[test]
    fn rom_read_only() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        let rom = vec![0xAA; 256 * 1024];
        mem.load_rom(&rom);
        assert_eq!(AddressBus::read_byte(&mut mem, 0xFC_0000), 0xAA);
        // Write to ROM should be ignored
        AddressBus::write_byte(&mut mem, 0xFC_0000, 0x55);
        assert_eq!(AddressBus::read_byte(&mut mem, 0xFC_0000), 0xAA);
    }

    #[test]
    fn load_rom_preserves_kickstart_drive_parameter_table() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        let mut rom = vec![0xFF; 256 * 1024];
        rom[0x2_9F40] = 0x0B;
        rom[0x2_9F41] = 0xB8;

        mem.load_rom(&rom);

        assert!(!mem.rom_drive_step_patch_applied);
        assert_eq!(mem.rom[0x2_9F40], 0x0B);
        assert_eq!(mem.rom[0x2_9F41], 0xB8);
    }

    #[test]
    fn overlay_maps_rom_at_zero() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        let mut rom = vec![0x00; 256 * 1024];
        rom[0] = 0x00;
        rom[1] = 0x10;
        rom[2] = 0x00;
        rom[3] = 0x00;
        mem.load_rom(&rom);
        // With overlay, address 0 reads from ROM
        assert_eq!(AddressBus::read_word(&mut mem, 0x0000), 0x0010);
        // Disable overlay
        mem.overlay = false;
        // Now address 0 reads from chip RAM (which is zeroed)
        assert_eq!(AddressBus::read_word(&mut mem, 0x0000), 0x0000);
    }

    #[test]
    fn word_access() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        mem.overlay = false;
        AddressBus::write_word(&mut mem, 0x1000, 0xDEAD);
        assert_eq!(AddressBus::read_word(&mut mem, 0x1000), 0xDEAD);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x1000), 0xDE);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x1001), 0xAD);
    }

    #[test]
    fn slow_ram_access() {
        let mut cfg = MemoryConfig::a500();
        cfg.slow_ram_size = 512 * 1024;
        let mut mem = AmigaMemory::new(cfg);
        AddressBus::write_byte(&mut mem, 0xC0_0000, 0x77);
        assert_eq!(AddressBus::read_byte(&mut mem, 0xC0_0000), 0x77);
    }

    #[test]
    fn unmapped_returns_ff() {
        let mut mem = AmigaMemory::new(MemoryConfig::a500());
        mem.overlay = false;
        // Address in unmapped region (no fast RAM configured, 0x200000+)
        assert_eq!(AddressBus::read_byte(&mut mem, 0x20_0000), 0xFF);
    }

    #[test]
    fn beamcon0_defaults_to_pal_timing() {
        let mem = AmigaMemory::new(MemoryConfig::a500());
        assert_eq!(mem.read_custom_reg(custom::BEAMCON0), custom::BEAMCON0_PAL);
    }

    #[test]
    fn a1200_gayle_byte_write_selects_ciaa_by_page_not_a0() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());

        AddressBus::write_byte(&mut mem, 0x00BF_EE00, 0x01);

        let cia = mem.cia.borrow();
        assert_eq!(cia.cia_a.cra & 0x01, 0x01);
        assert_eq!(cia.cia_b.cra & 0x01, 0x00);
        assert_eq!(cia.cia_a.timer_a_stats.start_writes, 1);
        assert_eq!(cia.cia_b.timer_a_stats.start_writes, 0);
    }

    #[test]
    fn a1200_gayle_byte_write_selects_ciab_by_page_not_a0() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());

        AddressBus::write_byte(&mut mem, 0x00BF_DE01, 0x01);

        let cia = mem.cia.borrow();
        assert_eq!(cia.cia_a.cra & 0x01, 0x00);
        assert_eq!(cia.cia_b.cra & 0x01, 0x01);
        assert_eq!(cia.cia_a.timer_a_stats.start_writes, 0);
        assert_eq!(cia.cia_b.timer_a_stats.start_writes, 1);
    }

    #[test]
    fn a1200_gayle_word_write_uses_ciaa_low_byte() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());

        AddressBus::write_word(&mut mem, 0x00BF_EE00, 0x0001);

        let cia = mem.cia.borrow();
        assert_eq!(cia.cia_a.cra & 0x01, 0x01);
        assert_eq!(cia.cia_b.cra & 0x01, 0x00);
        assert_eq!(cia.cia_a.timer_a_stats.start_writes, 1);
    }

    #[test]
    fn a1200_gayle_word_write_uses_ciab_high_byte() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());

        AddressBus::write_word(&mut mem, 0x00BF_DE00, 0x0100);

        let cia = mem.cia.borrow();
        assert_eq!(cia.cia_a.cra & 0x01, 0x00);
        assert_eq!(cia.cia_b.cra & 0x01, 0x01);
        assert_eq!(cia.cia_b.timer_a_stats.start_writes, 1);
    }

    #[test]
    fn gayle_id_sequence() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;

        // Sequence of reads from 0x00DD1000 should return:
        // 0x80, 0x80, 0x00, 0x80, 0x00, 0x00, 0x00, 0x80, then 0x00
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x80);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x80);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x80);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x80);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x00);

        // Write to Gayle High region resets the read counter
        AddressBus::write_byte(&mut mem, 0x00DD_0000, 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DD_1000), 0x80);
    }

    #[test]
    fn gayle_registers_read_write() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;

        // Test Gayle INTENA write/read
        AddressBus::write_byte(&mut mem, 0x00DA_A000, 0x5A);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_A000), 0x5A);

        // Test Gayle CONFIG write/read
        AddressBus::write_byte(&mut mem, 0x00DA_B000, 0xA5);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_B000), 0x05);

        // Test Gayle Status write/read
        AddressBus::write_byte(&mut mem, 0x00DA_8000, 0x03);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_8000), 0x03);

        // Test Gayle IRQ write/read
        AddressBus::write_byte(&mut mem, 0x00DA_9000, 0x03);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_9000), 0x03);
    }

    #[test]
    fn gayle_ide_command_alias_matches_fs_uae_decode() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;
        mem.ide.borrow_mut().insert_disk(vec![0; 1024 * 1024]);

        AddressBus::write_byte(&mut mem, 0x00DA_201C, 0xEC);

        let ide = mem.ide.borrow();
        assert_eq!(ide.command, 0xEC);
        assert_eq!(ide.devcon, 0x00);
        assert_ne!(ide.status & crate::ide::IDE_STATUS_DRQ, 0);
    }

    #[test]
    fn gayle_ide_devcon_alias_matches_fs_uae_decode() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;
        mem.ide.borrow_mut().insert_disk(vec![0; 1024 * 1024]);

        AddressBus::write_byte(&mut mem, 0x00DA_1018, 0x02);

        let ide = mem.ide.borrow();
        assert_eq!(ide.devcon, 0x02);
        assert_eq!(ide.command, 0x00);
    }

    #[test]
    fn gayle_status_reflects_and_acknowledges_ide_irq() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;
        mem.ide.borrow_mut().insert_disk(vec![0; 1024 * 1024]);

        AddressBus::write_byte(&mut mem, 0x00DA_201C, 0xEC);
        assert_ne!(
            AddressBus::read_byte(&mut mem, 0x00DA_8000) & GAYLE_IRQ_IDE,
            0
        );

        let _ = AddressBus::read_byte(&mut mem, 0x00DA_201C);
        assert_eq!(
            AddressBus::read_byte(&mut mem, 0x00DA_8000) & GAYLE_IRQ_IDE,
            0
        );
    }

    #[test]
    fn gayle_reserved_low_space_reads_zero() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;

        assert_eq!(AddressBus::read_byte(&mut mem, 0x00D8_0000), 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_4000), 0x00);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_FFFF), 0x00);
    }

    #[test]
    fn ide_status_returns_7f() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00DA_001E), 0x7F);
    }

    #[test]
    fn a1200_open_bus_retains_prefetch_across_data_accesses() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;
        mem.write_word(0x104, 0x3210);
        mem.read_immediate_word(0x102);
        mem.write_word(0x104, 0xabcd);
        assert_eq!(mem.read_word(0x104), 0xabcd);
        // FS-UAE PAL A1200 without a card, common and attribute space.
        for addr in [PCMCIA_COMMON_START, PCMCIA_ATTR_START] {
            assert_eq!(mem.read_word(addr), 0x3210);
            assert_eq!(mem.read_byte(addr), 0x32);
            assert_eq!(mem.read_byte(addr + 1), 0x10);
        }
    }

    #[test]
    fn a1200_prefetch_does_not_speculatively_read_gayle_id() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.read_immediate_word(GAYLE_HIGH_START + 0x0ffe);
        assert_eq!(mem.gayle_id_cnt.get(), 0);
        assert_eq!(mem.read_byte(GAYLE_HIGH_START + 0x1000), 0x80);
        assert_eq!(mem.gayle_id_cnt.get(), 1);
    }

    #[test]
    fn pcmcia_unmapped_starts_with_an_undriven_bus() {
        let mut mem = AmigaMemory::new(MemoryConfig::a1200());
        mem.overlay = false;
        assert_eq!(AddressBus::read_byte(&mut mem, 0x0060_0000), 0xFF);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x009F_FFFF), 0xFF);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00A0_0000), 0xFF);
        assert_eq!(AddressBus::read_byte(&mut mem, 0x00A7_FFFF), 0xFF);
    }
}
