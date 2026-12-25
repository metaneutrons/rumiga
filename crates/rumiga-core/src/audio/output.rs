// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Turns the level changes of the Paula channels into PCM.
//!
//! The chip side only records when a DAC level changes. Rendering a finished
//! frame afterwards keeps host sample rates and filters out of the machine.

use super::{AudioState, NUM_CHANNELS, OUTPUT_SAMPLE_RATE};
use alloc::vec::Vec;

/// The converter input of one channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AudioLevel {
    /// Sample on the converter, zero while the channel modulates another one.
    pub sample: i8,
    /// `AUDxVOL`, limited to 64.
    pub volume: u8,
    /// Volume in effect. Paula latches it when the period counter reloads.
    pub output_volume: u8,
}

/// A level change of one channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioEdge {
    /// Base clocks since power-on, two per colour clock.
    pub clock: u64,
    /// Paula channel, 0 to 3.
    pub channel: u8,
    /// Level from this clock on.
    pub level: AudioLevel,
}

/// Level changes since the start of the frame. Not part of a snapshot.
#[derive(Clone, Debug, Default)]
pub struct AudioLog {
    /// Changes in chronological order.
    pub edges: Vec<AudioEdge>,
    /// Base clock of the current device access.
    pub(crate) now: u64,
    start: u64,
    base: [AudioLevel; NUM_CHANNELS],
    last: [AudioLevel; NUM_CHANNELS],
    sums: [i64; 2],
    stages: [[f32; 5]; 2],
}

// One-pole coefficients at 44.1 kHz from WinUAE 07491870 audio.cpp
// rc_calculate_a0: 6.2 kHz and 20 kHz on the A500, 7 kHz for the LED filter.
const FIXED_LOW: f32 = 0.486_034_84;
const FIXED_HIGH: f32 = 0.931_495_55;
const LED: f32 = 0.521_334_6;

impl AudioState {
    /// Record every channel whose converter input differs from the last call.
    pub(crate) fn note_levels(&mut self, adkcon: u16) {
        let muted = adkcon | adkcon >> 4;
        for (i, ch) in self.channels.iter().enumerate() {
            let level = AudioLevel {
                sample: if muted & (1 << i) == 0 {
                    ch.sample_byte
                } else {
                    0
                },
                volume: ch.volume.to_be_bytes()[1],
                output_volume: self.dma.output_volume[i],
            };
            if level != self.log.last[i] {
                self.log.last[i] = level;
                self.log.edges.push(AudioEdge {
                    clock: self.log.now,
                    channel: u8::try_from(i).expect("audio channel"),
                    level,
                });
            }
        }
    }

    /// Drop the changes of the previous frame. An instruction can run past
    /// the end of a frame, so later changes stay.
    pub(crate) fn begin_frame(&mut self, clock: u64) {
        let log = &mut self.log;
        let past = log.edges.partition_point(|edge| edge.clock < clock);
        for edge in log.edges.drain(..past) {
            log.base[usize::from(edge.channel)] = edge.level;
        }
        log.start = clock;
    }

    /// Continue from the held levels after a snapshot, which has no log.
    pub(crate) fn restore_levels(&mut self, clock: u64, adkcon: u16) {
        self.log = AudioLog {
            now: clock,
            start: clock,
            ..AudioLog::default()
        };
        self.note_levels(adkcon);
    }

    /// Append the stereo samples from the start of the frame up to `end`.
    ///
    /// Each sample is the mean over its duration. `clock_hz` is the colour
    /// clock. `fixed_filter` selects the additional low-pass of the A500.
    pub(crate) fn render(
        &mut self,
        end: u64,
        clock_hz: u32,
        fixed_filter: bool,
        out: &mut Vec<[i16; 2]>,
    ) {
        let edges = core::mem::take(&mut self.log.edges);
        let mut levels = self.log.base;
        let mut from = self.log.start;
        for edge in edges.iter().take_while(|edge| edge.clock < end) {
            self.hold(
                &levels,
                edge.clock.saturating_sub(from),
                clock_hz,
                fixed_filter,
                out,
            );
            from = from.max(edge.clock);
            levels[usize::from(edge.channel)] = edge.level;
        }
        self.hold(
            &levels,
            end.saturating_sub(from),
            clock_hz,
            fixed_filter,
            out,
        );
        // A second call continues here instead of repeating the frame.
        self.log.edges = edges;
        self.begin_frame(end.max(self.log.start));
    }

