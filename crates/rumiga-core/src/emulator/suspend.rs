// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Ownership is the pause barrier. There is no second execution flag to poll.

use super::Emulator;

#[cfg(feature = "std")]
pub use crate::state::{MAX_STATE_BYTES, StateError};

/// A stopped machine. Only `resume` can return a runnable emulator.
///
/// `suspend` and `resume` also work in the portable profile. Persistence
/// requires `std`. External host resources are never part of a state image.
#[must_use = "resume the machine or save it before dropping it"]
pub struct SuspendedMachine(Emulator);

impl Emulator {
    /// Freeze between calls to the execution API, without advancing guest time.
    /// Flushes a trace sink and retains it for in-memory resume.
    pub fn suspend(mut self) -> SuspendedMachine {
        self.flush_trace();
        SuspendedMachine(self)
    }
}

impl SuspendedMachine {
    /// Continue at the exact boundary where execution stopped, without a reset.
    #[must_use]
    pub fn resume(self) -> Emulator {
        self.0
    }

    /// Encode a self-contained snapshot, including private ROM and media bytes.
    /// The machine stays suspended even if encoding fails.
    ///
    /// # Errors
    /// Fails for inconsistent machine state or images outside the format limits.
    #[cfg(feature = "std")]
    pub fn to_bytes(&self) -> Result<alloc::vec::Vec<u8>, StateError> {
        self.0.validate_state()?;
        crate::state::encode(&self.0)
    }

    /// Rebuild a stopped machine from a trusted local snapshot.
    ///
    /// A checksum detects accidental damage. It does not authenticate the file.
    /// Reattach host transports such as a trace sink after resuming.
    ///
    /// # Errors
    /// Rejects unsupported versions, damaged data and inconsistent machine state.
    #[cfg(feature = "std")]
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, StateError> {
        let machine = crate::state::decode(bytes)?;
        machine.validate_state()?;
        Ok(Self(machine))
    }
}

#[cfg(feature = "std")]
impl Emulator {
    fn validate_state(&self) -> Result<(), StateError> {
        self.validate_video()?;
        self.validate_input()?;
        if !self
            .memory
            .matches_configuration(self.cpu.cpu_type, self.video_standard())
        {
            return Err(StateError::InvalidState("memory configuration"));
        }
        if !self.floppy.valid_state() || !self.memory.ide.borrow().valid_state() {
            return Err(StateError::InvalidState("disk controller"));
        }
        if !self.memory.a2065.borrow().valid_state() {
            return Err(StateError::InvalidState("A2065"));
        }
        Ok(())
    }

    fn validate_video(&self) -> Result<(), StateError> {
        if self.framebuffer.len() != super::FRAMEBUFFER_SIZE
            || self.chipset.hpos > crate::chipset::HPOS_MAX
            || self.chipset.vpos > self.video_standard().last_line()
            || self.early_video_scanlines.len() > super::EARLY_VIDEO_SCANLINE_DUMP
        {
            return Err(StateError::InvalidState("video"));
        }
        Ok(())
    }

    fn validate_input(&self) -> Result<(), StateError> {
        use crate::replay::InputRecording;
        if let Some((recording, cursor)) = &self.replay {
            if *cursor > recording.len()
                || InputRecording::validate_order(recording.events()).is_err()
            {
                return Err(StateError::InvalidState("input replay"));
            }
        }
        if let Some(recorder) = &self.input_recorder {
            InputRecording::validate_order(recorder.events())
                .map_err(|_| StateError::InvalidState("input recorder"))?;
        }
        Ok(())
    }
}

/// Queue policy and capacity are machine constants. Only the variable state
/// belongs in the image. Restore the original preallocation as well.
#[cfg(feature = "std")]
pub(super) mod keyboard {
    use super::super::{KEY_EVENT_OVERFLOW, MAX_KEY_EVENTS};
    use rumiga_platform::BoundedQueue;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    type Keyboard = BoundedQueue<(u8, bool)>;

    pub fn serialize<S: Serializer>(keys: &Keyboard, out: S) -> Result<S::Ok, S::Error> {
        let pending: alloc::vec::Vec<_> = keys.iter().copied().collect();
        (pending, keys.high_water(), keys.dropped()).serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Keyboard, D::Error> {
        let (items, high_water, dropped) = Deserialize::deserialize(input)?;
        Keyboard::from_snapshot(
            MAX_KEY_EVENTS,
            KEY_EVENT_OVERFLOW,
            items,
            high_water,
            dropped,
        )
        .ok_or_else(|| D::Error::custom("inconsistent keyboard queue"))
    }
}
