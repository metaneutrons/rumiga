// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Floppy disk controller emulation matching FS-UAE/WinUAE behavior.
//!
//! Stock DD reads use a continuously rotating bitstream and Paula FIFO.

#![allow(
    clippy::doc_markdown,
    clippy::struct_excessive_bools,
    clippy::useless_let_if_seq
)]
#![cfg_attr(test, allow(clippy::cast_possible_truncation, clippy::redundant_clone))]

mod read;

use alloc::vec;
use alloc::vec::Vec;

const SPIN_UP_SCANLINES: u16 = 18 * 312;

/// Sectors per track in an ADF image.
const SECTORS_PER_TRACK: u32 = 11;

/// Bytes per sector.
const SECTOR_SIZE: u32 = 512;

/// Raw bytes per track in an ADF image.
const TRACK_SIZE: u32 = SECTORS_PER_TRACK * SECTOR_SIZE;

/// MFM words in one `AmigaDOS` sector, including gap/sync/header/data.
const MFM_WORDS_PER_SECTOR: usize = 544;

/// MFM words per PAL track (standard DD track = 12668 bytes = 6334 words).
const MFM_TRACK_WORDS: u32 = 6334;

/// MFM words per NTSC track. The colour clock is faster at the same 300 RPM.
const NTSC_MFM_TRACK_WORDS: u32 = 6399;

/// WinUAE-compatible turbo sentinel for fastest software-driven floppy loading.
pub const FLOPPY_SPEED_TURBO_PERCENT: u16 = 0;

/// Compatible floppy speed.
pub const FLOPPY_SPEED_COMPATIBLE_PERCENT: u16 = 100;

/// PAL scanlines per 300 RPM floppy revolution (10 PAL frames).
const PAL_SCANLINES_PER_FLOPPY_REVOLUTION: u32 = 312 * 10;

/// Percent denominator used for the public floppy speed setting.
const FLOPPY_SPEED_PERCENT_DENOMINATOR: u32 = 100;

/// Turbo mode word budget per scanline.
const TURBO_DSK_WORD_CYCLES_PER_SCANLINE: usize = 64;

/// Leading gap before the first `AmigaDOS` sector.
const fn gap_words(track_words: u32) -> usize {
    track_words as usize - SECTORS_PER_TRACK as usize * MFM_WORDS_PER_SECTOR
}

/// Returns whether a floppy speed value is supported.
#[must_use]
pub const fn is_supported_floppy_speed_percent(percent: u16) -> bool {
    matches!(percent, 0 | 100 | 200 | 400 | 800)
}

/// DMA state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DskDmaState {
    /// DMA is off.
    Off,
    /// DMA is in read mode (waiting for sync or transferring).
    Read,
    /// DMA is in write mode.
    Write,
}

/// State of a single floppy drive.
#[derive(Clone, Debug)]
pub struct DriveState {
    /// ADF image data (`None` = no disk inserted).
    pub data: Option<Vec<u8>>,
    /// MFM-encoded track buffer (built on demand).
    pub mfm_track: Vec<u16>,
    /// Current cylinder (0–79).
    pub cyl: u8,
    /// Motor on/off.
    pub motor: bool,
    /// Current position in MFM track (bit index, MSB first).
    pub mfm_pos: u32,
    /// Fraction of a DD bit cell in 1/256 colour clocks.
    pub bit_ticks: u32,
    /// Drive ID shift register (32 bits, shifted out via DSKRDY).
    pub drive_id: u32,
    /// Number of ID bits remaining to shift out.
    pub id_shift_count: u8,
    /// Motor spin-up delay (in scanlines).
    pub dskready_up_time: u16,
    /// Dynamic ready state of the drive.
    pub dskready: bool,
    /// Latch indicating disk was inserted/changed since last step.
    pub disk_changed: bool,
    /// Whether the disk data has been mutated and needs writeback.
    pub dirty: bool,
}

impl DriveState {
    pub(crate) fn id_bit(&self) -> bool {
        self.drive_id & (1 << (31 - self.id_shift_count)) != 0
    }
}

impl Default for DriveState {
    fn default() -> Self {
        Self {
            data: None,
            mfm_track: Vec::new(),
            cyl: 0,
            motor: false,
            mfm_pos: 0,
            bit_ticks: 0,
            drive_id: 0,
            id_shift_count: 0,
            dskready_up_time: 0,
            dskready: false,
            disk_changed: true, // starts true (disk changed/none state)
            dirty: false,
        }
    }
}

