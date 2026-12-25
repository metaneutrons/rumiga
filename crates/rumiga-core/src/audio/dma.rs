// SPDX-License-Identifier: GPL-3.0-only
//! Paula audio transfers on the chip bus. FS-UAE 3.2.35 audio.cpp
//! `audio_state_channel2`, `audio_dmal` and custom.cpp `events_dmal_hsync`.

use super::{AudioChannel, AudioState, NUM_CHANNELS};
use crate::{chipset::CustomChipState, custom};

/// State of a channel on the chip bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioPhase {
    /// No pending transfer.
    #[default]
    Idle,
    /// First DMA slot reloads the pointer.
    Prime,
    /// Fetch the first sample word.
    First,
    /// Alternately output the high and low bytes at the programmed period.
    /// The latched word stays stable while DMA refills the data register.
    Playing(u16),
}

/// Paula requests latched across scanlines and outstanding interrupt delays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioDma {
    /// Remaining base clocks until each audio IRQ reaches IPL.
    pub irq_delay: [u8; NUM_CHANNELS],
    /// Channels requesting a transfer at the next HSYNC.
    pub requests: u8,
    /// Audio slots granted at the last HSYNC.
    pub grants: u8,
    /// `AUDxVOL` as of the last period reload.
    pub output_volume: [u8; NUM_CHANNELS],
    /// Requests that also reload the pointer in bits 0 to 3, the same for
    /// grants in bits 4 to 7. Or [`Self::UNKNOWN_RELOADS`].
    pub reloads: u8,
    /// Last word each channel put out. A volume modulator repeats it.
    pub words: [u16; NUM_CHANNELS],
}

impl AudioDma {
    /// Marks a snapshot from before `reloads` existed.
    pub const UNKNOWN_RELOADS: u8 = u8::MAX;

    // UAE setdr. Paula decides on the reload when it asks for the word.
    fn request(&mut self, channel: usize, reload: bool) {
        self.requests |= 1 << channel;
        self.reloads |= u8::from(reload) << channel;
    }

    pub(crate) fn valid(&self) -> bool {
        (self.requests | self.grants) < (1 << NUM_CHANNELS)
            && self
                .irq_delay
                .iter()
                .all(|&delay| delay <= crate::cia::PAULA_DELAY)
            && self.output_volume.iter().all(|&volume| volume <= 64)
    }
}

// ADKCON attachment of one channel, bits n (volume) and n + 4 (period).
#[derive(Clone, Copy)]
struct Attach {
    volume: bool,
    period: bool,
}

impl Attach {
    const fn new(adkcon: u16, channel: usize) -> Self {
        Self {
            volume: adkcon & (1 << channel) != 0,
            period: adkcon & (0x10 << channel) != 0,
        }
    }

    // UAE napnav. A pure period modulator needs its next word at the
    // middle of the current one, all other channels at the end.
    const fn at_word_end(self) -> bool {
        self.volume || !self.period
    }
}

impl AudioState {
    /// `restart` selects UAE's rule for the 68020 and faster processors: DMA
    /// that is switched back on before the last word ends starts over. Paula
    /// itself continues the word, which players on a fast CPU do not expect.
    pub(crate) fn update_dma(&mut self, chips: &CustomChipState, restart: bool) {
        for (i, ch) in self.channels.iter_mut().enumerate() {
            let enabled = chips.dmaen(custom::DMA_AUD0 << i);
            if enabled == ch.dma_enabled {
                continue;
            }
            ch.dma_enabled = enabled;
            let playing = matches!(ch.phase, AudioPhase::Playing(_));
            if enabled && (restart || !playing) {
                if let AudioPhase::Playing(word) = ch.phase {
                    ch.sample_byte = word.to_be_bytes()[1].cast_signed();
                }
                ch.phase = AudioPhase::Prime;
                ch.len_counter = ch.len;
                ch.irq_pending = false;
                self.dma.request(i, true);
            } else if !enabled && !playing {
                ch.phase = AudioPhase::Idle;
            }
        }
    }

