// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Sound output through the default device of the host.
//!
//! The device keeps its own sample rate, since requesting another one can
//! change it for every program on the host. The emulator and the device run
//! from different clocks, so the resampler also follows the queue level.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, Device, Error, ErrorKind, FromSample, SampleFormat, SizedSample, Stream,
    StreamConfig,
};
use rumiga_platform::{AudioCapabilities, AudioOutput, PlatformError, SamplesQueued};

/// Queued frames to aim for, 50 ms at 44.1 kHz.
const TARGET: usize = 2_205;
const CAPACITY: usize = 3 * TARGET;
/// Largest change of the playback speed, below a tenth of a semitone.
const MAX_CORRECTION: f64 = 0.005;
/// Weight of the current queue level per device callback.
const SMOOTHING: f64 = 0.05;
/// Fade length around a gap, in device frames.
const FADE: f32 = 256.0;

/// Sound queue and resampler shared with the device callback.
struct Playback {
    queue: VecDeque<[i16; 2]>,
    /// The last four source frames. Output lies between the middle two.
    window: [[f32; 2]; 4],
    position: f64,
    nominal_step: f64,
    step: f64,
    level: f64,
    playing: bool,
    gain: f32,
    gaps: u64,
}

impl Playback {
    fn new(source_hz: u32, device_hz: u32) -> Self {
        let step = f64::from(source_hz) / f64::from(device_hz);
        Self {
            queue: VecDeque::with_capacity(CAPACITY),
            window: [[0.0; 2]; 4],
            position: 0.0,
            nominal_step: step,
            step,
            level: 0.0,
            playing: false,
            gain: 0.0,
            gaps: 0,
        }
    }

    fn push(&mut self, left: &[i16], right: &[i16]) -> SamplesQueued {
        let accepted = left.len().min(CAPACITY - self.queue.len());
        self.queue
            .extend(left.iter().zip(right).take(accepted).map(|(&l, &r)| [l, r]));
        SamplesQueued {
            accepted,
            rejected: left.len() - accepted,
        }
    }

    /// Adjust the speed to the queue level once per device callback.
    #[allow(
        clippy::cast_precision_loss,
        reason = "the queue holds a few thousand frames"
    )]
    fn follow_level(&mut self) {
        let target = TARGET as f64;
        let fill = self.queue.len() as f64;
        if !self.playing {
            if self.queue.len() < TARGET {
                return;
            }
            self.playing = true;
            self.level = target;
        }
        self.level += (fill - self.level) * SMOOTHING;
        let error = ((self.level - target) / target).clamp(-1.0, 1.0);
        self.step = self.nominal_step * (1.0 + error * MAX_CORRECTION);
    }

    /// The next device frame, from -1 to 1.
    fn next_frame(&mut self) -> [f32; 2] {
        if self.playing {
            self.position += self.step;
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "one step covers at most a few source frames"
            )]
            let due = self.position as usize;
            self.position = self.position.fract();
            for _ in 0..due {
                let Some(frame) = self.queue.pop_front() else {
                    self.playing = false;
                    self.gaps += 1;
                    break;
                };
                self.window.rotate_left(1);
                self.window[3] = frame.map(|value| f32::from(value) / 32_768.0);
            }
        }
        let change = if self.playing { 1.0 } else { -1.0 } / FADE;
        self.gain = (self.gain + change).clamp(0.0, 1.0);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "the position lies between zero and one"
        )]
        let position = self.position as f32;
        std::array::from_fn(|side| {
            let points = self.window.map(|frame| frame[side]);
            hermite(points, position).clamp(-1.0, 1.0) * self.gain
        })
    }
}

/// Catmull-Rom interpolation between the middle two points.
fn hermite([before, from, to, after]: [f32; 4], position: f32) -> f32 {
    let slope = (to - before) / 2.0;
    let square = before + to * 2.0 - from * 2.5 - after / 2.0;
    let cube = (after - before) / 2.0 + (from - to) * 1.5;
    ((cube * position + square) * position + slope) * position + from
}

/// Write one stereo frame to a device frame. Mono devices get the mean, and
/// channels beyond the first two stay silent.
fn write_frame<T: SizedSample + FromSample<f32>>(out: &mut [T], [left, right]: [f32; 2]) {
    if let [mono] = out {
        *mono = T::from_sample(f32::midpoint(left, right));
        return;
    }
    for (i, sample) in out.iter_mut().enumerate() {
        *sample = T::from_sample(match i {
            0 => left,
            1 => right,
            _ => 0.0,
        });
    }
}

/// Sound output on the default device.
pub struct DesktopAudio {
    playback: Arc<Mutex<Playback>>,
    lost: Arc<AtomicBool>,
    source_hz: u32,
    // Dropping the stream stops the callback.
    _stream: Stream,
}

impl DesktopAudio {
    /// Start playback of sound rendered at `source_hz`. It stays silent until
    /// the queue holds 50 ms.
    ///
    /// # Errors
    /// Returns a description if there is no usable output device.
    pub fn open(source_hz: u32) -> Result<Self, String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no output device")?;
        let supported = device
            .default_output_config()
            .map_err(|error| error.to_string())?;
        let config = StreamConfig {
            channels: supported.channels(),
            sample_rate: supported.sample_rate(),
            buffer_size: BufferSize::Default,
        };
        let playback = Arc::new(Mutex::new(Playback::new(source_hz, config.sample_rate)));
        let lost = Arc::new(AtomicBool::new(false));
        let build = match supported.sample_format() {
            SampleFormat::F32 => build_stream::<f32>,
            SampleFormat::I32 => build_stream::<i32>,
            SampleFormat::I16 => build_stream::<i16>,
            SampleFormat::U16 => build_stream::<u16>,
            format => return Err(format!("unsupported sample format {format}")),
        };
        let stream = build(&device, config, &playback, &lost)
            .and_then(|stream| stream.play().map(|()| stream))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            playback,
            lost,
            source_hz,
            _stream: stream,
        })
    }

    /// What the shell may queue.
    #[must_use]
    pub const fn capabilities(&self) -> AudioCapabilities {
        AudioCapabilities {
            sample_rate_hz: self.source_hz,
            channels: 2,
            max_queued_frames: CAPACITY,
        }
    }

    /// How often the queue ran empty. Every pause of the machine counts once.
    #[must_use]
    pub fn gaps(&self) -> u64 {
        self.playback
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .gaps
    }
}

