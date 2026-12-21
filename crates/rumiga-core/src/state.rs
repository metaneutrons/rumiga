// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Rumiga state v1. Field order, enum variants and array dimensions are wire
//! format. Bump VERSION for incompatible changes. No host paths or handles.

use crate::emulator::Emulator;
use alloc::vec::Vec;
use core::fmt;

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
    InvalidState(&'static str),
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
            Self::InvalidState(device) => write!(out, "inconsistent {device} state"),
            Self::TooLarge => out.write_str("machine state exceeds the v1 length limit"),
        }
    }
}

impl core::error::Error for StateError {}

pub fn encode(machine: &Emulator) -> Result<Vec<u8>, StateError> {
    let mut image = Vec::new();
    image.extend_from_slice(MAGIC);
    image.extend_from_slice(&VERSION.to_le_bytes());
    image.resize(HEADER, 0);
    Emulator::serialize(machine, &mut rmp_serde::Serializer::new(&mut image))
        .map_err(|_| StateError::InvalidPayload)?;
    let len = u32::try_from(image.len() - HEADER).map_err(|_| StateError::TooLarge)?;
    image[LENGTH_OFFSET..HEADER].copy_from_slice(&len.to_le_bytes());
    image.extend_from_slice(&crc32fast::hash(&image).to_le_bytes());
    Ok(image)
}

pub fn decode(bytes: &[u8]) -> Result<Emulator, StateError> {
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
    let machine = Emulator::deserialize(&mut rmp_serde::Deserializer::new(&mut payload))
        .map_err(|_| StateError::InvalidPayload)?;
    if !payload.is_empty() {
        return Err(StateError::InvalidPayload);
    }
    Ok(machine)
}

// Serde's built-in array implementations stop at length 32.
pub mod fixed {
    use alloc::vec::Vec;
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

pub mod planes {
    use crate::{emulator::VIDEO_SCANLINE_WORD_DUMP, playfield::MAX_PLANES};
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{emulator::SuspendedMachine, memory::MemoryConfig};

    #[test]
    fn v1_stock_image_has_a_stable_wire_layout() {
        let image = Emulator::new(MemoryConfig::a500())
            .suspend()
            .to_bytes()
            .unwrap();
        let (body, crc) = image.split_last_chunk::<4>().unwrap();
        assert_eq!(&body[..10], b"RUMIGAST\x01\x00");
        assert_eq!(u32::from_le_bytes(*crc), 3_056_012_059);
    }

    #[test]
    fn a_valid_checksum_does_not_replace_device_validation() {
        let mut machine = Emulator::new(MemoryConfig::a500());
        machine.memory.chip_ram.pop();
        let malformed = encode(&machine).unwrap();
        assert!(matches!(
            SuspendedMachine::from_bytes(&malformed),
            Err(StateError::InvalidState("memory configuration"))
        ));
    }

    #[test]
    fn the_payload_must_contain_exactly_one_machine() {
        let mut image = encode(&Emulator::new(MemoryConfig::a500())).unwrap();
        image.truncate(image.len() - CRC_SIZE);
        image.push(0xc0);
        let len = u32::try_from(image.len() - HEADER).unwrap();
        image[LENGTH_OFFSET..HEADER].copy_from_slice(&len.to_le_bytes());
        image.extend_from_slice(&crc32fast::hash(&image).to_le_bytes());
        assert_eq!(decode(&image).err(), Some(StateError::InvalidPayload));
    }
}