    /// Older snapshots do not say which requests reload the pointer.
    pub(crate) fn restore_reloads(&mut self) {
        if self.dma.reloads != AudioDma::UNKNOWN_RELOADS {
            return;
        }
        let mut reload = 0;
        for (i, ch) in self.channels.iter().enumerate() {
            if ch.phase == AudioPhase::Prime || ch.len_counter == 1 {
                reload |= 1 << i;
            }
        }
        self.dma.reloads = reload & self.dma.requests | (reload & self.dma.grants) << 4;
    }

    pub(crate) fn active(&self) -> bool {
        self.dma.grants != 0
            || self.channels.iter().any(|ch| ch.phase != AudioPhase::Idle)
            || self.dma.irq_delay != [0; NUM_CHANNELS]
    }

    pub(crate) fn delayed_interrupts(&self) -> u16 {
        let mut mask = 0;
        for (i, &delay) in self.dma.irq_delay.iter().enumerate() {
            if delay != 0 {
                mask |= custom::INT_AUD0 << i;
            }
        }
        mask
    }

    pub(crate) fn hsync(&mut self) {
        self.dma.grants = core::mem::take(&mut self.dma.requests);
        self.dma.reloads <<= 4;
    }

    pub(crate) fn owns_slot(&self, h: u16) -> bool {
        matches!(h, 13 | 15 | 17 | 19) && self.dma.grants & (1 << ((h - 13) / 2)) != 0
    }

    /// Clock one slot. `adkcon` holds the attach bits, `fast` is explained
    /// at [`Self::write_data`].
    pub(crate) fn tick_dma(
        &mut self,
        h: u16,
        ram: &[u8],
        intreq: u16,
        adkcon: u16,
        fast: bool,
    ) -> u16 {
        let (mut irq, mut changed) = self.advance_periods(intreq, adkcon);
        // A transfer starts on the arriving edge. Its bus reservation
        // remains visible to a CPU request for that same colour clock.
        let slot = h + 1;
        if self.owns_slot(slot) {
            let i = usize::from((slot - 13) / 2);
            irq |= self.fetch_word(i, ram, intreq | irq, adkcon, fast);
            changed = true;
        }
        if changed {
            self.note_levels(adkcon);
        }
        irq
    }

    fn advance_periods(&mut self, intreq: u16, adkcon: u16) -> (u16, bool) {
        let mut irq = 0;
        let mut changed = false;
        for i in 0..NUM_CHANNELS {
            self.dma.irq_delay[i] = self.dma.irq_delay[i].saturating_sub(2);
            let ch = &mut self.channels[i];
            let AudioPhase::Playing(word) = ch.phase else {
                continue;
            };
            // A period of zero counts 65,536 colour clocks.
            ch.period_counter = ch.period_counter.wrapping_sub(1);
            if ch.period_counter != 0 {
                continue;
            }
            changed = true;
            let attach = Attach::new(adkcon, i);
            let word_end = ch.high_byte;
            // Turning DMA off does not retract a pending bus request.
            // Finish the low byte, then stop once the IRQ is held.
            if word_end && !ch.dma_enabled && intreq & (custom::INT_AUD0 << i) != 0 {
                ch.phase = AudioPhase::Idle;
                ch.irq_pending = false;
                continue;
            }
            let transfer = if word_end {
                attach.at_word_end()
            } else {
                attach.period
            };
            if transfer {
                let enabled = ch.dma_enabled;
                if enabled {
                    self.dma.request(i, ch.len_counter == 1);
                }
                if !enabled || core::mem::take(&mut ch.irq_pending) {
                    irq |= custom::INT_AUD0 << i;
                    self.dma.irq_delay[i] = crate::cia::PAULA_DELAY;
                }
            }
            if word_end {
                self.start_word(i, adkcon);
            } else {
                if attach.period {
                    self.modulate_period(i);
                }
                let ch = &mut self.channels[i];
                ch.high_byte = true;
                ch.sample_byte = word.to_be_bytes()[1].cast_signed();
                self.reload_period(i);
            }
        }
        (irq, changed)
    }

