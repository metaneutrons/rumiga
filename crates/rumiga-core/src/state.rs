// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Owned machine data shared by both runtime profiles. No host handles,
//! scratch space or assumptions about how a host keeps the data.

use alloc::vec::Vec;
use core::fmt;
use m68k::CpuCore;
use rumiga_platform::BoundedQueue;

use crate::{
    audio::AudioSnapshot,
    blitter::BlitterSnapshot,
    chipset::ChipsetState,
    copper::CopperState,
    emulator::{self, VideoScanlineSnapshot},
    events::SchedulerState,
    floppy::FloppyState,
    memory::MemoryState,
    playfield::PlayfieldState,
    replay::{InputRecording, RecorderState, RecordingState},
    sprites::SpriteEngine,
};

// Private device latches must be accessible on detached data only. Declare
// the fields once so a new latch participates in both directions automatically.
macro_rules! device_state {
    ($snapshot:ident; $(#[$attr:meta])* pub struct $device:ident {
        $($(#[$doc:meta])* $vis:vis $field:ident: $ty:ty,)*
    }) => {
        $(#[$attr])*
        pub struct $device {
            $($(#[$doc])* $vis $field: $ty,)*
        }

        #[doc = concat!("Detached state of [`", stringify!($device), "`].")]
        #[derive(Clone, Debug)]
        #[allow(clippy::struct_excessive_bools)]
        pub struct $snapshot {
            $($(#[$doc])* pub $field: $ty,)*
        }

        impl $device {
            pub(crate) fn into_state(self) -> $snapshot {
                $snapshot { $($field: self.$field,)* }
            }
        }

        impl $snapshot {
            pub(crate) fn into_device(self) -> $device {
                $device { $($field: self.$field,)* }
            }
        }
    };
}

pub(crate) use device_state;

/// Complete emulated state at an execution boundary. Fields are editable on
/// this detached copy. [`emulator::Emulator::restore`] checks it before use.
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct MachineState {
    pub cpu: CpuCore,
    pub memory: MemoryState,
    pub chipset: ChipsetState,
    pub events: SchedulerState,
    pub copper: CopperState,
    pub playfield: PlayfieldState,
    pub blitter: BlitterSnapshot,
    pub floppy: FloppyState,
    pub audio: AudioSnapshot,
    pub sprites: SpriteEngine,
    pub framebuffer: Vec<u16>,
    pub frames_run: u64,
    pub input_recorder: Option<RecorderState>,
    pub replay: Option<(RecordingState, usize)>,
    pub trace_limit: Option<u64>,
    pub trace_count: u64,
    pub frame_ready: bool,
    pub total_cycles: u64,
    pub cpu_lead: u32,
    /// Instruction bus, cache and raster clock alignment.
    pub cpu_timing: crate::memory::CpuTiming,
    pub first_video_scanline: Option<VideoScanlineSnapshot>,
    pub early_video_scanlines: Vec<VideoScanlineSnapshot>,
    pub last_video_scanline: Option<VideoScanlineSnapshot>,
    pub key_events: BoundedQueue<(u8, bool)>,
    pub mouse_dx: i16,
    pub mouse_dy: i16,
    pub mouse_left: bool,
    pub mouse_right: bool,
    pub mouse_x_counter: u8,
    pub mouse_y_counter: u8,
}

/// A subsystem rejected its proposed state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateError(pub &'static str);

impl fmt::Display for StateError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "inconsistent {} state", self.0)
    }
}

impl core::error::Error for StateError {}

impl MachineState {
    /// Check device invariants without running the CPU or changing memory.
    ///
    /// # Errors
    /// Returns the first inconsistent subsystem.
    pub fn validate(&self) -> Result<(), StateError> {
        let cpu = &self.cpu;
        if usize::from(cpu.prefetch_count) > cpu.prefetch_queue.len()
            || usize::from(cpu.atc_030.mru) >= cpu.atc_030.entries.len()
            || cpu.atc_030.shift > 31
            || !self.cpu_timing.valid(cpu.cpu_type, &self.memory.config)
            || (cpu.cpu_type == m68k::CpuType::M68EC020
                && cpu.address_mask != crate::memory::EC020_ADDRESS_MASK)
            || !matches!(cpu.s_flag, 0 | 4)
            || !matches!(cpu.m_flag, 0 | 2)
        {
            return Err(StateError("CPU"));
        }
        let now = self
            .total_cycles
            .saturating_add(u64::from(self.cpu_lead))
            .saturating_add(crate::memory::RESET_FETCH_CLOCKS)
            .saturating_mul(2)
            .saturating_add(u64::from(self.cpu_timing.clock.phase));
        if !self.chipset.valid_ipl(now, self.memory.config.stock_020()) {
            return Err(StateError("Paula interrupt"));
        }
        self.validate_video()?;
        self.validate_input()?;
        if !self
            .memory
            .matches_configuration(self.cpu.cpu_type, &self.chipset)
        {
            return Err(StateError("memory configuration"));
        }
        if !self
            .memory
            .cia
            .valid_timing(self.memory.config.cia_period())
        {
            return Err(StateError("CIA timing"));
        }
        if !self.audio.dma.valid() {
            return Err(StateError("audio timing"));
        }
        if self.copper.irq_delay > crate::cia::PAULA_DELAY
            || self.copper.irq_mask & !0x3fff != 0
            || (self.copper.irq_mask == 0) != (self.copper.irq_delay == 0)
        {
            return Err(StateError("Copper interrupt"));
        }
        if !self
            .blitter
            .valid_state(self.memory.chip_ram.len(), self.total_cycles, self.cpu_lead)
        {
            return Err(StateError("blitter timing"));
        }
        if !self.floppy.valid_state()
            || self.floppy.ntsc()
                != (self.chipset.video_standard == crate::video::VideoStandard::Ntsc)
            || !self.memory.ide.valid_state()
        {
            return Err(StateError("disk controller"));
        }
        if !self.memory.a2065.valid_state() {
            return Err(StateError("A2065"));
        }
        Ok(())
    }

    fn validate_video(&self) -> Result<(), StateError> {
        if self.framebuffer.len() != emulator::FRAMEBUFFER_SIZE
            || !self.playfield.valid_right_edge()
            || !self.playfield.collisions.valid()
            || self.chipset.hpos > crate::chipset::HPOS_MAX + u16::from(self.chipset.long_line)
            || self.chipset.vpos
                > self
                    .chipset
                    .video_standard
                    .field_last_line(self.chipset.long_field)
            || self.early_video_scanlines.len() > emulator::EARLY_VIDEO_SCANLINE_DUMP
        {
            return Err(StateError("video"));
        }
        Ok(())
    }

    fn validate_input(&self) -> Result<(), StateError> {
        if self.key_events.capacity() != emulator::MAX_KEY_EVENTS
            || self.key_events.policy() != emulator::KEY_EVENT_OVERFLOW
        {
            return Err(StateError("keyboard queue"));
        }
        if let Some((recording, cursor)) = &self.replay
            && (*cursor > recording.events.len()
                || InputRecording::validate_events(&recording.events).is_err())
        {
            return Err(StateError("input replay"));
        }
        if let Some(recorder) = &self.input_recorder {
            InputRecording::validate_events(&recorder.events)
                .map_err(|_| StateError("input recorder"))?;
        }
        Ok(())
    }
}
