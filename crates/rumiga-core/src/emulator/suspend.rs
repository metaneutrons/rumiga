// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Move the emulated state out of the execution loop. Host handles and scratch
//! buffers stay with the suspended session and never enter a snapshot.

use super::{Emulator, MachineState, StateError, TraceSink, playfield};
use crate::replay::{InputRecorder, RecorderState};
use alloc::{boxed::Box, vec::Vec};

/// A frozen machine with its original session resources.
#[must_use = "resume the machine or retain its state before dropping it"]
pub struct SuspendedMachine {
    state: MachineState,
    trace_sink: Option<Box<dyn TraceSink + Send>>,
    guest_reg_writes: Vec<(u16, u16)>,
    copper_writes: Vec<playfield::PaletteWrite>,
}

impl Emulator {
    /// Freeze between execution calls without advancing time or copying media.
    pub fn suspend(mut self) -> SuspendedMachine {
        self.flush_trace();
        let (memory, cpu_timing) = self.memory.into_state(self.cpu_clock);
        SuspendedMachine {
            state: MachineState {
                cpu: self.cpu,
                memory,
                chipset: self.chipset.into_state(),
                events: self.events.into_state(),
                copper: self.copper,
                playfield: self.playfield,
                blitter: self.blitter.into_state(),
                floppy: self.floppy.into_state(),
                audio: {
                    self.audio.log = crate::audio::AudioLog::default();
                    self.audio.into_state()
                },
                sprites: self.sprites,
                framebuffer: self.framebuffer,
                frames_run: self.frames_run,
                input_recorder: self.input_recorder.map(InputRecorder::into_state),
                replay: self.replay.map(|(r, cursor)| (r.into_state(), cursor)),
                trace_limit: self.trace_limit,
                trace_count: self.trace_count,
                frame_ready: self.frame_ready,
                total_cycles: self.total_cycles,
                cpu_lead: self.cpu_lead,
                cpu_timing,
                first_video_scanline: self.first_video_scanline,
                early_video_scanlines: self.early_video_scanlines,
                last_video_scanline: self.last_video_scanline,
                key_events: self.key_events,
                mouse_dx: self.mouse_dx,
                mouse_dy: self.mouse_dy,
                mouse_left: self.mouse_left,
                mouse_right: self.mouse_right,
                mouse_x_counter: self.mouse_x_counter,
                mouse_y_counter: self.mouse_y_counter,
            },
            trace_sink: self.trace_sink,
            guest_reg_writes: self.guest_reg_writes,
            copper_writes: self.copper_writes,
        }
    }

    /// Restore a detached machine without a reset or attached host resources.
    ///
    /// # Errors
    /// Returns the first inconsistent subsystem.
    pub fn restore(state: MachineState) -> Result<Self, StateError> {
        SuspendedMachine::from_state(state).map(SuspendedMachine::resume)
    }
}

impl SuspendedMachine {
    /// Borrow the frozen machine without duplicating RAM or disk images.
    #[must_use]
    pub const fn state(&self) -> &MachineState {
        &self.state
    }

    /// Take an independent copy including all mounted media.
    #[must_use]
    pub fn snapshot(&self) -> MachineState {
        self.state.clone()
    }

    /// Transfer the state to the caller without copying it. Drops host resources.
    #[must_use]
    pub fn into_state(self) -> MachineState {
        self.state
    }

    /// Validate a detached state and keep it paused.
    ///
    /// # Errors
    /// Returns the first inconsistent subsystem.
    pub fn from_state(state: MachineState) -> Result<Self, StateError> {
        state.validate()?;
        Ok(Self {
            state,
            trace_sink: None,
            guest_reg_writes: Vec::new(),
            copper_writes: Vec::new(),
        })
    }

    /// Continue at the same boundary, keeping any attached trace sink.
    #[must_use]
    pub fn resume(self) -> Emulator {
        let adkcon = self.state.memory.custom_regs[usize::from(crate::custom::ADKCONR / 2)];
        Emulator {
            cpu: self.state.cpu,
            memory: self
                .state
                .memory
                .into_memory(self.state.cpu_timing.instruction_cache),
            chipset: self.state.chipset.into_device(),
            events: self.state.events.into_device(),
            copper: self.state.copper,
            playfield: self.state.playfield,
            blitter: self.state.blitter.into_device(),
            floppy: self.state.floppy.into_device(),
            audio: {
                let mut audio = self.state.audio.into_device();
                audio.restore_reloads();
                audio.restore_levels(self.state.total_cycles, adkcon);
                audio
            },
            sprites: self.state.sprites,
            framebuffer: self.state.framebuffer,
            frames_run: self.state.frames_run,
            input_recorder: self.state.input_recorder.map(RecorderState::into_device),
            replay: self
                .state
                .replay
                .map(|(r, cursor)| (r.into_device(), cursor)),
            trace_limit: self.state.trace_limit,
            trace_count: self.state.trace_count,
            frame_ready: self.state.frame_ready,
            shown_field: None,
            total_cycles: self.state.total_cycles,
            cpu_lead: self.state.cpu_lead,
            cpu_clock: self.state.cpu_timing.clock,
            first_video_scanline: self.state.first_video_scanline,
            early_video_scanlines: self.state.early_video_scanlines,
            last_video_scanline: self.state.last_video_scanline,
            key_events: self.state.key_events,
            mouse_dx: self.state.mouse_dx,
            mouse_dy: self.state.mouse_dy,
            mouse_left: self.state.mouse_left,
            mouse_right: self.state.mouse_right,
            mouse_x_counter: self.state.mouse_x_counter,
            mouse_y_counter: self.state.mouse_y_counter,
            trace_sink: self.trace_sink,
            guest_reg_writes: self.guest_reg_writes,
            copper_writes: self.copper_writes,
        }
    }
}
