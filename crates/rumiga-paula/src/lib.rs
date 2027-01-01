//! Paula interrupt logic and disk receive FIFO. No board address decode.
#![no_std]
#![forbid(unsafe_code)]
mod disk;
mod pot;
pub use disk::WritePulse;
use rumiga_signals::{LineStrobe, TICKS_PER_CCK};

pub const PORTS: u16 = 1 << 3;
pub const EXTER: u16 = 1 << 13;
const MASTER: u16 = 1 << 14;

const fn set_clear(old: u16, command: u16) -> u16 {
    if command & 0x8000 != 0 {
        old | (command & 0x7fff)
    } else {
        old & !command
    }
}

// At most one custom strobe per master tick. External inputs may change
// on that same edge. An asserted physical source wins a simultaneous clear.
#[derive(Clone, Copy, Default)]
struct Change {
    external: u16,
    enable: u16,
    request: u16,
}

#[derive(Clone, Copy, Default)]
pub struct Paula {
    enable: u16,
    request: u16,
    pin_enable: u16,
    pin_request: u16,
    external: u16,
    vertical: bool,
    blit_delay: u8,
    changes: [Change; TICKS_PER_CCK as usize],
    slot: usize,
    fifo: [u16; 3],
    used: u8,
    serial: disk::Serial,
    pots: pot::Pots,
    serper: u16,
    period: [u16; 4],
    volume: [u8; 4],
}

impl Paula {
    /// `AUDxPER` is writable even with DMA disabled. No sample transfer
    /// starts on a period write. See `WinUAE` 877cde8b audio.cpp `AUDxPER`.
    /// # Panics
    /// Channel must be in 0..4.
    pub const fn audio_period(&mut self, channel: usize, value: u16) {
        self.period[channel] = value;
    }

    #[must_use]
    pub const fn audio_periods(&self) -> [u16; 4] {
        self.period
    }

    /// `AUDxVOL` is seven bits with bit six forcing full volume.
    /// See `WinUAE` 877cde8b audio.cpp `update_volume`.
    /// # Panics
    /// Channel must be in 0..4.
    pub fn audio_volume(&mut self, channel: usize, value: u16) {
        self.volume[channel] = (value.to_le_bytes()[0] & 127).min(64);
    }
    #[must_use]
    pub const fn audio_volumes(&self) -> [u8; 4] {
        self.volume
    }

    /// Latch the UART period and nine-bit selector. No external serial
    /// endpoint or transmit shifter is populated in this profile.
    pub const fn serper(&mut self, value: u16) {
        self.serper = value;
    }

    /// Divider in CCK and data length, excluding start and stop bits.
    #[must_use]
    pub const fn serial_format(&self) -> (u16, u8) {
        ((self.serper & 0x7fff) + 1, 8 + (self.serper >> 15) as u8)
    }

    /// `WinUAE` 877cde8b serial.cpp SERDATR. Idle RXD, TBE and TSRE.
    #[must_use]
    pub const fn idle_serdatr() -> u16 {
        0x0800 | 0x2000 | 0x1000
    }

    /// Clock the external and software paths before accepting new strobes.
    pub fn tick(&mut self) {
        self.disk_tick();
        if self.blit_delay != 0 {
            self.blit_delay -= 1;
            if self.blit_delay == 0 {
                self.request |= 0x40;
                self.pin_request |= 0x40;
            }
        }
        self.slot = (self.slot + 1) % self.changes.len();
        let change = core::mem::take(&mut self.changes[self.slot]);
        self.pin_enable = set_clear(self.pin_enable, change.enable);
        self.pin_request = set_clear(self.pin_request, change.request) | change.external;
        self.request |= change.external;
    }

    /// STRHOR arms VERTB. A string of STRVBL and STREQU strobes can
    /// raise only one request, even if software acknowledges it early.
    pub const fn strobe(&mut self, signal: LineStrobe) {
        let vertical = !matches!(signal, LineStrobe::Horizontal);
        if vertical && !self.vertical {
            self.changes[self.slot].external |= 1 << 5;
        }
        self.vertical = vertical;
    }

    pub const fn external(&mut self, ports: bool, exter: bool) {
        let asserted = (ports as u16 * PORTS) | (exter as u16 * EXTER);
        self.changes[self.slot].external |= asserted & !self.external;
        self.external = asserted;
    }

    /// `WinUAE` 877cde8b `blitter_interrupt` and `INTREQ_INT(6, 3)`.
    pub const fn blitter_done(&mut self) {
        self.blit_delay = 4 * TICKS_PER_CCK;
    }

    pub const fn intena(&mut self, command: u16) {
        self.enable = set_clear(self.enable, command);
        self.changes[self.slot].enable = command;
    }
    pub const fn intreq(&mut self, command: u16) {
        self.request = set_clear(self.request, command);
        self.changes[self.slot].request = command;
        self.changes[self.slot].external |= self.external;
    }
    #[must_use]
    pub const fn requests(&self) -> u16 {
        self.request
    }
    #[must_use]
    pub const fn enabled(&self) -> u16 {
        self.enable
    }

    #[must_use]
    pub const fn level(&self) -> u8 {
        if self.pin_enable & MASTER == 0 {
            return 0;
        }
        let active = self.pin_enable & self.pin_request;
        match active {
            0 => 0,
            1..=7 => 1,
            8..=15 => 2,
            0x10..=0x7f => 3,
            0x80..=0x7ff => 4,
            0x800..=0x1fff => 5,
            _ => 6,
        }
    }

    /// An unaccepted word remains the producer's responsibility.
    pub fn offer_word(&mut self, word: u16) -> bool {
        let Some(slot) = self.fifo.get_mut(usize::from(self.used)) else {
            return false;
        };
        *slot = word;
        self.used += 1;
        true
    }
    #[must_use]
    pub const fn front(&self) -> Option<u16> {
        if self.used == 0 {
            None
        } else {
            Some(self.fifo[0])
        }
    }
    /// Only call on a committed disk transfer.
    pub fn take_word(&mut self) -> Option<u16> {
        let word = self.front()?;
        self.fifo.rotate_left(1);
        self.used -= 1;
        Some(word)
    }
}
