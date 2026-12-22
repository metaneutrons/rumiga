// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Serde remote derives work on a single value. Adapt their use inside
//! collections without cloning the underlying records or mounted images.

#![allow(
    clippy::ref_option,
    reason = "Serde passes fields by reference, including Option fields"
)]

use super::devices::DriveStateV1;
use super::{
    AudioChannel, AudioChannelV1, ChannelMix, ChannelMixV1, Deserialize, EventSlot, EventSlotV1,
    RecordedInput, RecordedInputV1, RecorderState, RecorderStateV1, RecordingState,
    RecordingStateV1, Serialize, SpriteState, SpriteStateV1, VideoScanlineSnapshot,
    VideoScanlineSnapshotV1,
};
use rumiga_core::floppy::DriveState;
use serde::{Deserializer, Serializer};

macro_rules! element {
    ($ty:ty, $wire:literal) => {
        #[derive(Serialize)]
        struct Borrowed<'a>(#[serde(with = $wire)] &'a $ty);
        #[derive(Deserialize)]
        struct Owned(#[serde(with = $wire)] $ty);
    };
}

macro_rules! array {
    ($module:ident, $ty:ty, $wire:literal, $len:literal) => {
        pub mod $module {
            use super::*;
            element!($ty, $wire);

            pub fn serialize<S: Serializer>(
                values: &[$ty; $len],
                out: S,
            ) -> Result<S::Ok, S::Error> {
                values.each_ref().map(Borrowed).serialize(out)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(
                input: D,
            ) -> Result<[$ty; $len], D::Error> {
                Ok(<[Owned; $len]>::deserialize(input)?.map(|v| v.0))
            }
        }
    };
}

array!(slots, EventSlot, "EventSlotV1", 7);
array!(sprites, SpriteState, "SpriteStateV1", 8);
array!(channels, AudioChannel, "AudioChannelV1", 4);
array!(channel_mix, ChannelMix, "ChannelMixV1", 4);
array!(drives, DriveState, "DriveStateV1", 4);

macro_rules! sequence {
    ($module:ident, $ty:ty, $wire:literal) => {
        pub mod $module {
            use super::*;
            element!($ty, $wire);

            pub fn serialize<S: Serializer>(values: &[$ty], out: S) -> Result<S::Ok, S::Error> {
                out.collect_seq(values.iter().map(Borrowed))
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<$ty>, D::Error> {
                Ok(Vec::<Owned>::deserialize(input)?
                    .into_iter()
                    .map(|v| v.0)
                    .collect())
            }
        }
    };
}

sequence!(events, RecordedInput, "RecordedInputV1");
sequence!(lines, VideoScanlineSnapshot, "VideoScanlineSnapshotV1");

macro_rules! optional {
    ($module:ident, $ty:ty, $wire:literal) => {
        pub mod $module {
            use super::*;
            element!($ty, $wire);

            pub fn serialize<S: Serializer>(
                value: &Option<$ty>,
                out: S,
            ) -> Result<S::Ok, S::Error> {
                value.as_ref().map(Borrowed).serialize(out)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(
                input: D,
            ) -> Result<Option<$ty>, D::Error> {
                Ok(Option::<Owned>::deserialize(input)?.map(|v| v.0))
            }
        }
    };
}

optional!(line, VideoScanlineSnapshot, "VideoScanlineSnapshotV1");
optional!(input_recorder, RecorderState, "RecorderStateV1");

pub mod replay {
    use super::{
        Deserialize, Deserializer, RecordingState, RecordingStateV1, Serialize, Serializer,
    };
    element!(RecordingState, "RecordingStateV1");

    pub fn serialize<S: Serializer>(
        value: &Option<(RecordingState, usize)>,
        out: S,
    ) -> Result<S::Ok, S::Error> {
        value
            .as_ref()
            .map(|(r, cursor)| (Borrowed(r), cursor))
            .serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        input: D,
    ) -> Result<Option<(RecordingState, usize)>, D::Error> {
        Ok(Option::<(Owned, usize)>::deserialize(input)?.map(|(r, cursor)| (r.0, cursor)))
    }
}