crate::state::device_state! {
    FloppyState;
    /// Floppy disk controller managing up to four drives.
    #[derive(Clone, Debug)]
    #[allow(clippy::struct_excessive_bools)]
    pub struct FloppyController {
        /// Drive states for DF0–DF3.
        pub drives: [DriveState; 4],
        /// Bit cells and track length follow the NTSC colour clock.
        ntsc: bool,
        /// Currently selected drives (bitmask from CIA-B PRB bits 3-6, active low).
        pub selected: u8,
        /// Current side (0 or 1), derived from CIA-B PRB bit 2.
        pub side: u8,
        /// Current step direction (0=inward, 1=outward/toward track 0).
        pub direction: u8,
        /// Previous step pulse state (for edge detection).
        prev_step: bool,
        /// Previous CIA-B PRB value (for edge detection).
        prev_prb: u8,
        /// DSKLEN register value.
        pub dsklen: u16,
        /// Previous DSKLEN value (for double-write detection).
        prev_dsklen: u16,
        /// DMA state.
        pub dma_state: DskDmaState,
        /// Whether sync word has been found (gates DMA transfer).
        dma_enable: bool,
        /// Remaining words to transfer.
        pub dsk_length: u16,
        /// DSKSYNC register value (sync word to match, reset to zero).
        pub dsksync: u16,
        /// Shift register for sync word detection.
        word: u16,
        /// Bit offset within current word (0-15).
        bit_offset: u8,
        /// Horizontal position last clocked by the disk controller.
        disk_hpos: u16,
        /// Vertical sync counter for deterministic drive noise.
        vsync_count: u32,
        /// Paula's three-word read FIFO, oldest first.
        fifo: [u16; 3],
        fifo_len: u8,
        /// Bus slots reserved at HSYNC, including words already drained.
        grants: u8,
        /// CPU clocks until DSKBLK is visible on the IPL pins.
        block_delay: u8,
        /// Pending DSKSYNC interrupt.
        pub pending_sync_irq: bool,
        /// Pending DSKBLK interrupt (DMA complete).
        pub pending_blk_irq: bool,
        /// Disk DMA pointer (DSKPT).
        pub dskpt: u32,
        /// DSKBYTR register value.
        pub dskbytr_val: u16,
        /// Floppy transfer speed percentage. `0` means turbo.
        speed_percent: u16,
        /// Fractional MFM word timing accumulator.
        dma_word_accumulator: u32,
        /// Written MFM word buffer collected during write DMA.
        pub write_buffer: Vec<u16>,
    }
}

const fn track_words(ntsc: bool) -> u32 {
    if ntsc {
        NTSC_MFM_TRACK_WORDS
    } else {
        MFM_TRACK_WORDS
    }
}

impl FloppyState {
    pub(crate) const fn ntsc(&self) -> bool {
        self.ntsc
    }

    pub(crate) fn valid_state(&self) -> bool {
        self.selected <= 0x0f
            && self.side <= 1
            && self.direction <= 1
            && self.bit_offset < 16
            && self.block_delay <= crate::cia::PAULA_DELAY
            && self.disk_hpos <= crate::events::LINE_CLOCKS
            && self.grants <= 3
            && self.fifo_len <= 3
            && self.drives.iter().all(|d| {
                d.bit_ticks < read::bit_ticks(self.ntsc) && d.mfm_pos < track_words(self.ntsc) * 16
            })
            && is_supported_floppy_speed_percent(self.speed_percent)
            && self.drives.iter().all(|d| d.id_shift_count < 32)
    }
}

impl FloppyController {
    /// Create a new floppy controller with all drives empty.
    #[must_use]
    pub fn new() -> Self {
        let mut drives = core::array::from_fn(|_| DriveState::default());
        drives[0].drive_id = 0xFFFF_FFFF; // DF0 standard DD ID
        Self {
            drives,
            ntsc: false,
            selected: 0x0F, // all deselected (active low)
            side: 0,
            direction: 0,
            prev_step: false,
            prev_prb: 0, // CIA_reset latches the cleared PRB before the first write
            dsklen: 0,
            prev_dsklen: 0,
            dma_state: DskDmaState::Off,
            dma_enable: false,
            dsk_length: 0,
            dsksync: 0,
            word: 0,
            bit_offset: 0,
            disk_hpos: 0,
            vsync_count: 0,
            fifo: [0; 3],
            fifo_len: 0,
            grants: 0,
            block_delay: 0,
            pending_sync_irq: false,
            pending_blk_irq: false,
            dskpt: 0,
            dskbytr_val: 0,
            speed_percent: FLOPPY_SPEED_COMPATIBLE_PERCENT,
            dma_word_accumulator: 0,
            write_buffer: Vec::new(),
        }
    }

    /// Create a controller clocked by the colour clock of `standard`.
    #[must_use]
    pub fn for_standard(standard: crate::video::VideoStandard) -> Self {
        Self {
            ntsc: standard == crate::video::VideoStandard::Ntsc,
            ..Self::new()
        }
    }

    /// Returns the configured floppy speed percentage. `0` means turbo.
    #[must_use]
    pub const fn speed_percent(&self) -> u16 {
        self.speed_percent
    }

    /// Set the floppy speed percentage.
    ///
    /// Supported values are `0` (turbo), `100`, `200`, `400`, and `800`.
    pub fn set_speed_percent(&mut self, percent: u16) -> bool {
        if !is_supported_floppy_speed_percent(percent) {
            return false;
        }
        self.speed_percent = percent;
        self.dma_word_accumulator = 0;
        true
    }

    /// Return how many MFM word cycles should run during this scanline.
    pub fn dma_word_cycles_for_scanline(&mut self) -> usize {
        if self.speed_percent == FLOPPY_SPEED_TURBO_PERCENT {
            return TURBO_DSK_WORD_CYCLES_PER_SCANLINE;
        }

        let denominator = PAL_SCANLINES_PER_FLOPPY_REVOLUTION * FLOPPY_SPEED_PERCENT_DENOMINATOR;
        self.dma_word_accumulator += track_words(self.ntsc) * u32::from(self.speed_percent);
        let cycles = self.dma_word_accumulator / denominator;
        self.dma_word_accumulator %= denominator;
        usize::try_from(cycles).unwrap_or(TURBO_DSK_WORD_CYCLES_PER_SCANLINE)
    }

