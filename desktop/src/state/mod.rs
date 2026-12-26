// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Rumiga state v1. Field order, enum variants and array dimensions are wire
//! format. During development they change without a new VERSION, and older
//! images are rejected. No host paths or handles.

mod v1;
use core::fmt;
use rumiga_core::emulator::{MachineState, SuspendedMachine};

const MAGIC: &[u8; 8] = b"RUMIGAST";
const VERSION: u16 = 1;
const LENGTH_OFFSET: usize = MAGIC.len() + size_of::<u16>();
const HEADER: usize = LENGTH_OFFSET + size_of::<u32>();
const CRC_SIZE: usize = size_of::<u32>();

/// Largest possible v1 file, including the header and checksum.
pub const MAX_STATE_BYTES: u64 = u32::MAX as u64 + (HEADER + CRC_SIZE) as u64;

/// Failure to save or load a complete machine.
#[derive(Debug, PartialEq, Eq)]
pub enum StateError {
    /// The file does not start with the Rumiga state signature.
    InvalidHeader,
    /// This build cannot read the supplied version.
    UnsupportedVersion(u16),
    /// The image is truncated, overlong or has a bad checksum.
    Damaged,
    /// The binary payload could not be encoded or decoded.
    InvalidPayload,
    /// The named subsystem has inconsistent state.
    InvalidState(rumiga_core::state::StateError),
    /// The payload exceeds the 32-bit length field.
    TooLarge,
}

impl fmt::Display for StateError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHeader => out.write_str("missing Rumiga state signature"),
            Self::UnsupportedVersion(version) => write!(out, "unsupported state version {version}"),
            Self::Damaged => out.write_str("state length or checksum mismatch"),
            Self::InvalidPayload => out.write_str("invalid machine state payload"),
            Self::InvalidState(error) => error.fmt(out),
            Self::TooLarge => out.write_str("machine state exceeds the v1 length limit"),
        }
    }
}

impl core::error::Error for StateError {}

/// Encode a complete machine in desktop v1 format.
///
/// # Errors
/// Returns an error for inconsistent state or an unsupported payload size.
pub fn encode_state(machine: &MachineState) -> Result<Vec<u8>, StateError> {
    machine.validate().map_err(StateError::InvalidState)?;
    encode(machine)
}

fn encode(machine: &MachineState) -> Result<Vec<u8>, StateError> {
    let mut image = Vec::new();
    image.extend_from_slice(MAGIC);
    image.extend_from_slice(&VERSION.to_le_bytes());
    image.resize(HEADER, 0);
    v1::MachineStateV1::serialize(machine, &mut rmp_serde::Serializer::new(&mut image))
        .map_err(|_| StateError::InvalidPayload)?;
    let len = u32::try_from(image.len() - HEADER).map_err(|_| StateError::TooLarge)?;
    image[LENGTH_OFFSET..HEADER].copy_from_slice(&len.to_le_bytes());
    image.extend_from_slice(&crc32fast::hash(&image).to_le_bytes());
    Ok(image)
}

/// Decode a trusted local desktop image and validate it in the core.
///
/// # Errors
/// Rejects an unknown format, damaged payload or inconsistent device state.
pub fn decode_state(bytes: &[u8]) -> Result<SuspendedMachine, StateError> {
    SuspendedMachine::from_state(decode(bytes)?).map_err(StateError::InvalidState)
}

fn decode(bytes: &[u8]) -> Result<MachineState, StateError> {
    let body = bytes.strip_prefix(MAGIC).ok_or(StateError::InvalidHeader)?;
    let (version, rest) = body.split_first_chunk::<2>().ok_or(StateError::Damaged)?;
    let version = u16::from_le_bytes(*version);
    if version != VERSION {
        return Err(StateError::UnsupportedVersion(version));
    }
    let (len, rest) = rest.split_first_chunk::<4>().ok_or(StateError::Damaged)?;
    let (mut payload, crc) = rest
        .split_last_chunk::<CRC_SIZE>()
        .ok_or(StateError::Damaged)?;
    if payload.len() != u32::from_le_bytes(*len) as usize
        || crc32fast::hash(&bytes[..bytes.len() - CRC_SIZE]) != u32::from_le_bytes(*crc)
    {
        return Err(StateError::Damaged);
    }
    let machine = v1::MachineStateV1::deserialize(&mut rmp_serde::Deserializer::new(&mut payload))
        .map_err(|_| StateError::InvalidPayload)?;
    if !payload.is_empty() {
        return Err(StateError::InvalidPayload);
    }
    Ok(machine)
}

// Serde's built-in array implementations stop at length 32.
mod fixed {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    pub fn serialize<S: Serializer, T: Serialize, const N: usize>(
        items: &[T; N],
        out: S,
    ) -> Result<S::Ok, S::Error> {
        items.as_slice().serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>, const N: usize>(
        input: D,
    ) -> Result<[T; N], D::Error> {
        Vec::<T>::deserialize(input)?
            .try_into()
            .map_err(|_| D::Error::custom("wrong array length"))
    }
}

mod planes {
    const VIDEO_SCANLINE_WORD_DUMP: usize = 48;
    const MAX_PLANES: usize = 8;
    use serde::{Deserializer, Serialize, Serializer};

    type Words = [[u16; VIDEO_SCANLINE_WORD_DUMP]; MAX_PLANES];

    pub fn serialize<S: Serializer>(words: &Words, out: S) -> Result<S::Ok, S::Error> {
        words.as_flattened().serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Words, D::Error> {
        let flat: [u16; VIDEO_SCANLINE_WORD_DUMP * MAX_PLANES] = super::fixed::deserialize(input)?;
        let mut words = [[0; VIDEO_SCANLINE_WORD_DUMP]; MAX_PLANES];
        words.as_flattened_mut().copy_from_slice(&flat);
        Ok(words)
    }
}

mod keyboard {
    use rumiga_core::emulator::{KEY_EVENT_OVERFLOW, MAX_KEY_EVENTS};
    use rumiga_platform::BoundedQueue;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    type Keyboard = BoundedQueue<(u8, bool)>;

    pub fn serialize<S: Serializer>(keys: &Keyboard, out: S) -> Result<S::Ok, S::Error> {
        let pending: Vec<_> = keys.iter().copied().collect();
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

#[cfg(test)]
mod tests;
