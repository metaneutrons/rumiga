// SPDX-License-Identifier: GPL-3.0-only
//! A500 DD read path. Reference: FS-UAE 3.2.35 disk.cpp DISK_update,
//! disk_doupdate_read, DISK_start, disk_dmal and custom.cpp dmal_emu.

use super::{
    DskDmaState, FLOPPY_SPEED_COMPATIBLE_PERCENT, FloppyController, encode_mfm_track, gap_words,
    track_words,
};
use crate::custom;

/// Bit cell length in 1/256 colour clocks (`NORMAL_FLOPPY_SPEED`).
pub(super) const fn bit_ticks(ntsc: bool) -> u32 {
    if ntsc { 1812 } else { 1829 }
}

// FS-UAE random.cpp seeds MT19937 with the sum of vertical sync count
// and raster line. Mechanical events only need the first few samples.
// Compute the first twist from the seed recurrence without retaining a
// 624-word generator per drive or depending on host randomness.
fn noise(seed: u32) -> [u32; 10] {
    // One spin-up draw, one length draw and up to eight noise bits.
    const SAMPLES: usize = 10;
    const MT_OFFSET: usize = 397;
    let mut samples = [0; SAMPLES];
    if seed == 0 {
        return samples;
    }
    let mut head = [0; SAMPLES + 1];
    let mut state = seed;
    head[0] = seed;
    for i in 1..(MT_OFFSET + SAMPLES) {
        state = (state ^ (state >> 30))
            .wrapping_mul(1_812_433_253)
            .wrapping_add(u32::try_from(i).expect("MT index"));
        if i < head.len() {
            head[i] = state;
        } else if i >= MT_OFFSET {
            let k = i - MT_OFFSET;
            let pair = (head[k] & 0x8000_0000) | (head[k + 1] & 0x7fff_ffff);
            let mut y = state ^ (pair >> 1);
            if pair & 1 != 0 {
                y ^= 0x9908_b0df;
            }
            y ^= y >> 11;
            y ^= (y << 7) & 0x9d2c_5680;
            y ^= (y << 15) & 0xefc6_0000;
            samples[k] = y ^ (y >> 18);
        }
    }
    samples
}

fn track_bit(track: &[u16], pos: u32) -> u16 {
    (track[(pos / 16) as usize % track.len()] >> (15 - pos % 16)) & 1
}

impl FloppyController {
    // FS-UAE drive_insert combines two draws for the angular position.
    // Keep the result on the circular DD track even when bit 31 is set.
    pub(super) fn insert_position(&self) -> u32 {
        let draws = noise(self.vsync_count);
        (draws[0] | (draws[1] << 16)) % (track_words(self.ntsc) * 16)
    }

    pub(crate) fn vsync(&mut self) {
        self.vsync_count = self.vsync_count.wrapping_add(1);
    }

    pub(super) fn mechanical_noise(&mut self, drive: usize, vpos: u16, startup: bool) {
        let random = noise(self.vsync_count.wrapping_add(u32::from(vpos)));
        if startup {
            self.drives[drive].dskready_up_time += (random[0] & 511) as u16;
        }
        let start = usize::from(startup);
        let count = ((random[start] >> 4) & 7) as usize + 1;
        for value in &random[start + 1..=start + count] {
            self.word = self.word << 1 | u16::from(value & 0x1000 != 0);
            self.bit_offset = (self.bit_offset + 1) & 15;
        }
    }

    pub(crate) fn timed_read(&self) -> bool {
        self.speed_percent == FLOPPY_SPEED_COMPATIBLE_PERCENT
            && self.dma_state != DskDmaState::Write
    }

    // A small variation of the gap length once per revolution.
    fn gap_variation(&self, vpos: u16) -> u32 {
        let random = noise(self.vsync_count.wrapping_add(u32::from(vpos)));
        // FS-UAE inputdevice_vsync consumes the first draw
        // for inputdelay before line zero reaches DISK_hsync.
        let draw = usize::from(vpos == 0 && self.vsync_count != 0);
        1 + (random[draw] >> 4) % 3
    }