    fn fetch_word(&mut self, i: usize, ram: &[u8], intreq: u16, adkcon: u16, fast: bool) -> u16 {
        let ch = &mut self.channels[i];
        let data = (ch.ptr as usize)
            .checked_rem(ram.len())
            .and_then(|addr| ram.get(addr..addr + 2))
            .map_or(0, |bytes| u16::from_be_bytes([bytes[0], bytes[1]]));
        ch.ptr = if self.dma.reloads & (0x10 << i) != 0 {
            ch.ptr_reload
        } else {
            ch.ptr.wrapping_add(2)
        };
        self.write_data(i, data, intreq, adkcon, fast)
    }

    /// A new `AUDxDAT` word from the CPU, the Copper or DMA. Paula cannot
    /// tell them apart. Returns the interrupt it raises.
    ///
    /// `fast` selects UAE's rule for the 68020 and faster processors. They
    /// can answer the interrupt of a very short word before it ends, which
    /// would raise another one. Such a word therefore ends at once.
    pub(crate) fn write_data(
        &mut self,
        i: usize,
        data: u16,
        intreq: u16,
        adkcon: u16,
        fast: bool,
    ) -> u16 {
        let irq = custom::INT_AUD0 << i;
        let idle = self.channels[i].phase == AudioPhase::Idle;
        let requested = self.accept_word(i, data, adkcon);
        // Without DMA the first word starts an idle channel, unless its
        // interrupt is still pending. Later words wait for the period.
        if !idle || self.channels[i].dma_enabled || intreq & irq != 0 {
            return requested;
        }
        self.dma.irq_delay[i] = crate::cia::PAULA_DELAY;
        self.start_word(i, adkcon);
        let ch = &mut self.channels[i];
        if fast && (1..10).contains(&ch.period) {
            ch.sample_byte = self.dma.words[i].to_be_bytes()[1].cast_signed();
            ch.phase = AudioPhase::Idle;
        }
        irq
    }

    // UAE AUDxDAT outside the idle state.
    fn accept_word(&mut self, i: usize, data: u16, adkcon: u16) -> u16 {
        let ch = &mut self.channels[i];
        ch.write_data(data);
        match ch.phase {
            AudioPhase::Prime => {
                self.dma.irq_delay[i] = crate::cia::PAULA_DELAY;
                self.dma.request(i, ch.len_counter == 1);
                if ch.len_counter != 1 {
                    ch.len_counter = ch.len_counter.wrapping_sub(1);
                }
                ch.phase = AudioPhase::First;
                custom::INT_AUD0 << i
            }
            AudioPhase::First => {
                self.start_word(i, adkcon);
                if Attach::new(adkcon, i).at_word_end() {
                    let reload = self.channels[i].len_counter == 1;
                    self.dma.request(i, reload);
                }
                0
            }
            AudioPhase::Idle | AudioPhase::Playing(_) => 0,
        }
    }

    // UAE loaddat with modper clear, then state 2. An attached channel
    // sends the word to the next one and keeps its own output word.
    fn start_word(&mut self, i: usize, adkcon: u16) {
        let ch = &mut self.channels[i];
        let mut word = ch.dat;
        if Attach::new(adkcon, i).volume {
            word = self.dma.words[i];
            let volume = ch.dat;
            if let Some(next) = self.channels.get_mut(i + 1) {
                next.write_volume(volume);
            }
        }
        self.dma.words[i] = word;
        let ch = &mut self.channels[i];
        ch.phase = AudioPhase::Playing(word);
        ch.sample_byte = word.to_be_bytes()[0].cast_signed();
        ch.high_byte = false;
        self.reload_period(i);
    }

    fn modulate_period(&mut self, i: usize) {
        let period = self.channels[i].dat;
        if let Some(next) = self.channels.get_mut(i + 1) {
            next.write_period(period);
        }
    }

    // WinUAE 07491870 loadper. FS-UAE 3.2.35 applies AUDxVOL at once.
    fn reload_period(&mut self, i: usize) {
        let ch = &mut self.channels[i];
        ch.period_counter = ch.period;
        self.dma.output_volume[i] = ch.volume.to_be_bytes()[1];
    }
}