    fn hold(
        &mut self,
        levels: &[AudioLevel; NUM_CHANNELS],
        clocks: u64,
        clock_hz: u32,
        fixed_filter: bool,
        out: &mut Vec<[i16; 2]>,
    ) {
        let mut sides = [0i64; 2];
        for (level, mix) in levels.iter().zip(&self.channel_mix) {
            let value = i64::from(level.sample) * i64::from(level.output_volume);
            sides[0] += value * i64::from(mix.left_pct);
            sides[1] += value * i64::from(mix.right_pct);
        }
        // One base clock is worth OUTPUT_SAMPLE_RATE units, one sample
        // a whole second of base clocks.
        let whole = clock_hz * 2;
        let mut units = clocks * u64::from(OUTPUT_SAMPLE_RATE);
        while units != 0 {
            let step = u64::from(whole - self.frac_accum.min(whole - 1)).min(units);
            units -= step;
            self.frac_accum += u32::try_from(step).expect("at most one sample");
            for (sum, side) in self.log.sums.iter_mut().zip(sides) {
                *sum += side * i64::try_from(step).expect("at most one sample");
            }
            if self.frac_accum >= whole {
                self.frac_accum = 0;
                let sums = core::mem::take(&mut self.log.sums);
                // Two channels at full volume span the 16-bit range.
                let scale = i64::from(whole) * 100;
                out.push(self.filter(
                    sums.map(|sum| (sum * 2) as f32 / scale as f32),
                    fixed_filter,
                ));
            }
        }
    }

    // WinUAE 07491870 audio.cpp filter. The LED filter follows the fixed one.
    #[allow(clippy::cast_possible_truncation)]
    fn filter(&mut self, input: [f32; 2], fixed: bool) -> [i16; 2] {
        if !self.filter_initialized {
            self.log.stages = [[self.filter_state_l; 5], [self.filter_state_r; 5]];
            self.filter_initialized = true;
        }
        let mut output = [0.0; 2];
        for ((value, stages), result) in
            input.into_iter().zip(&mut self.log.stages).zip(&mut output)
        {
            let pole = |state: &mut f32, input: f32, gain: f32| {
                *state += gain * (input - *state);
                *state
            };
            let [low, high, led @ ..] = stages;
            let filtered = pole(high, pole(low, value, FIXED_LOW), FIXED_HIGH);
            let plain = if fixed { filtered } else { value };
            let soft = led
                .iter_mut()
                .fold(plain, |input, state| pole(state, input, LED));
            *result = if self.filter_active { soft } else { plain };
        }
        [self.filter_state_l, self.filter_state_r] = output;
        output.map(|value| value.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCK: u32 = 3_546_895;

    fn level(audio: &mut AudioState, clock: u64, channel: usize, sample: i8, volume: u8) {
        audio.log.now = clock;
        audio.channels[channel].sample_byte = sample;
        audio.dma.output_volume[channel] = volume;
        audio.note_levels(0);
    }

    fn frame(audio: &mut AudioState, end: u64, fixed: bool) -> Vec<[i16; 2]> {
        let mut out = Vec::new();
        audio.render(end, CLOCK, fixed, &mut out);
        out
    }

    #[test]
    fn one_second_holds_the_level_on_the_right_side() {
        let mut audio = AudioState::new();
        level(&mut audio, 0, 0, 127, 64);
        level(&mut audio, 0, 3, 127, 64);
        level(&mut audio, 0, 1, -128, 32);
        let out = frame(&mut audio, u64::from(CLOCK) * 2, false);
        assert_eq!(out.len(), 44_100);
        assert!(out.iter().all(|&pair| pair == [32_512, -8_192]));
    }

    #[test]
    fn a_sample_is_the_mean_over_its_duration() {
        let mut audio = AudioState::new();
        // 160.86 base clocks per sample. Half of the first one is loud.
        level(&mut audio, 0, 0, 64, 64);
        level(&mut audio, 80, 0, 0, 64);
        let out = frame(&mut audio, 1_000, false);
        assert_eq!(out.len(), 6);
        assert_eq!(out[0], [4_074, 0]);
        assert_eq!(out[1], [0, 0]);
    }

    #[test]
    fn frames_join_without_a_gap_or_a_repeat() {
        let mut whole = AudioState::new();
        let mut parts = AudioState::new();
        for audio in [&mut whole, &mut parts] {
            for i in 0..200u8 {
                level(audio, u64::from(i) * 37, 2, i.cast_signed(), 64);
            }
        }
        let expected = frame(&mut whole, 7_400, true);
        let mut out = frame(&mut parts, 3_001, true);
        parts.begin_frame(3_001);
        assert_eq!(frame(&mut parts, 3_001, true).len(), 0);
        out.extend(frame(&mut parts, 7_400, true));
        assert_eq!(out, expected);
    }

    #[test]
    fn an_unrendered_frame_is_dropped_but_its_level_stays() {
        let mut audio = AudioState::new();
        level(&mut audio, 10, 0, 64, 64);
        audio.begin_frame(1_000_000);
        assert_eq!(audio.log.edges, []);
        let out = frame(&mut audio, 1_000_400, false);
        assert_eq!(out, [[8_192, 0]; 2]);
    }

    #[test]
    fn the_led_filter_removes_high_tones() {
        let peak = |led| {
            let mut audio = AudioState::new();
            audio.filter_active = led;
            for i in 0..2_000 {
                let sample = if i % 2 == 0 { 100 } else { -100 };
                level(&mut audio, i * 355, 0, sample, 64);
            }
            let out = frame(&mut audio, 710_000, true);
            out[1_000..].iter().map(|pair| pair[0]).max().unwrap()
        };
        assert!(
            peak(true) * 3 < peak(false),
            "{} {}",
            peak(true),
            peak(false)
        );
    }
}
