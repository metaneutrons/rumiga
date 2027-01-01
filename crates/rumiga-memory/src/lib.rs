//! Big-endian word port. Callers provide an even byte address and lane strobes.
#![no_std]
#![forbid(unsafe_code)]

use rumiga_signals::Lanes;

#[must_use]
pub fn sample(bytes: &[u8], offset: usize) -> Option<u16> {
    if !offset.is_multiple_of(2) {
        return None;
    }
    let word = bytes.get(offset..)?.first_chunk::<2>()?;
    Some(u16::from_be_bytes(*word))
}

#[must_use]
pub fn strobe(bytes: &mut [u8], offset: usize, lanes: Lanes, data: u16) -> bool {
    let Some(value) = sample(bytes, offset) else {
        return false;
    };
    let mask = lanes.mask();
    let result = (value & !mask) | (data & mask);
    bytes[offset..offset + 2].copy_from_slice(&result.to_be_bytes());
    true
}