    /// Insert an ADF image into the specified drive.
    pub fn insert_disk(&mut self, drive: usize, data: Vec<u8>) {
        let _ = self.replace_disk(drive, Some(data));
    }

    /// Remove the image, keeping the drive, motor and head position intact.
    /// Paula's DMA remains armed. A partial write belongs to the old medium.
    #[must_use]
    pub fn eject_disk(&mut self, drive: usize) -> Option<Vec<u8>> {
        self.replace_disk(drive, None)
    }

    fn replace_disk(&mut self, drive: usize, image: Option<Vec<u8>>) -> Option<Vec<u8>> {
        let position = if image.is_some() {
            self.insert_position()
        } else {
            0
        };
        let d = self.drives.get_mut(drive)?;
        if d.data.is_none() && image.is_none() {
            return None;
        }
        let previous = core::mem::replace(&mut d.data, image);
        d.mfm_track.clear();
        // A medium change leaves the fractional bit clock in the drive.
        d.mfm_pos = position;
        d.dskready = false;
        d.dskready_up_time = 0;
        d.disk_changed = true;
        d.dirty = false;
        if d.data.is_some() {
            d.drive_id = u32::MAX;
            if d.motor {
                d.dskready_up_time = SPIN_UP_SCANLINES;
            }
        }
        if self.dma_state == DskDmaState::Write && self.selected & (1 << drive) == 0 {
            self.write_buffer.clear();
        }
        previous
    }

    /// Handle CIA-B PRB write (drive selection, motor, step, side).
    /// This is the equivalent of FS-UAE's `DISK_select()`.
    pub fn disk_select(&mut self, data: u8) {
        self.select_at(data, 0);
    }

    pub(crate) fn select_at(&mut self, data: u8, vpos: u16) {
        let prev_data = self.prev_prb;
        self.prev_prb = data;

        // Extract fields
        let prev_selected = self.selected;
        self.selected = (data >> 3) & 0x0F;
        let side = 1 - ((data >> 2) & 1);
        if self.side != side {
            self.side = side;
            for drive in &mut self.drives {
                drive.mfm_track.clear();
            }
        }
        self.direction = (data >> 1) & 1;

        // Drive ID and motor protocol: the motor/id flip-flop only updates on
        // a drive select high→low transition, matching Paula/WinUAE behavior.
        for dr in 0..4u8 {
            let was_sel = prev_selected & (1 << dr) == 0;
            let now_sel = self.selected & (1 << dr) == 0;
            if !was_sel && now_sel {
                let d = &mut self.drives[dr as usize];
                d.id_shift_count = (d.id_shift_count + 1) & 31;

                let next_motor = (prev_data & 0x80 == 0) || (data & 0x80 == 0);
                let prev_motor = d.motor;
                d.motor = next_motor;
                if !prev_motor && next_motor {
                    d.dskready = false;
                    d.dskready_up_time = SPIN_UP_SCANLINES;
                    if d.data.is_some() {
                        self.mechanical_noise(usize::from(dr), vpos, true);
                    }
                } else if prev_motor && !next_motor {
                    d.id_shift_count = 0;
                    d.dskready = false;
                    d.dskready_up_time = 0;
                }
            }
        }

        // Step: rising edge of bit 0 triggers step on previously selected drives.
        let step_pulse = data & 1 != 0;
        if step_pulse && !self.prev_step {
            let prev_selected = (prev_data >> 3) & 0x0F;
            for dr in 0..4u8 {
                if prev_selected & (1 << dr) == 0 {
                    // Drive was selected
                    let d = &mut self.drives[dr as usize];
                    if self.direction != 0 {
                        d.cyl = d.cyl.saturating_sub(1);
                    } else if d.cyl < 79 {
                        d.cyl += 1;
                    }
                    // Invalidate MFM cache on track change
                    d.mfm_track.clear();

                    // Clear disk changed latch if drive is not empty
                    if d.data.is_some() {
                        d.disk_changed = false;
                        self.mechanical_noise(usize::from(dr), vpos, false);
                    }
                }
            }
        }
        self.prev_step = step_pulse;
    }

    /// Write the DSKLEN register. Double-write with bit 15 starts DMA.
    pub fn write_dsklen(&mut self, value: u16, adkcon: u16) {
        let prev = self.prev_dsklen;
        self.prev_dsklen = value;
        self.dsklen = value;
        self.dsk_length = value & 0x3fff;

        if (value & 0x8000 != 0) && (prev & 0x8000 != 0) {
            // DSKLEN arms the controller even if no media is present.
            // A word-synchronized read must wait for an actual match.
            if self.dma_state == DskDmaState::Read {
                return;
            }
            self.fifo_len = 0;
            self.grants = 0;
            for drive in &mut self.drives {
                drive.bit_ticks = 0;
            }
            if value & 0x4000 != 0 {
                self.dma_state = DskDmaState::Write;
                self.write_buffer.clear();
            } else {
                self.dma_state = DskDmaState::Read;
                self.dma_enable = (adkcon & 0x0400) == 0;
            }
        } else if value & 0x8000 == 0 {
            // Bit 15 clear: abort DMA
            self.fifo_len = 0;
            self.grants = 0;
            self.dma_state = DskDmaState::Off;
            self.dma_enable = false;
        }
    }

