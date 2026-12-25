// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Paula audio emulation.
//!
//! `dma` clocks the four channels on the chip bus. `output` turns their
//! level changes into PCM for the host.

#![allow(
    clippy::branches_sharing_code,
    clippy::cast_lossless,
    clippy::cast_precision_loss
)]

mod dma;
mod output;
pub use dma::{AudioDma, AudioPhase};
pub use output::{AudioEdge, AudioLevel, AudioLog};

/// Number of audio channels (Paula has 4).
pub const NUM_CHANNELS: usize = 4;

/// PAL color clock frequency in Hz.
pub const AMIGA_CLOCK_PAL: u32 = crate::events::PAL_CLOCK_HZ;

/// Output sample rate in Hz.
pub const OUTPUT_SAMPLE_RATE: u32 = 44_100;

/// Per-channel stereo mix configuration.
#[derive(Clone, Copy, Debug)]
pub struct ChannelMix {
    /// Left channel percentage (0–100).
    pub left_pct: u8,
    /// Right channel percentage (0–100).
    pub right_pct: u8,
}

/// State of a single Paula audio channel.
#[derive(Clone, Debug)]
pub struct AudioChannel {
    /// Sample pointer (`AUDxLC`).
    pub ptr: u32,
    /// Length in words (`AUDxLEN`).
    pub len: u16,
    /// Period (`AUDxPER`) — lower value = higher frequency.
    pub period: u16,
    /// Volume 0–64 (`AUDxVOL`).
    pub volume: u16,
    /// DMA startup and playback phase.
    pub phase: AudioPhase,
    /// Data register (`AUDxDAT`).
    pub dat: u16,
    /// Reload pointer (latched at start).
    pub ptr_reload: u32,
    /// Remaining length counter in words.
    pub len_counter: u16,
    /// Period countdown (decremented each DMA tick).
    pub period_counter: u16,
    /// Current output sample (signed 8-bit).
    pub sample_byte: i8,
    /// Which byte of dat to output next (true = high byte first).
    pub high_byte: bool,
    /// Channel DMA enabled.
    pub dma_enabled: bool,
    /// Interrupt pending (buffer empty).
    pub irq_pending: bool,
}

impl Default for AudioChannel {
    fn default() -> Self {
        Self {
            ptr: 0,
            len: 0,
            period: 0,
            volume: 0,
            dat: 0,
            phase: AudioPhase::Idle,
            ptr_reload: 0,
            len_counter: 0,
            period_counter: 0,
            sample_byte: 0,
            high_byte: true,
            dma_enabled: false,
            irq_pending: false,
        }
    }
}

crate::state::device_state! {
    AudioSnapshot;
    /// Paula audio state for all four channels.
    #[derive(Clone, Debug)]
    pub struct AudioState {
        /// Requests and interrupts shared by the four chip-bus channels.
        dma: AudioDma,
        /// The four audio channels.
        pub channels: [AudioChannel; NUM_CHANNELS],
        /// Per-channel stereo mix configuration.
        pub channel_mix: [ChannelMix; NUM_CHANNELS],
        /// Elapsed part of the current output sample.
        frac_accum: u32,
        /// Left filter state for digital low-pass filtering.
        pub filter_state_l: f32,
        /// Right filter state for digital low-pass filtering.
        pub filter_state_r: f32,
        /// Whether the low-pass audio filter (LED filter) is active.
        pub filter_active: bool,
        /// Whether the IIR filter state has been initialized with the first sample.
        pub filter_initialized: bool,
        /// Level changes for the host. Empty after a restore.
        pub log: AudioLog,
    }
}

impl AudioState {
    /// Creates a new `AudioState` with default Amiga stereo separation:
    /// channels 0 and 3 fully left, channels 1 and 2 fully right.
    #[must_use]
    pub fn new() -> Self {
        Self {
            dma: AudioDma::default(),
            channels: [
                AudioChannel::default(),
                AudioChannel::default(),
                AudioChannel::default(),
                AudioChannel::default(),
            ],
            channel_mix: [
                ChannelMix {
                    left_pct: 100,
                    right_pct: 0,
                },
                ChannelMix {
                    left_pct: 0,
                    right_pct: 100,
                },
                ChannelMix {
                    left_pct: 0,
                    right_pct: 100,
                },
                ChannelMix {
                    left_pct: 100,
                    right_pct: 0,
                },
            ],
            frac_accum: 0,
            filter_state_l: 0.0,
            filter_state_r: 0.0,
            filter_active: false,
            filter_initialized: false,
            log: AudioLog::default(),
        }
    }

    /// Sets the stereo mix percentages for a given channel.
    pub fn set_channel_mix(&mut self, channel: usize, left_pct: u8, right_pct: u8) {
        if channel < NUM_CHANNELS {
            self.channel_mix[channel] = ChannelMix {
                left_pct,
                right_pct,
            };
        }
    }

    /// Apply stereo separation scaling between mono (0%) and hard-pan (100%).
    ///
    /// At 100% (default), channels 0 and 3 are 100% left, 1 and 2 are 100% right.
    /// At 0%, all channels are mixed 50% left and 50% right (mono).
    /// Panning scales linearly in between.
    pub fn apply_separation(&mut self, separation: u8) {
        let sep = separation.min(100);
        let main_pct = 50 + sep / 2;
        let cross_pct = 50 - sep / 2;

        self.channel_mix[0] = ChannelMix {
            left_pct: main_pct,
            right_pct: cross_pct,
        };
        self.channel_mix[1] = ChannelMix {
            left_pct: cross_pct,
            right_pct: main_pct,
        };
        self.channel_mix[2] = ChannelMix {
            left_pct: cross_pct,
            right_pct: main_pct,
        };
        self.channel_mix[3] = ChannelMix {
            left_pct: main_pct,
            right_pct: cross_pct,
        };
    }
}

impl Default for AudioState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_stereo_mix() {
        let state = AudioState::new();
        assert_eq!(state.channel_mix[0].left_pct, 100);
        assert_eq!(state.channel_mix[0].right_pct, 0);
        assert_eq!(state.channel_mix[1].left_pct, 0);
        assert_eq!(state.channel_mix[1].right_pct, 100);
        assert_eq!(state.channel_mix[2].left_pct, 0);
        assert_eq!(state.channel_mix[2].right_pct, 100);
        assert_eq!(state.channel_mix[3].left_pct, 100);
        assert_eq!(state.channel_mix[3].right_pct, 0);
    }

    #[test]
    fn test_apply_separation() {
        let mut state = AudioState::new();

        // Test 100% (default)
        state.apply_separation(100);
        assert_eq!(state.channel_mix[0].left_pct, 100);
        assert_eq!(state.channel_mix[0].right_pct, 0);
        assert_eq!(state.channel_mix[1].left_pct, 0);
        assert_eq!(state.channel_mix[1].right_pct, 100);

        // Test 0% (mono)
        state.apply_separation(0);
        assert_eq!(state.channel_mix[0].left_pct, 50);
        assert_eq!(state.channel_mix[0].right_pct, 50);
        assert_eq!(state.channel_mix[1].left_pct, 50);
        assert_eq!(state.channel_mix[1].right_pct, 50);

        // Test 50%
        state.apply_separation(50);
        assert_eq!(state.channel_mix[0].left_pct, 75);
        assert_eq!(state.channel_mix[0].right_pct, 25);
        assert_eq!(state.channel_mix[1].left_pct, 25);
        assert_eq!(state.channel_mix[1].right_pct, 75);
    }
}
