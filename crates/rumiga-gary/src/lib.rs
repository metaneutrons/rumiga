//! A500 OCS memory selects for the two bench populations.
//! Unmodelled I/O returns no select. This is not an open-bus value.
#![no_std]
#![forbid(unsafe_code)]

pub const BANK_BYTES: usize = 512 * 1024;
pub const ROM_BYTES: usize = BANK_BYTES / 2;

/// Byte offset relative to the selected physical bank.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Select {
    Chip(usize),
    Slow(usize),
    Rom(usize),
}

/// External address pins ignore the high byte of a logical CPU address.
#[must_use]
pub const fn decode(address: u32, overlay: bool, expanded: bool) -> Option<Select> {
    let pins = (address & 0x00ff_ffff) as usize;
    let rom = Select::Rom(pins % ROM_BYTES);
    match pins {
        0..=0x1f_ffff if overlay => Some(rom),
        0..=0x1f_ffff => Some(Select::Chip(pins % BANK_BYTES)),
        0xc0_0000..=0xc7_ffff if expanded => Some(Select::Slow(pins - 0xc0_0000)),
        0xf8_0000..=0xff_ffff => Some(rom),
        _ => None,
    }
}