    /// Write the DSKSYNC register.
    pub fn write_dsksync(&mut self, value: u16) {
        self.dsksync = value;
    }

    fn selected_drive_with_disk(&self) -> Option<usize> {
        (0..self.drives.len())
            .find(|&index| self.selected & (1 << index) == 0 && self.drives[index].data.is_some())
    }

    /// Transfer one word for accelerated reads, writes or manual stepping.
    /// Real-time DD reads use the clocked FIFO in the scanline runner.
    /// Returns true if chip RAM was accessed (for DMA slot accounting).
    ///
    /// # Panics
    /// Panics if MFM track encoding fails (should not happen with valid ADF data).
    #[allow(clippy::cast_possible_truncation, clippy::same_item_push)]
    pub fn disk_dma_cycle(&mut self, chip_ram: &mut [u8]) -> bool {
        if self.dma_state == DskDmaState::Write {
            if self.dsk_length > 0 {
                let addr = self.dskpt as usize;
                let mut mfm_word = 0u16;
                if addr + 1 < chip_ram.len() {
                    mfm_word = (u16::from(chip_ram[addr]) << 8) | u16::from(chip_ram[addr + 1]);
                }
                self.write_buffer.push(mfm_word);
                self.dskpt = self.dskpt.wrapping_add(2);
                self.dsk_length -= 1;

                // Populate DSKBYTR value
                let mut bytr = mfm_word & 0x00FF;
                bytr |= 0x8000; // BYTERDY (byte is ready)
                bytr |= 0x4000; // DMAON
                bytr |= 0x2000; // DISKWRITE
                if mfm_word == self.dsksync {
                    bytr |= 0x1000; // WORDEQUAL
                }
                self.dskbytr_val = bytr;

                if self.dsk_length == 0 {
                    // DMA complete — fire DSKBLK interrupt
                    self.pending_blk_irq = true;
                    self.dma_state = DskDmaState::Off;
                    if let Some(index) = self.selected_drive_with_disk() {
                        self.write_decoded_track(index);
                    }
                }
                return true;
            }
            return false;
        }

        if self.dma_state != DskDmaState::Read {
            return false;
        }

        let Some(index) = self.selected_drive_with_disk() else {
            return false;
        };
        let drv = &mut self.drives[index];

        // Ensure MFM track is built
        if drv.mfm_track.is_empty() {
            drv.mfm_track = encode_mfm_track(
                drv.data.as_deref().unwrap(),
                drv.cyl,
                self.side,
                track_words(self.ntsc),
            );
        }

        // Read next word from MFM track
        #[allow(clippy::cast_possible_truncation, clippy::same_item_push)]
        let track_len = drv.mfm_track.len() as u32;
        let mfm_word = drv.mfm_track[(drv.mfm_pos / 16) as usize % track_len as usize];
        drv.mfm_pos = (drv.mfm_pos + 16) % (track_len * 16);

        // Shift into word register for sync detection
        self.word = mfm_word;

        // Populate DSKBYTR value
        let mut bytr = mfm_word & 0x00FF;
        bytr |= 0x8000; // BYTERDY (byte is ready)
        if self.dma_state != DskDmaState::Off {
            bytr |= 0x4000; // DMAON
        }
        if self.dsklen & 0x4000 != 0 {
            bytr |= 0x2000; // DISKWRITE
        }
        if self.word == self.dsksync {
            bytr |= 0x1000; // WORDEQUAL
        }
        self.dskbytr_val = bytr;

        // Check for sync word match
        if !self.dma_enable && self.word == self.dsksync {
            // Sync found! Fire DSKSYNC interrupt and enable DMA transfer.
            self.dma_enable = true;
            self.pending_sync_irq = true;
        }

        // If DMA is enabled (sync was found), transfer word to chip RAM
        if self.dma_enable && self.dsk_length > 0 {
            let addr = self.dskpt as usize;
            if addr + 1 < chip_ram.len() {
                chip_ram[addr] = (mfm_word >> 8) as u8;
                chip_ram[addr + 1] = (mfm_word & 0xFF) as u8;
            }
            self.dskpt = self.dskpt.wrapping_add(2);
            self.dsk_length -= 1;

            if self.dsk_length == 0 {
                // DMA complete — fire DSKBLK interrupt
                self.pending_blk_irq = true;
                self.dma_state = DskDmaState::Off;
                self.dma_enable = false;
            }
            return true;
        }

        false
    }