    // Clock the drive at register strobes and HSYNC. Spindle rotation
    // continues while deselected, independently of DMAEN and DSKEN.
    pub(crate) fn rotate(
        &mut self,
        h: u16,
        line: u16,
        vpos: u16,
        dma: bool,
        wordsync: bool,
    ) -> bool {
        let ticks = u32::from(h.saturating_sub(self.disk_hpos)) * 256;
        self.disk_hpos = h % line;
        let cell = bit_ticks(self.ntsc);
        let words = track_words(self.ntsc);
        let track_bits = words * 16;
        let gap_splice = (gap_words(words) * 8 / 3) * 2;
        let mut index = false;
        for drive in 0..4 {
            let d = &mut self.drives[drive];
            let Some(data) = d.data.as_deref() else {
                continue;
            };
            if !d.motor {
                continue;
            }
            let bits = (d.bit_ticks + ticks) / cell;
            d.bit_ticks = (d.bit_ticks + ticks) % cell;
            if self.selected & (1 << drive) != 0 {
                d.mfm_pos = (d.mfm_pos + bits) % track_bits;
                continue;
            }
            if d.mfm_track.is_empty() {
                d.mfm_track = encode_mfm_track(data, d.cyl, self.side, words);
            }
            let mut pos = d.mfm_pos;
            for _ in 0..bits {
                let track = &self.drives[drive].mfm_track;
                let bit = track_bit(track, pos);
                self.shift(bit, dma, wordsync);
                pos += 1;
                if pos == track_bits {
                    pos = 0;
                    index = true;
                } else if pos as usize == gap_splice {
                    pos += self.gap_variation(vpos);
                }
            }
            self.drives[drive].mfm_pos = pos;
        }
        if h == line {
            self.grants = if dma { self.fifo_len } else { 0 };
        }
        index
    }

    // FS-UAE 3.2.35 disk_doupdate_predict schedules a separate sync
    // interrupt outside read DMA. The prediction starts with whole bit
    // cells at the last update, independently of the spindle remainder.
    pub(crate) fn sync_slot(&self, line: u16) -> Option<u16> {
        if self.dsksync == 0 || self.dma_state != DskDmaState::Off || !self.timed_read() {
            return None;
        }
        let drive = &self.drives[self.selected_drive_with_disk()?];
        if !drive.motor || drive.mfm_track.is_empty() {
            return None;
        }
        let mut word = self.word;
        let remaining = u32::from(line.saturating_sub(self.disk_hpos)) * 256;
        let cell = bit_ticks(self.ntsc);
        for n in 1..=remaining / cell {
            let pos = (drive.mfm_pos + n - 1) % (track_words(self.ntsc) * 16);
            word = (word << 1) | track_bit(&drive.mfm_track, pos);
            if word == self.dsksync {
                return Some(self.disk_hpos + u16::try_from(n * cell / 256).ok()?);
            }
        }
        None
    }

    fn shift(&mut self, bit: u16, dma: bool, wordsync: bool) {
        self.word = (self.word << 1) | bit;
        let reading = self.dma_state == DskDmaState::Read;
        if self.bit_offset == 15
            && reading
            && dma
            && self.dma_enable
            && self.dsk_length > 0
            && self.fifo_len < 3
        {
            if self.dsklen & 0x3fff == 1 {
                self.finish_read();
            } else {
                self.fifo[usize::from(self.fifo_len)] = self.word;
                self.fifo_len += 1;
                self.dsk_length -= 1;
            }
        }
        if self.bit_offset & 7 == 7 {
            self.dskbytr_val =
                0x8000 | (self.word & 0xff) | if reading && dma { 0x4000 } else { 0 };
        }
        if self.word == self.dsksync {
            self.dskbytr_val |= 0x1000;
            if reading {
                self.pending_sync_irq = true;
                self.dma_enable = true;
            }
            if wordsync {
                self.bit_offset = 15;
            }
        }
        self.bit_offset = (self.bit_offset + 1) & 15;
    }

    pub(crate) fn has_grants(&self) -> bool {
        self.grants > 0 && self.fifo_len > 0
    }

    // FS-UAE disk_dmal assigns the last N slots at HSYNC. A transfer
    // consumes its word at the start of the slot, but the CPU cannot
    // claim the remainder, even if a new instruction starts there.
    pub(crate) fn owns_slot(&self, h: u16) -> bool {
        matches!(h, 7 | 9 | 11) && h + 2 * u16::from(self.grants) >= 13
    }

    pub(crate) fn disk_slot(&self, h: u16) -> bool {
        self.owns_slot(h) && h + 2 * u16::from(self.fifo_len) >= 13
    }

    pub(crate) fn drain_word(&mut self, ram: &mut [u8]) {
        if let Some(address) = (self.dskpt as usize).checked_rem(ram.len())
            && let Some(dst) = ram.get_mut(address..address + 2)
        {
            dst.copy_from_slice(&self.fifo[0].to_be_bytes());
        }
        self.fifo.rotate_left(1);
        self.fifo_len -= 1;
        self.dskpt = self.dskpt.wrapping_add(2);
        if self.dsk_length == 0 && self.fifo_len == 0 {
            self.finish_read();
        }
    }

