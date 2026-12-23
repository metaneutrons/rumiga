// SPDX-License-Identifier: GPL-3.0-only
//! Paula audio transfers on the OCS chip bus. FS-UAE 3.2.35 audio.cpp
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
}

impl AudioDma {
    pub(crate) fn valid(&self) -> bool {
        (self.requests | self.grants) < (1 << NUM_CHANNELS)
            && self
                .irq_delay
                .iter()
                .all(|&delay| delay <= crate::cia::PAULA_DELAY)
    }
}

impl AudioState {
    pub(crate) fn update_dma(&mut self, chips: &CustomChipState) {
        for (i, ch) in self.channels.iter_mut().enumerate() {
            let enabled = chips.dmaen(custom::DMA_AUD0 << i);
            if enabled == ch.dma_enabled {
                continue;
            }
            ch.dma_enabled = enabled;
            if enabled {
                ch.phase = AudioPhase::Prime;
                ch.len_counter = ch.len;
                ch.irq_pending = false;
                self.dma.requests |= 1 << i;
            } else if !matches!(ch.phase, AudioPhase::Playing(_)) {
                ch.phase = AudioPhase::Idle;
            }
        }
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
    }

    pub(crate) fn owns_slot(&self, h: u16) -> bool {
        matches!(h, 13 | 15 | 17 | 19) && self.dma.grants & (1 << ((h - 13) / 2)) != 0
    }

    pub(crate) fn tick_dma(&mut self, h: u16, ram: &[u8], intreq: u16) -> u16 {
        let mut irq = self.advance_periods(intreq);
        // A transfer starts on the arriving edge. Its bus reservation
        // remains visible to a CPU request for that same colour clock.
        let slot = h + 1;
        if self.owns_slot(slot) {
            let i = usize::from((slot - 13) / 2);
            irq |= self.fetch_word(i, ram);
        }
        irq
    }

    fn advance_periods(&mut self, intreq: u16) -> u16 {
        let mut irq = 0;
        for (i, ch) in self.channels.iter_mut().enumerate() {
            self.dma.irq_delay[i] = self.dma.irq_delay[i].saturating_sub(2);
            let AudioPhase::Playing(word) = ch.phase else {
                continue;
            };
            ch.period_counter = ch.period_counter.saturating_sub(1);
            if ch.period_counter != 0 {
                continue;
            }
            if ch.high_byte {
                // Turning DMA off does not retract a pending bus request.
                // Finish the low byte, then stop once the IRQ is held.
                if !ch.dma_enabled && intreq & (custom::INT_AUD0 << i) != 0 {
                    ch.phase = AudioPhase::Idle;
                    continue;
                }
                ch.play_word();
                if ch.dma_enabled {
                    self.dma.requests |= 1 << i;
                }
                if core::mem::take(&mut ch.irq_pending) || !ch.dma_enabled {
                    irq |= custom::INT_AUD0 << i;
                    self.dma.irq_delay[i] = crate::cia::PAULA_DELAY;
                }
            } else {
                ch.high_byte = true;
                ch.sample_byte = word.to_be_bytes()[1].cast_signed();
                ch.period_counter = ch.period;
            }
        }
        irq
    }

    fn fetch_word(&mut self, i: usize, ram: &[u8]) -> u16 {
        let mut irq = 0;
        let ch = &mut self.channels[i];
        let data = (ch.ptr as usize)
            .checked_rem(ram.len())
            .and_then(|addr| ram.get(addr..addr + 2))
            .map_or(0, |bytes| u16::from_be_bytes([bytes[0], bytes[1]]));
        ch.ptr = if ch.phase == AudioPhase::Prime || ch.len_counter == 1 {
            ch.ptr_reload
        } else {
            ch.ptr.wrapping_add(2)
        };
        ch.write_data(data);
        match ch.phase {
            AudioPhase::Prime => {
                irq |= custom::INT_AUD0 << i;
                self.dma.irq_delay[i] = crate::cia::PAULA_DELAY;
                self.dma.requests |= 1 << i;
                if ch.len_counter != 1 {
                    ch.len_counter = ch.len_counter.wrapping_sub(1);
                }
                ch.phase = AudioPhase::First;
            }
            AudioPhase::First => {
                ch.play_word();
                self.dma.requests |= 1 << i;
            }
            AudioPhase::Idle | AudioPhase::Playing(_) => {}
        }
        irq
    }
}

impl AudioChannel {
    // FS-UAE AUDxDAT. During playback both CPU and DMA writes clock
    // the length counter. Only the DMA fetch advances the pointer.
    pub(crate) fn write_data(&mut self, data: u16) {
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

    fn play_word(&mut self) {
        self.phase = AudioPhase::Playing(self.dat);
        self.sample_byte = self.dat.to_be_bytes()[0].cast_signed();
        self.high_byte = false;
        self.period_counter = self.period;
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
        audio.update_dma(&chips);
        assert!(!audio.owns_slot(19));
        let end = 19 + u32::from(LINE_CLOCKS) + 147 * 2 * 199;
        for t in 0..end {
            let h = u16::try_from(t % u32::from(LINE_CLOCKS)).unwrap();
            if h == 0 {
                audio.hsync();
            }
            let irq = audio.tick_dma(h, &[0, 0, 0x80, 0x11], 0);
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
        audio.update_dma(&CustomChipState::default());
        audio.hsync();
        assert!(audio.owns_slot(13));
        for h in 0..15 {
            assert_eq!(audio.tick_dma(h, &[1, 2], 0), 0);
        }
        assert_eq!(audio.channels[0].dat, 0x0102);
        assert_eq!(audio.tick_dma(15, &[1, 2], 0), custom::INT_AUD0);
        for h in 16..34 {
            assert_eq!(audio.tick_dma(h, &[1, 2], custom::INT_AUD0), 0);
        }
        assert_eq!(audio.channels[0].phase, AudioPhase::Idle);
    }
}