    /// Robust sector-by-sector MFM track decoder that decodes standard AmigaDOS
    /// floppy sector MFM writes and commits valid sectors to the drive buffer.
    #[allow(clippy::cast_possible_truncation)]
    fn write_decoded_track(&mut self, drv_idx: usize) {
        let drv = &mut self.drives[drv_idx];
        let Some(ref mut adf_data) = drv.data else {
            return;
        };

        let words = &self.write_buffer;
        let mut offset = 0usize;

        while offset + 1 < words.len() {
            if words[offset] != 0x4489 || words[offset + 1] != 0x4489 {
                offset += 1;
                continue;
            }
            while offset < words.len() && words[offset] == 0x4489 {
                offset += 1;
            }

            if offset + 540 > words.len() {
                break;
            }

            let id_odd =
                ((u32::from(words[offset]) << 16) | u32::from(words[offset + 1])) & 0x5555_5555;
            let id_even =
                ((u32::from(words[offset + 2]) << 16) | u32::from(words[offset + 3])) & 0x5555_5555;
            let id = (id_odd << 1) | id_even;
            offset += 4;

            let sector = ((id >> 8) & 0xFF) as usize;
            if sector >= SECTORS_PER_TRACK as usize {
                continue;
            }

            let mut header_checksum = id_odd ^ id_even;
            for i in 0..4 {
                let odd = ((u32::from(words[offset + i * 2]) << 16)
                    | u32::from(words[offset + i * 2 + 1]))
                    & 0x5555_5555;
                let even = ((u32::from(words[offset + 8 + i * 2]) << 16)
                    | u32::from(words[offset + 8 + i * 2 + 1]))
                    & 0x5555_5555;
                header_checksum ^= odd ^ even;
            }
            offset += 16;

            let chk_odd =
                ((u32::from(words[offset]) << 16) | u32::from(words[offset + 1])) & 0x5555_5555;
            let chk_even =
                ((u32::from(words[offset + 2]) << 16) | u32::from(words[offset + 3])) & 0x5555_5555;
            let expected_header_checksum = (chk_odd << 1) | chk_even;
            offset += 4;

            if header_checksum != expected_header_checksum {
                continue;
            }

            let data_chk_odd =
                ((u32::from(words[offset]) << 16) | u32::from(words[offset + 1])) & 0x5555_5555;
            let data_chk_even =
                ((u32::from(words[offset + 2]) << 16) | u32::from(words[offset + 3])) & 0x5555_5555;
            let expected_data_checksum = (data_chk_odd << 1) | data_chk_even;
            offset += 4;

            let mut data_checksum = 0u32;
            let mut sector_data = [0u8; 512];
            for long_idx in 0..128 {
                let odd = ((u32::from(words[offset + long_idx * 2]) << 16)
                    | u32::from(words[offset + long_idx * 2 + 1]))
                    & 0x5555_5555;
                let even = ((u32::from(words[offset + 256 + long_idx * 2]) << 16)
                    | u32::from(words[offset + 256 + long_idx * 2 + 1]))
                    & 0x5555_5555;
                data_checksum ^= odd ^ even;
                let data = (odd << 1) | even;
                sector_data[long_idx * 4..long_idx * 4 + 4].copy_from_slice(&data.to_be_bytes());
            }

            if data_checksum != expected_data_checksum {
                offset += 512;
                continue;
            }

            offset += 512;

            // Commit sector data to active track in ADF buffer
            let track_number = u32::from(drv.cyl) * 2 + u32::from(self.side);
            let track_offset = (track_number * TRACK_SIZE + (sector as u32) * SECTOR_SIZE) as usize;
            if track_offset + 512 <= adf_data.len() {
                adf_data[track_offset..track_offset + 512].copy_from_slice(&sector_data);
                drv.dirty = true;
                drv.mfm_track.clear(); // Clear track cache to force re-encoding
            }
        }
    }

    /// Returns the first selected drive index (active low), or 0 if none.
    #[must_use]
    pub fn first_selected_drive(&self) -> usize {
        for dr in 0..4u8 {
            if self.selected & (1 << dr) == 0 {
                return dr as usize;
            }
        }
        0
    }

    /// Check if a drive is at track 0.
    #[must_use]
    pub fn at_track0(&self) -> bool {
        let dr = self.first_selected_drive();
        self.drives[dr].cyl == 0
    }

    /// Check if a selected drive has a disk.
    #[must_use]
    pub fn has_disk(&self) -> bool {
        let dr = self.first_selected_drive();
        self.drives[dr].data.is_some()
    }

    /// Check if motor is on for a selected drive.
    #[must_use]
    pub fn motor_on(&self) -> bool {
        let dr = self.first_selected_drive();
        self.drives[dr].motor
    }

    /// Get the current drive ID bit (MSB of shift register) for the selected drive.
    /// A standard DD drive shifts out ones. An absent drive returns zero.
    #[must_use]
    pub fn drive_id_bit(&self) -> u8 {
        let dr = self.first_selected_drive();
        let d = &self.drives[dr];
        u8::from(d.id_bit())
    }

    /// Check if any drive is currently selected.
    #[must_use]
    pub const fn any_drive_selected(&self) -> bool {
        self.selected != 0x0F
    }

    /// Advance floppy drive motor spin-up delays by one scanline.
    pub fn tick_scanline(&mut self) {
        for d in &mut self.drives {
            if d.dskready_up_time > 0 && d.data.is_some() {
                d.dskready_up_time = d.dskready_up_time.saturating_sub(1);
                if d.dskready_up_time == 0 && d.motor {
                    d.dskready = true;
                }
            }
        }
    }
}

impl Default for FloppyController {
    fn default() -> Self {
        Self::new()
    }
}