    fn finish_read(&mut self) {
        self.dma_state = DskDmaState::Off;
        self.dma_enable = false;
        self.dsklen = 0;
        self.prev_dsklen = 0;
        self.dsk_length = 0;
        self.pending_blk_irq = true;
        self.block_delay = crate::cia::PAULA_DELAY;
    }

    pub(crate) fn advance_ipl(&mut self, clocks: u32) {
        self.block_delay = self
            .block_delay
            .saturating_sub(u8::try_from(clocks).unwrap_or(u8::MAX));
    }

    pub(crate) fn delayed_interrupt(&self) -> u16 {
        u16::from(self.block_delay != 0) * custom::INT_DSKBLK
    }

    pub(crate) fn take_interrupts(&mut self) -> u16 {
        let sync = core::mem::take(&mut self.pending_sync_irq);
        let block = core::mem::take(&mut self.pending_blk_irq);
        (u16::from(sync) * custom::INT_DSKSYN) | (u16::from(block) * custom::INT_DSKBLK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{events::LINE_CLOCKS, video::VideoStandard};
    use alloc::vec;

    fn spinning() -> FloppyController {
        let mut disk = FloppyController::new();
        disk.insert_disk(0, vec![0; 901_120]);
        disk.selected = 0xe;
        disk.drives[0].motor = true;
        disk
    }

    // FS-UAE 3.2.35 DISK_update with a 227-slot PAL raster, 100% DD.
    #[test]
    fn deselection_keeps_the_spindle_running_but_freezes_the_shifter() {
        let mut disk = spinning();
        disk.selected = 0xf;
        assert!(!disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 0, false, false));
        assert_eq!(disk.drives[0].mfm_pos, 31);
        assert_eq!(disk.drives[0].bit_ticks, 1413);
        assert_eq!(disk.word, 0);
        disk.selected = 0xe;
        disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 1, false, false);
        assert_eq!(disk.drives[0].mfm_pos, 63);
        assert_eq!(disk.word, 0x5555);
        assert_eq!(disk.bit_offset, 0);
        disk.drives[0].mfm_pos = track_words(false) * 16 - 1;
        assert!(disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 2, false, false));
        assert!(!disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 3, false, false));
    }

    // FS-UAE 3.2.35 disk.cpp FLOPPY_WRITE_LEN and NORMAL_FLOPPY_SPEED.
    #[test]
    fn a_revolution_takes_the_same_time_in_both_standards() {
        for (standard, clocks) in [
            (VideoStandard::Pal, 724_055_u32),
            (VideoStandard::Ntsc, 724_686),
        ] {
            let mut disk = FloppyController::for_standard(standard);
            let words = track_words(disk.ntsc);
            assert_eq!(
                encode_mfm_track(&[], 0, 0, words).len(),
                words as usize,
                "the gap follows the track length"
            );
            disk.drives[0].data = Some(vec![0; 901_120]);
            disk.drives[0].motor = true;
            // Deselected drives rotate without the gap variation.
            disk.selected = 0xf;
            for _ in 0..clocks {
                disk.disk_hpos = 0;
                disk.rotate(1, LINE_CLOCKS, 0, false, false);
            }
            assert_eq!(disk.drives[0].mfm_pos, words * 16 - 1);
            disk.disk_hpos = 0;
            disk.rotate(1, LINE_CLOCKS, 0, false, false);
            assert_eq!(disk.drives[0].mfm_pos, 0);
        }
    }

    // First read of a standard PAL DD track. The second DSKLEN
    // strobe resets the cell timer but preserves the shifter's phase.
    #[test]
    fn read_fifo_reserves_the_last_slots_and_interrupts_only_after_drain() {
        let mut disk = spinning();
        disk.drives[0].mfm_pos = 61_369;
        disk.drives[0].bit_ticks = 1155;
        disk.disk_hpos = 198;
        disk.word = 0x5555;
        disk.write_dsklen(0x8002, 0);
        disk.write_dsklen(0x8002, 0);
        disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 61, true, false);
        assert!(!disk.has_grants());
        disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 62, true, false);
        assert!(!disk.disk_slot(7));
        assert!(disk.disk_slot(9) && disk.disk_slot(11));
        assert_eq!(disk.dsk_length, 0);
        let mut ram = [0; 4];
        disk.drain_word(&mut ram);
        assert_eq!(ram, [0x55, 0x55, 0, 0]);
        assert_eq!(disk.take_interrupts(), 0);
        assert!(disk.owns_slot(9));
        assert!(!disk.disk_slot(9) && disk.disk_slot(11));
        disk.drain_word(&mut ram);
        assert_eq!(ram, [0x55; 4]);
        assert_eq!(disk.dskpt, 4);
        assert!(disk.owns_slot(11));
        assert!(!disk.has_grants());
        assert_eq!(disk.take_interrupts(), custom::INT_DSKBLK);
        assert_eq!(disk.take_interrupts(), 0);
        disk.advance_ipl(5);
        assert_eq!(disk.delayed_interrupt(), custom::INT_DSKBLK);
        disk.advance_ipl(1);
        assert_eq!(disk.delayed_interrupt(), 0);
        disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 63, true, false);
        assert!(!disk.owns_slot(9) && !disk.owns_slot(11));
    }

    // FS-UAE 3.2.35 disk_doupdate_predict / DISK_handler, PAL DD.
    // Two adjacent sync marks, with the first four bits already shifted.
    #[test]
    fn idle_drive_predicts_sync_slots_without_changing_phase() {
        let mut disk = spinning();
        disk.drives[0].mfm_track = vec![0x4489, 0x4489];
        disk.drives[0].mfm_pos = 4;
        disk.drives[0].bit_ticks = 1148;
        disk.word = 4;
        assert_eq!(disk.sync_slot(LINE_CLOCKS), None);
        disk.write_dsksync(0x4489);
        assert_eq!(disk.sync_slot(LINE_CLOCKS), Some(85));
        assert_eq!(disk.drives[0].mfm_pos, 4);
        disk.rotate(85, LINE_CLOCKS, 0, false, true);
        assert_eq!(disk.sync_slot(LINE_CLOCKS), Some(199));
        disk.write_dsklen(0x8002, 0x400);
        disk.write_dsklen(0x8002, 0x400);
        assert_eq!(disk.sync_slot(LINE_CLOCKS), None);
    }

    // FS-UAE wordsync_detected follows doreaddma on each bit.
    #[test]
    fn unaligned_sync_opens_the_gate_for_the_following_word() {
        let mut disk = spinning();
        disk.write_dsksync(0x4489);
        disk.bit_offset = 7;
        disk.write_dsklen(0x8002, 0x400);
        disk.write_dsklen(0x8002, 0x400);
        for word in [0x4489u16, 0xaaaa, 0xabcd] {
            for shift in (0..16).rev() {
                disk.shift((word >> shift) & 1, true, true);
            }
        }
        assert_eq!(disk.take_interrupts(), custom::INT_DSKSYN);
        assert_eq!(disk.fifo_len, 2);
        assert_eq!(&disk.fifo[..2], &[0xaaaa, 0xabcd]);
    }

    // FS-UAE 3.2.35 disk_doupdate_read, PAL DD. At the first
    // HSYNC after VSYNC the splice skips two bits, not one.
    #[test]
    fn first_scanline_splice_follows_the_vsync_draw() {
        let mut disk = spinning();
        disk.vsync_count = 781;
        disk.drives[0].mfm_pos = 1856;
        disk.drives[0].bit_ticks = 330;
        disk.rotate(LINE_CLOCKS, LINE_CLOCKS, 0, true, false);
        assert_eq!(disk.drives[0].mfm_pos, 1889);
    }

    // FS-UAE drive_insert on a stopped DD drive. The new medium
    // starts at its own angular position, retaining the drive phase.
    #[test]
    fn runtime_media_change_keeps_the_drive_clock() {
        for (vsync, ticks, pos) in [
            (1364, 1179, 64709),
            (2192, 1492, 75744),
            (5260, 1547, 32439),
        ] {
            let mut disk = spinning();
            disk.drives[0].motor = false;
            disk.vsync_count = vsync;
            disk.drives[0].bit_ticks = ticks;
            let image = disk.eject_disk(0).unwrap();
            disk.insert_disk(0, image);
            let d = &disk.drives[0];
            assert_eq!((d.mfm_pos, d.bit_ticks), (pos, ticks));
            assert!(d.disk_changed);
        }
    }

    #[test]
    fn head_motion_and_splice_use_reproducible_raster_noise() {
        // FS-UAE drive_motor and update_jitter at two observed PAL beam positions.
        let mut disk = spinning();
        disk.drives[0].motor = false;
        disk.vsync_count = 84;
        disk.select_at(0xff, 104);
        assert_eq!(disk.bit_offset, 2);
        disk.vsync_count = 145;
        disk.select_at(0x77, 202);
        assert_eq!(disk.drives[0].dskready_up_time, 5793);
        assert_eq!(disk.bit_offset, 3);
        disk.vsync_count = 176;
        disk.drives[0].mfm_pos = 1865;
        disk.rotate(8, LINE_CLOCKS, 126, false, false);
        assert_eq!(disk.drives[0].mfm_pos, 1867);
    }
}