impl AudioChannel {
    // FS-UAE AUDxDAT. During playback both CPU and DMA writes clock
    // the length counter. Only the DMA fetch advances the pointer.
    fn write_data(&mut self, data: u16) {
        self.dat = data;
        if self.dma_enabled && matches!(self.phase, AudioPhase::Playing(_)) {
            if self.len_counter == 1 {
                self.len_counter = self.len;
                self.irq_pending = true;
            } else {
                self.len_counter = self.len_counter.wrapping_sub(1);
            }
        }
    }

    pub(crate) fn write_volume(&mut self, value: u16) {
        // Seven register bits. Bit 6 alone means full volume.
        self.volume = (value & 0x7f).min(64);
    }

    pub(crate) fn write_period(&mut self, value: u16) {
        self.period = if value == 0 { 0 } else { value.max(4) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::LINE_CLOCKS;

    // FS-UAE 3.2.35 audio_state_channel2 states 1, 5, 2 and 3.
    // AUD3 at period 199 and length 148 first requests slot 19,
    // then signals again after one line and 147 complete words.
    #[test]
    fn audio_dma_primes_then_counts_words_at_the_latched_period() {
        let mut audio = AudioState::new();
        let mut chips = CustomChipState::default();
        chips.dmacon = custom::DMA_MASTER | custom::DMA_AUD3;
        let ch = &mut audio.channels[3];
        ch.ptr_reload = 2;
        ch.len = 148;
        ch.period = 199;
        audio.update_dma(&chips, false);
        assert!(!audio.owns_slot(19));
        let end = 19 + u32::from(LINE_CLOCKS) + 147 * 2 * 199;
        for t in 0..end {
            let h = u16::try_from(t % u32::from(LINE_CLOCKS)).unwrap();
            if h == 0 {
                audio.hsync();
            }
            let irq = audio.tick_dma(h, &[0, 0, 0x80, 0x11], 0, 0, false);
            let edge = t + 1;
            let expected = if edge == 19 || edge == end {
                custom::INT_AUD3
            } else {
                0
            };
            assert_eq!(irq, expected, "colour clock {edge}");
            if edge == 19 {
                assert!(audio.owns_slot(19));
                assert!(!audio.owns_slot(17));
                assert_eq!(audio.channels[3].ptr, 2);
            }
            if (19..=22).contains(&edge) {
                assert_eq!(audio.delayed_interrupts() != 0, edge < 22);
            }
            if edge == 19 + u32::from(LINE_CLOCKS) {
                assert_eq!(audio.channels[3].sample_byte, -128);
            }
            if edge == 19 + u32::from(LINE_CLOCKS) + 199 {
                assert_eq!(audio.channels[3].sample_byte, 17);
            }
        }
    }

    fn playing(channel: usize, word: u16) -> AudioState {
        let mut audio = AudioState::new();
        audio.dma.words[channel] = word;
        let ch = &mut audio.channels[channel];
        ch.phase = AudioPhase::Playing(word);
        ch.sample_byte = word.to_be_bytes()[0].cast_signed();
        ch.high_byte = false;
        ch.period = 4;
        ch.period_counter = 4;
        audio
    }

    // UAE loaddat. The volume modulator repeats its own last word.
    #[test]
    fn volume_modulation_writes_the_next_channel_at_the_word_end() {
        let mut audio = playing(0, 0x1234);
        audio.channels[0].dat = 0xff20;
        for h in 0..8 {
            assert_eq!(audio.channels[1].volume, 0, "slot {h}");
            let irq = audio.tick_dma(h, &[], 0, 1, false);
            assert_eq!(irq != 0, h == 7);
        }
        // The upper bits do not count and 0x7f means 64.
        assert_eq!(audio.channels[1].volume, 0x20);
        assert_eq!(audio.channels[0].phase, AudioPhase::Playing(0x1234));
        audio.channels[0].dat = 0x7f;
        for h in 0..8 {
            audio.tick_dma(h, &[], 0, 1, false);
        }
        assert_eq!(audio.channels[1].volume, 64);
        // Neither level nor volume of the modulator reaches the output.
        assert!(
            audio
                .log
                .edges
                .iter()
                .all(|edge| edge.channel == 1 || edge.level.sample == 0)
        );
    }

    // UAE audio_state_channel2 state 2 with napnav clear.
    #[test]
    fn period_modulation_loads_and_requests_at_the_middle_of_a_word() {
        for (dat, period) in [(300, 300), (0, 0), (1, 4)] {
            let mut audio = playing(2, 0x1234);
            audio.channels[2].dma_enabled = true;
            audio.channels[2].len_counter = 1;
            audio.channels[2].dat = dat;
            for h in 0..4 {
                assert_eq!(audio.dma.requests, 0);
                audio.tick_dma(h, &[], 0, 0x40, false);
            }
            assert_eq!(audio.channels[3].period, period);
            assert_eq!((audio.dma.requests, audio.dma.reloads), (4, 4));
            audio.dma.requests = 0;
            for h in 4..8 {
                audio.tick_dma(h, &[], 0, 0x40, false);
            }
            assert_eq!(audio.dma.requests, 0);
        }
    }

    // WinUAE 07491870 audio_state_channel2, setirq 21 and 31.
    #[test]
    fn a_finished_block_raises_one_interrupt_under_period_modulation() {
        for (adkcon, expected) in [(0, 7), (0x40, 3), (0x44, 3)] {
            let mut audio = playing(2, 0x1234);
            audio.channels[2].dma_enabled = true;
            audio.channels[2].irq_pending = true;
            for h in 0..16 {
                let irq = audio.tick_dma(h, &[], 0, adkcon, false);
                assert_eq!(irq != 0, h == expected, "{adkcon:02x}, slot {h}");
            }
        }
    }

    #[test]
    fn attached_channel_three_has_no_successor() {
        let mut audio = playing(3, 0x1234);
        audio.channels[3].dat = 0x40;
        for h in 0..8 {
            audio.tick_dma(h, &[], 0, 0x88, false);
        }
        assert!(
            audio.channels[..3]
                .iter()
                .all(|ch| (ch.volume, ch.period) == (0, 0))
        );
        assert_eq!(audio.channels[3].phase, AudioPhase::Playing(0x1234));
    }

    // UAE states 0, 2 and 3 without DMA.
    #[test]
    fn manual_words_play_until_an_interrupt_stays_unanswered() {
        let mut audio = AudioState::new();
        audio.channels[1].period = 4;
        assert_eq!(audio.write_data(1, 0x1122, custom::INT_AUD1, 0, false), 0);
        assert_eq!(audio.channels[1].phase, AudioPhase::Idle);
        assert_eq!(audio.write_data(1, 0x3344, 0, 0, false), custom::INT_AUD1);
        // The next word waits for the end of the current one.
        assert_eq!(audio.write_data(1, 0x5566, 0, 0, false), 0);
        let mut played = [0; 4];
        for (i, sample) in played.iter_mut().enumerate() {
            *sample = audio.channels[1].sample_byte;
            for h in 0..4 {
                let irq =
                    audio.tick_dma(h, &[], if i == 3 { custom::INT_AUD1 } else { 0 }, 0, false);
                assert_eq!(irq != 0, i == 1 && h == 3);
            }
        }
        assert_eq!(played, [0x33, 0x44, 0x55, 0x66]);
        assert_eq!(audio.channels[1].phase, AudioPhase::Idle);
        assert_eq!(audio.channels[1].sample_byte, 0x66);
    }

    // UAE audio_state_channel2 state 0, for audio.device.
    #[test]
    fn a_short_manual_word_raises_one_interrupt_with_a_fast_cpu() {
        for (period, fast, idle) in [
            (9, true, true),
            (9, false, false),
            (10, true, false),
            (0, true, false),
        ] {
            let mut audio = AudioState::new();
            audio.channels[2].write_period(period);
            assert_eq!(audio.write_data(2, 0x1234, 0, 0, fast), custom::INT_AUD2);
            let ch = &audio.channels[2];
            assert_eq!(ch.phase == AudioPhase::Idle, idle);
            assert_eq!(ch.sample_byte, if idle { 0x34 } else { 0x12 });
        }
    }

    // WinUAE 07491870 loadper. Confirmed by scripts/winuae/paula.py.
    #[test]
    fn a_new_volume_waits_for_the_period_counter() {
        let mut audio = playing(0, 0x1234);
        audio.channels[0].write_volume(64);
        audio.note_levels(0);
        for h in 0..4 {
            assert_eq!(audio.log.edges.last().unwrap().level.output_volume, 0);
            audio.tick_dma(h, &[], 0, 0, false);
        }
        assert_eq!(audio.log.edges.last().unwrap().level.output_volume, 64);
        assert_eq!(audio.log.edges.last().unwrap().level.sample, 0x34);
    }

    // FS-UAE 3.2.35 setdr. A CPU word can wrap the length counter
    // between the request and its transfer.
    #[test]
    fn the_request_decides_on_the_pointer_reload() {
        for reload in [false, true] {
            let mut audio = playing(0, 0);
            let ch = &mut audio.channels[0];
            ch.dma_enabled = true;
            ch.period_counter = 0;
            ch.len = 5;
            ch.len_counter = if reload { 1 } else { 2 };
            ch.ptr = 4;
            ch.ptr_reload = 10;
            audio.dma.request(0, reload);
            audio.write_data(0, 0, 0, 0, false);
            audio.hsync();
            audio.tick_dma(12, &[0; 16], 0, 0, false);
            assert_eq!(audio.channels[0].ptr, if reload { 10 } else { 6 });
        }
    }

    #[test]
    fn older_snapshots_derive_the_pointer_reloads() {
        let mut audio = playing(1, 0);
        audio.channels[0].phase = AudioPhase::Prime;
        audio.channels[1].len_counter = 1;
        audio.dma.requests = 0b0101;
        audio.dma.grants = 0b0010;
        audio.dma.reloads = AudioDma::UNKNOWN_RELOADS;
        audio.restore_reloads();
        assert_eq!(audio.dma.reloads, 0b0010_0001);
        audio.restore_reloads();
        assert_eq!(audio.dma.reloads, 0b0010_0001);
    }

    // UAE usehacks(). Only processors faster than the 68000 restart.
    #[test]
    fn enabling_dma_during_a_word_restarts_only_with_a_fast_cpu() {
        for restart in [false, true] {
            let mut audio = playing(0, 0x1234);
            let mut chips = CustomChipState::default();
            chips.dmacon = custom::DMA_MASTER | custom::DMA_AUD0;
            audio.update_dma(&chips, restart);
            let expected = if restart {
                AudioPhase::Prime
            } else {
                AudioPhase::Playing(0x1234)
            };
            assert_eq!(audio.channels[0].phase, expected);
            assert_eq!(audio.dma.requests, u8::from(restart));
        }
    }

    // A pending DMAL transfer survives DMACON clear. Paula finishes
    // the current word and raises the manual-mode IRQ until acknowledged.
    #[test]
    fn disabling_audio_does_not_cancel_an_outstanding_fetch() {
        let mut audio = AudioState::new();
        let ch = &mut audio.channels[0];
        ch.dma_enabled = true;
        ch.phase = AudioPhase::Playing(0);
        ch.high_byte = true;
        ch.period = 9;
        ch.period_counter = 16;
        audio.dma.requests = 1;
        audio.update_dma(&CustomChipState::default(), false);
        audio.hsync();
        assert!(audio.owns_slot(13));
        for h in 0..15 {
            assert_eq!(audio.tick_dma(h, &[1, 2], 0, 0, false), 0);
        }
        assert_eq!(audio.channels[0].dat, 0x0102);
        assert_eq!(audio.tick_dma(15, &[1, 2], 0, 0, false), custom::INT_AUD0);
        for h in 16..34 {
            assert_eq!(audio.tick_dma(h, &[1, 2], custom::INT_AUD0, 0, false), 0);
        }
        assert_eq!(audio.channels[0].phase, AudioPhase::Idle);
    }
}