fn build_stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    playback: &Arc<Mutex<Playback>>,
    lost: &Arc<AtomicBool>,
) -> Result<Stream, Error> {
    let playback = Arc::clone(playback);
    let lost = Arc::clone(lost);
    let channels = usize::from(config.channels);
    device.build_output_stream(
        config,
        move |out: &mut [T], _| {
            let mut playback = playback.lock().unwrap_or_else(PoisonError::into_inner);
            playback.follow_level();
            for frame in out.chunks_mut(channels) {
                write_frame(frame, playback.next_frame());
            }
        },
        move |error| {
            // The stream keeps running after these.
            if !matches!(
                error.kind(),
                ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied | ErrorKind::Xrun
            ) {
                lost.store(true, Ordering::Relaxed);
            }
        },
        None,
    )
}

impl AudioOutput for DesktopAudio {
    fn queue_samples(
        &mut self,
        left: &[i16],
        right: &[i16],
    ) -> Result<SamplesQueued, PlatformError> {
        if left.len() != right.len() {
            return Err(PlatformError::InvalidArgument);
        }
        if self.lost.load(Ordering::Relaxed) {
            return Err(PlatformError::Io);
        }
        Ok(self
            .playback
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(left, right))
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    reason = "test signals are small and silence is exact"
)]
mod tests {
    use super::*;

    // One PAL field of sound at 44.1 kHz, rounded.
    const FIELD: u32 = 883;

    fn callback(playback: &mut Playback, frames: usize) -> Vec<[f32; 2]> {
        playback.follow_level();
        (0..frames).map(|_| playback.next_frame()).collect()
    }

    #[test]
    fn a_full_queue_reports_the_rest_as_rejected() {
        let mut playback = Playback::new(44_100, 48_000);
        let sound = [1; CAPACITY - 10];
        assert_eq!(
            playback.push(&sound, &sound),
            SamplesQueued::all(CAPACITY - 10)
        );
        let queued = playback.push(&[1; 30], &[1; 30]);
        assert_eq!((queued.accepted, queued.rejected), (10, 20));
    }

    #[test]
    fn playback_waits_for_the_target_and_fades_around_a_gap() {
        let mut playback = Playback::new(44_100, 44_100);
        let sound = [16_384; TARGET];
        playback.push(&sound[1..], &sound[1..]);
        assert!(callback(&mut playback, 100).iter().all(|f| *f == [0.0; 2]));
        playback.push(&sound[..1], &sound[..1]);
        let out = callback(&mut playback, TARGET + 1_000);
        assert_eq!(playback.gaps, 1);
        assert_eq!(out[1_000], [0.5; 2]);
        assert_eq!(out[TARGET + 999], [0.0; 2]);
        for pair in out.windows(2) {
            assert!((pair[1][0] - pair[0][0]).abs() < 0.01);
        }
    }

    // The device clock is 0.2 % off and callbacks do not line up with fields.
    // The level settles within about ten seconds, so one minute is enough.
    #[test]
    fn the_speed_follows_a_device_with_another_clock() {
        for actual_hz in [48_096, 47_904] {
            let mut playback = Playback::new(44_100, 48_000);
            let field = [1_000; FIELD as usize];
            let mut due = 0;
            for _ in 0..3_000 {
                assert_eq!(playback.push(&field, &field).rejected, 0);
                due += FIELD * actual_hz;
                while due >= 512 * 44_100 {
                    due -= 512 * 44_100;
                    callback(&mut playback, 512);
                }
            }
            assert_eq!(playback.gaps, 0, "{actual_hz}");
            let offset = (playback.level - TARGET as f64).abs();
            assert!(offset < TARGET as f64 / 2.0, "{actual_hz} {offset}");
        }
    }

    #[test]
    fn a_tone_keeps_its_shape_at_another_rate() {
        let mut playback = Playback::new(44_100, 48_000);
        let tone: Vec<i16> = (0..CAPACITY)
            .map(|i| ((i as f32 * 0.142_476).sin() * 16_000.0) as i16)
            .collect();
        playback.push(&tone, &tone);
        // Freeze the speed. A 1 kHz tone then has 48 frames per period.
        playback.playing = true;
        let out: Vec<_> = (0..4_800).map(|_| playback.next_frame()[0]).collect();
        for i in 1_000..4_700 {
            assert!((out[i] - out[i + 48]).abs() < 0.002, "{i}");
        }
        let peak = out[1_000..].iter().copied().fold(0.0, f32::max);
        assert!((peak - 0.488).abs() < 0.002, "{peak}");
    }

    #[test]
    fn device_frames_with_other_channel_counts() {
        let mut mono = [0.0_f32];
        write_frame(&mut mono, [0.5, -0.25]);
        assert_eq!(mono, [0.125]);
        let mut surround = [1.0_f32; 4];
        write_frame(&mut surround, [0.5, -0.25]);
        assert_eq!(surround, [0.5, -0.25, 0.0, 0.0]);
        let mut integer = [0_i16; 2];
        write_frame(&mut integer, [0.5, -0.5]);
        assert_eq!(integer, [16_384, -16_384]);
    }
}
