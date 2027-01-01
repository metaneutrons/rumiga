//! A500 OCS memory selects for the two bench populations.
//! Unmodelled I/O returns no select. This is not an open-bus value.
#![no_std]
#![forbid(unsafe_code)]

use rumiga_signals::{CCK, E_PERIOD, Tick};

pub const BANK_BYTES: usize = 512 * 1024;
pub const ROM_BYTES: usize = BANK_BYTES / 2;

/// Bank-relative byte offset, CIA register or custom word offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Select {
    Chip(usize),
    Slow(usize),
    Rom(usize),
    CiaA(u8),
    CiaB(u8),
    Custom(u16),
}

/// External address pins ignore the high byte of a logical CPU address.
#[must_use]
pub const fn decode(address: u32, overlay: bool, expanded: bool) -> Option<Select> {
    let pins = (address & 0x00ff_ffff) as usize;
    let rom = Select::Rom(pins % ROM_BYTES);
    let [low, high, ..] = address.to_le_bytes();
    let reg = high & 15;
    match pins {
        0xbf_d000..=0xbf_dfff => Some(Select::CiaB(reg)),
        0xbf_e000..=0xbf_efff => Some(Select::CiaA(reg)),
        0xdf_f000..=0xdf_f1ff => Some(Select::Custom(u16::from_le_bytes([low, high]) & 0x01fe)),
        0..=0x1f_ffff if overlay => Some(rom),
        0..=0x1f_ffff => Some(Select::Chip(pins % BANK_BYTES)),
        0xc0_0000..=0xc7_ffff if expanded => Some(Select::Slow(pins - 0xc0_0000)),
        0xf8_0000..=0xff_ffff => Some(rom),
        _ => None,
    }
}

// PAL OCS WinUAE 877cde8b get_cia_sync_cycles, E_CLOCK_*_N.
const SYNC: u64 = CCK;
const SETUP: u64 = 2 * CCK;
pub const CIA_RELEASE: u64 = E_PERIOD - SETUP;

#[must_use]
pub const fn cia_wait(at: Tick) -> u64 {
    (SYNC + E_PERIOD - at.0 % E_PERIOD) % E_PERIOD + SETUP
}

#[must_use]
pub const fn cia_edge(at: Tick) -> bool {
    at.0 % E_PERIOD == SYNC + SETUP
}