/// Encode one ADF track into standard `AmigaDOS` MFM format.
fn encode_mfm_track(adf: &[u8], cyl: u8, side: u8, words: u32) -> Vec<u16> {
    let track_number = u32::from(cyl) * 2 + u32::from(side);
    let track_offset = track_number as usize * TRACK_SIZE as usize;

    let mut mfm = vec![0xAAAA; words as usize];
    let mut offset = gap_words(words);
    let mut prev_bit = false;

    for sector in 0..SECTORS_PER_TRACK {
        let mut sector_mfm = [0u16; MFM_WORDS_PER_SECTOR + 1];
        sector_mfm[0] = if prev_bit { 0x2AAA } else { 0xAAAA };
        sector_mfm[1] = 0xAAAA;
        sector_mfm[2] = 0x4489;
        sector_mfm[3] = 0x4489;

        let header =
            (0xFF_u32 << 24) | (track_number << 16) | (sector << 8) | (SECTORS_PER_TRACK - sector);
        encode_mfm_long_raw(&mut sector_mfm, 4, header);

        // Four longwords of sector label are zero for plain ADF images.
        for label in 0..4 {
            encode_mfm_odd_raw(&mut sector_mfm, 8 + label * 2, 0);
            encode_mfm_even_raw(&mut sector_mfm, 16 + label * 2, 0);
        }

        let header_checksum = checksum_mfm_longs(&sector_mfm[4..24]);
        encode_mfm_long_raw(&mut sector_mfm, 24, header_checksum);

        let sec_offset = track_offset + (sector as usize) * SECTOR_SIZE as usize;
        for byte_offset in (0..SECTOR_SIZE as usize).step_by(4) {
            let idx = sec_offset + byte_offset;
            let long = if idx + 3 < adf.len() {
                u32::from_be_bytes([adf[idx], adf[idx + 1], adf[idx + 2], adf[idx + 3]])
            } else {
                0
            };
            let data_word = byte_offset / 2;
            encode_mfm_odd_raw(&mut sector_mfm, 32 + data_word, long);
            encode_mfm_even_raw(&mut sector_mfm, 288 + data_word, long);
        }

        let data_checksum = checksum_mfm_longs(&sector_mfm[32..544]);
        encode_mfm_long_raw(&mut sector_mfm, 28, data_checksum);

        mfmcode(&mut sector_mfm[4..=544]);

        for word in &sector_mfm[..MFM_WORDS_PER_SECTOR] {
            mfm[offset % words as usize] = *word;
            offset += 1;
        }
        prev_bit = sector_mfm[MFM_WORDS_PER_SECTOR - 1] & 1 != 0;
        mfm[offset % words as usize] = sector_mfm[MFM_WORDS_PER_SECTOR];
    }

    mfm
}

fn encode_mfm_long_raw(dst: &mut [u16], offset: usize, value: u32) {
    encode_mfm_odd_raw(dst, offset, value);
    encode_mfm_even_raw(dst, offset + 2, value);
}

#[allow(clippy::cast_possible_truncation)]
fn encode_mfm_odd_raw(dst: &mut [u16], offset: usize, value: u32) {
    let odd = (value >> 1) & 0x5555_5555;
    dst[offset] = (odd >> 16) as u16;
    dst[offset + 1] = odd as u16;
}

#[allow(clippy::cast_possible_truncation)]
fn encode_mfm_even_raw(dst: &mut [u16], offset: usize, value: u32) {
    let even = value & 0x5555_5555;
    dst[offset] = (even >> 16) as u16;
    dst[offset + 1] = even as u16;
}

fn checksum_mfm_longs(words: &[u16]) -> u32 {
    let mut checksum = 0u32;
    for pair in words.as_chunks::<2>().0 {
        checksum ^= (u32::from(pair[0]) << 16) | u32::from(pair[1]);
    }
    checksum
}

