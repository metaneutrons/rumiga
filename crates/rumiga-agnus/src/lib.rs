//! PAL OCS short-line arbiter. The caller supplies the line-relative slot origin.
#![no_std]
#![forbid(unsafe_code)]
pub use rumiga_signals::CCK;
use rumiga_signals::{LineStrobe, Tick};
const SLOTS: u64 = 227;
const STROBE: u64 = SLOTS - 1;
const FIELD_LINES: u16 = 312;
const VBLANK_END: u16 = 25;

/// An OCS Chip RAM pointer consists of three high bits and an even low word.
const fn write_pointer(pointer: &mut u32, high: bool, value: u16) {
    *pointer = if high {
        (*pointer & 0xffff) | (((value & 7) as u32) << 16)
    } else {
        (*pointer & 0x70000) | ((value & 0xfffe) as u32)
    };
}

/// Fixed short PAL fields. The reset clears VB and VE. The end comparator
/// still emits STRVBL on line 25, even before the first vertical wrap.
/// `WinUAE` 877cde8b custom.cpp `get_strobe_reg` and `check_vsyncs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Raster {
    line: u16,
    comparator_line: u16,
    blank: bool,
}

impl Raster {
    /// One call per chip slot in board order. The line trigger precedes
    /// the strobe by two slots on the same horizontal time base.
    #[must_use]
    pub const fn clock(&mut self, at: Tick) -> Option<LineStrobe> {
        self.comparator_line = self.line;
        if Self::line_start(at) {
            self.line += 1;
            if self.line == FIELD_LINES {
                self.line = 0;
                self.blank = true;
            }
        }
        if Pal::from_reset(at).0 != STROBE * CCK {
            return None;
        }
        Some(match self.line {
            VBLANK_END => {
                self.blank = false;
                LineStrobe::VerticalBlank
            }
            1..=8 if self.blank => LineStrobe::Equalization,
            _ if self.blank => LineStrobe::VerticalBlank,
            _ => LineStrobe::Horizontal,
        })
    }

    #[must_use]
    const fn horizontal(at: Tick) -> u16 {
        ((at.0 / CCK) % SLOTS).to_le_bytes()[0] as u16
    }

    #[must_use]
    pub const fn line_start(at: Tick) -> bool {
        Pal::from_reset(at).0 == (STROBE - 2) * CCK
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Strobe,
    Refresh,
    Copper,
    Dummy,
    Cpu,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct Pal {
    last: Option<Tick>,
    copper_data: Option<Tick>,
    completed: u64,
}

impl Pal {
    /// PAL probe time starts before the two 4-clock reset prefetches.
    /// Slot zero coincides with the first 68000 dispatch. Subtract the origin
    /// in modular coordinates to avoid wrapping a near-maximum timestamp.
    #[must_use]
    pub const fn from_reset(at: Tick) -> Tick {
        const LINE: u64 = SLOTS * CCK;
        Tick(((at.0 % LINE) + LINE - 4 * CCK) % LINE)
    }

    /// PAL chip bus coordinates, with the horizontal strobe preceding slot zero.
    #[must_use]
    pub const fn owner(at: Tick, copper: bool) -> Owner {
        let h = (at.0 / CCK) % SLOTS;
        match h {
            STROBE => Owner::Strobe,
            1 | 3 | 5 => Owner::Refresh,
            224 if copper => Owner::Dummy,
            225 if copper => Owner::Copper,
            _ if copper && h.is_multiple_of(2) => Owner::Copper,
            _ => Owner::Cpu,
        }
    }

    /// Fixed DMA and Copper take precedence over both Blitter and CPU.
    #[must_use]
    pub const fn available(phase: Tick, copper: bool, reserved: bool) -> bool {
        !reserved && matches!(Self::owner(phase, copper), Owner::Cpu)
    }

    /// Drive one address phase. The preceding data phase is independent.
    /// Reject duplicate, unaligned or unrepresentable offers atomically.
    pub fn offer(&mut self, at: Tick, copper: bool) -> Option<Owner> {
        if !at.0.is_multiple_of(CCK) || self.last.is_some_and(|last| last >= at) {
            return None;
        }
        let owner = Self::owner(at, copper);
        let reservation = if owner == Owner::Copper {
            Some(at.after(CCK)?)
        } else {
            None
        };
        if self.copper_data.is_some() {
            self.completed += 1;
        }
        self.copper_data = reservation;
        self.last = Some(at);
        Some(owner)
    }

    #[must_use]
    pub const fn pending(self) -> Option<Tick> {
        self.copper_data
    }

    #[must_use]
    pub const fn completed(self) -> u64 {
        self.completed
    }
}

mod sprites;
pub use sprites::{SpriteBus, SpriteFetch, SpriteGrant, Sprites};
mod bitplanes;
pub use bitplanes::{BitplaneBus, Bitplanes, Fetch, Grant, Selection};

mod disk;
pub use disk::{Beat, Command, DiskDma};

mod blitter;
pub use blitter::{BlitBeat, BlitChannel, Blitter};

mod copper;
pub use copper::{Copper, CopperBeat};

/// Shared DMACON latch. All channel enables include the master bit.
#[derive(Clone, Copy, Default)]
pub struct DmaControl(u16);

impl DmaControl {
    #[must_use]
    pub const fn value(self) -> u16 {
        self.0
    }
    #[must_use]
    pub const fn sprites(self) -> bool {
        self.0 & 0x220 == 0x220
    }
    #[must_use]
    pub const fn bitplanes(self) -> bool {
        self.0 & 0x300 == 0x300
    }
    #[must_use]
    pub const fn disk(self) -> bool {
        self.0 & 0x210 == 0x210
    }
    #[must_use]
    pub const fn blitter(self) -> bool {
        self.0 & 0x240 == 0x240
    }
    #[must_use]
    pub const fn blitter_priority(self) -> bool {
        self.0 & 0x400 != 0
    }
    #[must_use]
    pub const fn copper(self) -> bool {
        self.0 & 0x280 == 0x280
    }

    pub const fn write(&mut self, value: u16) {
        if value & 0x8000 != 0 {
            self.0 |= value & 0x7ff;
        } else {
            self.0 &= !value;
        }
    }
}