#[allow(clippy::cast_possible_truncation)]
fn mfmcode(words: &mut [u16]) {
    let mut last_word = 0u32;
    for word in words {
        let value = u32::from(*word) & 0x5555_5555;
        let last_value = (last_word << 16) | value;
        let not_last_value = 0x5555_5555 & !last_value;
        let clock_bits = (not_last_value << 1) & (not_last_value >> 1);
        *word = (value | clock_bits) as u16;
        last_word = value;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dsklen_double_write_starts_dma() {
        let mut ctrl = FloppyController::new();
        let adf = vec![0u8; (TRACK_SIZE * 160) as usize];
        ctrl.insert_disk(0, adf);
        ctrl.selected = 0x0E; // DF0 selected
        ctrl.write_dsklen(0x8000 | 0x64, 0x0400);
        assert_eq!(ctrl.dma_state, DskDmaState::Off);
        ctrl.write_dsklen(0x8000 | 0x64, 0x0400);
        assert_eq!(ctrl.dma_state, DskDmaState::Read);
    }

    #[test]
    fn default_floppy_speed_is_compatible() {
        let ctrl = FloppyController::new();
        assert_eq!(ctrl.speed_percent(), FLOPPY_SPEED_COMPATIBLE_PERCENT);
    }

    #[test]
    fn rejects_unsupported_floppy_speed() {
        let mut ctrl = FloppyController::new();
        assert!(!ctrl.set_speed_percent(300));
        assert_eq!(ctrl.speed_percent(), FLOPPY_SPEED_COMPATIBLE_PERCENT);
    }

    #[test]
    fn compatible_speed_advances_one_track_per_revolution() {
        let mut ctrl = FloppyController::new();
        let mut words = 0usize;

        for _ in 0..PAL_SCANLINES_PER_FLOPPY_REVOLUTION {
            words += ctrl.dma_word_cycles_for_scanline();
        }

        assert_eq!(words, MFM_TRACK_WORDS as usize);
    }

    #[test]
    fn fast_800_speed_advances_eight_tracks_per_revolution() {
        let mut ctrl = FloppyController::new();
        assert!(ctrl.set_speed_percent(800));
        let mut words = 0usize;

        for _ in 0..PAL_SCANLINES_PER_FLOPPY_REVOLUTION {
            words += ctrl.dma_word_cycles_for_scanline();
        }

        assert_eq!(words, (MFM_TRACK_WORDS * 8) as usize);
    }

    #[test]
    fn turbo_speed_uses_fixed_scanline_budget() {
        let mut ctrl = FloppyController::new();
        assert!(ctrl.set_speed_percent(FLOPPY_SPEED_TURBO_PERCENT));

        assert_eq!(
            ctrl.dma_word_cycles_for_scanline(),
            TURBO_DSK_WORD_CYCLES_PER_SCANLINE
        );
    }

    // WinUAE ab97b12f, disk.cpp DSKLEN_2 and DISK_start, normal speed.
    // Arming a multiword transfer is independent of finding a sync word.
    #[test]
    fn empty_drive_waits_for_sync_until_read_is_aborted() {
        let mut ctrl = FloppyController::new();
        ctrl.selected = 0x0E;
        ctrl.drives[0].motor = true;
        ctrl.write_dsklen(0x8064, 0x0400);
        ctrl.write_dsklen(0x8064, 0x0400);
        assert!(!ctrl.pending_sync_irq && !ctrl.pending_blk_irq);
        assert_eq!(ctrl.dma_state, DskDmaState::Read);

        let mut ram = [0x55; 256];
        for _ in 0..20_000 {
            assert!(!ctrl.disk_dma_cycle(&mut ram));
        }
        assert_eq!(ram, [0x55; 256]);
        assert_eq!(ctrl.dskpt, 0);
        assert_eq!(ctrl.dsk_length, 100);
        assert!(!ctrl.dma_enable);
        assert!(!ctrl.pending_sync_irq && !ctrl.pending_blk_irq);
        ctrl.write_dsklen(0, 0);
        assert_eq!(ctrl.dma_state, DskDmaState::Off);
        assert!(!ctrl.pending_sync_irq && !ctrl.pending_blk_irq);
    }

    #[test]
    fn empty_drive_write_completes_only_after_fetching_the_block() {
        let mut ctrl = FloppyController::new();
        ctrl.selected = 0x0E;
        ctrl.drives[0].motor = true;
        ctrl.write_dsklen(0xc003, 0);
        ctrl.write_dsklen(0xc003, 0);
        let mut ram = [0x55; 6];
        for _ in 0..3 {
            assert!(!ctrl.pending_blk_irq);
            assert!(ctrl.disk_dma_cycle(&mut ram));
        }
        assert_eq!(ctrl.dskpt, 6);
        assert!(ctrl.pending_blk_irq);
        assert!(!ctrl.pending_sync_irq);
        assert!(!ctrl.drives[0].dirty);
        assert_eq!(ctrl.dma_state, DskDmaState::Off);
    }

    #[test]
    fn with_disk_sync_found_and_dma_completes() {
        let mut ctrl = FloppyController::new();
        let adf = vec![0u8; (TRACK_SIZE * 160) as usize];
        ctrl.insert_disk(0, adf);
        ctrl.selected = 0x0E; // DF0 selected
        ctrl.drives[0].motor = true;
        ctrl.dskpt = 0x1000;
        ctrl.write_dsksync(0x4489);
        ctrl.write_dsklen(0x8000 | 0x0A, 0x0400); // 10 words
        ctrl.write_dsklen(0x8000 | 0x0A, 0x0400);

        let mut ram = vec![0u8; 65536];
        let mut cycles = 0;
        while !ctrl.pending_blk_irq && cycles < 20000 {
            ctrl.disk_dma_cycle(&mut ram);
            cycles += 1;
        }
        assert!(ctrl.pending_sync_irq, "sync should have been found");
        assert!(ctrl.pending_blk_irq, "DMA should have completed");
    }

    #[test]
    fn encoded_track_decodes_back_to_adf_sectors() {
        let mut adf = vec![0u8; (TRACK_SIZE * 160) as usize];
        for (idx, byte) in adf.iter_mut().enumerate() {
            *byte = idx.wrapping_mul(37).wrapping_add(11).to_le_bytes()[0];
        }

        let track = encode_mfm_track(&adf, 0, 0, MFM_TRACK_WORDS);
        let decoded = decode_amigados_track(&track, 0);

        assert_eq!(&decoded, &adf[..TRACK_SIZE as usize]);
    }

    #[test]
    fn step_changes_track() {
        let mut ctrl = FloppyController::new();
        ctrl.selected = 0x0E; // DF0 selected
        // Step inward: direction=0, then rising edge on step
        ctrl.disk_select(0b1111_0000); // DF0 selected, DIR=0, STEP=0, motor off
        ctrl.disk_select(0b1111_0001); // STEP rising edge
        assert_eq!(ctrl.drives[0].cyl, 1);

        // Step outward: direction=1 moves back toward track 0
        ctrl.disk_select(0b1111_0010); // DIR=1, STEP=0
        ctrl.disk_select(0b1111_0011); // STEP rising edge
        assert_eq!(ctrl.drives[0].cyl, 0);
    }

    #[test]
    fn motor_control() {
        let mut ctrl = FloppyController::new();
        // Select DF0 with motor bit low: motor turns on.
        ctrl.disk_select(0b0111_0000);
        assert!(ctrl.drives[0].motor);

        // The motor flip-flop only changes on the next high→low select edge.
        ctrl.disk_select(0b1111_1000); // all drives deselected
        assert!(ctrl.drives[0].motor);
        ctrl.disk_select(0b1111_0000); // DF0 selected with motor bit high
        assert!(!ctrl.drives[0].motor);
    }

    fn decode_amigados_track(track: &[u16], track_number: u8) -> Vec<u8> {
        let mut decoded = vec![0u8; TRACK_SIZE as usize];
        let mut seen = [false; SECTORS_PER_TRACK as usize];
        let mut offset = 0usize;

        while offset + 1 < track.len() && !seen.iter().all(|s| *s) {
            if track[offset] != 0x4489 || track[offset + 1] != 0x4489 {
                offset += 1;
                continue;
            }
            while offset < track.len() && track[offset] == 0x4489 {
                offset += 1;
            }

            if offset + MFM_WORDS_PER_SECTOR - 4 > track.len() {
                break;
            }

            let id_odd = get_mfm_long(track, offset);
            let id_even = get_mfm_long(track, offset + 2);
            let id = (id_odd << 1) | id_even;
            offset += 4;

            let sector = ((id >> 8) & 0xFF) as usize;
            assert_eq!(((id >> 16) & 0xFF) as u8, track_number);
            assert!(sector < SECTORS_PER_TRACK as usize);

            let mut header_checksum = id_odd ^ id_even;
            for _ in 0..4 {
                let odd = get_mfm_long(track, offset);
                let even = get_mfm_long(track, offset + 8);
                header_checksum ^= odd ^ even;
                offset += 2;
            }
            offset += 8;

            let checksum_odd = get_mfm_long(track, offset);
            let checksum_even = get_mfm_long(track, offset + 2);
            let expected_header_checksum = (checksum_odd << 1) | checksum_even;
            assert_eq!(expected_header_checksum, header_checksum);
            offset += 4;

            let data_checksum_odd = get_mfm_long(track, offset);
            let data_checksum_even = get_mfm_long(track, offset + 2);
            let mut data_checksum = (data_checksum_odd << 1) | data_checksum_even;
            offset += 4;

            for long_idx in 0..128 {
                let odd = get_mfm_long(track, offset);
                let even = get_mfm_long(track, offset + 256);
                data_checksum ^= odd ^ even;
                let data = (odd << 1) | even;
                let dst = sector * SECTOR_SIZE as usize + long_idx * 4;
                decoded[dst..dst + 4].copy_from_slice(&data.to_be_bytes());
                offset += 2;
            }
            assert_eq!(data_checksum, 0);
            offset += 256;
            seen[sector] = true;
        }

        assert!(seen.iter().all(|s| *s));
        decoded
    }

    fn get_mfm_long(track: &[u16], offset: usize) -> u32 {
        ((u32::from(track[offset]) << 16) | u32::from(track[offset + 1])) & 0x5555_5555
    }

    #[test]
    fn test_write_dma_accumulates_and_decodes_track() {
        let mut ctrl = FloppyController::new();
        // Initialize an ADF data track with zeros
        let adf = vec![0u8; (TRACK_SIZE * 160) as usize];
        ctrl.insert_disk(0, adf.clone());
        ctrl.selected = 0x0E; // DF0 selected
        ctrl.drives[0].motor = true;

        // Create MFM track with modified sector 0 data
        let mut modified_adf = adf.clone();
        modified_adf[0..12].copy_from_slice(b"HELLO WORLD!");
        let mfm_track = encode_mfm_track(&modified_adf, 0, 0, MFM_TRACK_WORDS);

        // Put the MFM words into chip RAM at 0x1000
        let mut chip_ram = vec![0u8; 65536];
        let start_addr = 0x1000;
        for (i, word) in mfm_track.iter().enumerate() {
            let addr = start_addr + i * 2;
            chip_ram[addr] = (word >> 8) as u8;
            chip_ram[addr + 1] = (word & 0xFF) as u8;
        }

        // Start write DMA for the entire track
        let track_words = MFM_TRACK_WORDS as u16;
        ctrl.dskpt = start_addr as u32;
        ctrl.write_dsklen(0x8000 | 0x4000 | track_words, 0);
        ctrl.write_dsklen(0x8000 | 0x4000 | track_words, 0);

        assert_eq!(ctrl.dma_state, DskDmaState::Write);

        // Step through write DMA cycles
        for _ in 0..track_words {
            ctrl.disk_dma_cycle(&mut chip_ram);
        }

        // DMA should have completed and track decoded
        assert_eq!(ctrl.dma_state, DskDmaState::Off);
        assert!(ctrl.pending_blk_irq);
        assert!(ctrl.drives[0].dirty);

        // Check if sector data in DF0 data buffer has been updated
        let updated_adf = ctrl.drives[0].data.as_ref().unwrap();
        assert_eq!(&updated_adf[0..12], b"HELLO WORLD!");
    }
}
