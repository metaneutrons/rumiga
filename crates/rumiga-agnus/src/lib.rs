//! PAL OCS short-line arbiter. The caller supplies the line-relative slot origin.
#![no_std]
#![forbid(unsafe_code)]
pub use rumiga_signals::CCK;
use rumiga_signals::{LineStrobe, Tick};
const LINE_CCK: u16 = 227;
/// Nominal PAL line period, including during external sync hold.
pub const PAL_LINE_TICKS: u16 = LINE_CCK * rumiga_signals::TICKS_PER_CCK as u16;
const SLOTS: u64 = LINE_CCK as u64;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyncEnd {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sync {
    #[default]
    Internal,
    FinishLine,
    Held,
}

// The two consumers see the same vertical compare at different stages.
#[derive(Clone, Copy, Debug, Default)]
enum Blanking {
    #[default]
    Off,
    Pending,
    SpriteInhibit,
    Active,
}

/// PAL OCS fields. The reset clears VB and VE. The end comparator
/// still emits STRVBL on line 25, even before the first vertical wrap.
/// `WinUAE` 877cde8b custom.cpp `get_strobe_reg` and `check_vsyncs`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Raster {
    line: u16,
    comparator_line: u16,
    blanking: Blanking,
    sync: Sync,
    origin: u64,
    long: bool,
    lace: bool,
    pending_sync: [Option<u16>; 2],
    pending_line: [Option<u16>; 2],
}

impl Raster {
    /// The external sync input is undriven. Finish the current line,
    /// then hold HP at zero. Releasing it does not reset the board clock.
    /// `WinUAE` 877cde8b custom.cpp `inc_cck`, checksyncstopped and VPOSW.
    pub const fn write(&mut self, reg: u16, value: u16) -> bool {
        match reg {
            0x100 => self.pending_sync[1] = Some(value),
            0x02a => {
                self.long = value & 0x8000 != 0;
                self.pending_line[1] = Some((self.line & 0xff) | ((value & 1) << 8));
            }
            _ => return false,
        }
        true
    }

    /// The horizontal sequencers use elapsed ticks since sync release.
    #[must_use]
    pub const fn phase(&self, at: Tick) -> Tick {
        Tick(at.0.saturating_sub(self.origin))
    }

    #[must_use]
    pub const fn held(&self) -> bool {
        matches!(self.sync, Sync::Held)
    }

    const fn sprites_inhibited(&self) -> bool {
        matches!(self.blanking, Blanking::SpriteInhibit | Blanking::Active)
    }

    const fn lines(&self) -> u16 {
        FIELD_LINES + self.long as u16
    }

    /// One call per chip slot in board order. The line trigger precedes
    /// the strobe by two slots on the same horizontal time base.
    #[must_use]
    pub const fn clock(&mut self, at: Tick) -> Option<LineStrobe> {
        // BPLCON0_delayed reaches the Agnus comparators two CCKs
        // after the CPU/Copper strobe, including when sync is held.
        if let Some(value) = self.pending_sync[0] {
            self.lace = value & 4 != 0;
            match (self.sync, value & 2 != 0) {
                (Sync::Internal, true) => self.sync = Sync::FinishLine,
                (Sync::Held, false) => {
                    self.origin = at.0;
                    self.sync = Sync::Internal;
                }
                (Sync::FinishLine, false) => self.sync = Sync::Internal,
                _ => {}
            }
        }
        self.pending_sync = [self.pending_sync[1], None];
        let at = self.phase(at);
        self.comparator_line = self.line;
        if let Some(line) = self.pending_line[0] {
            self.line = line;
        }
        self.pending_line = [self.pending_line[1], None];
        if matches!(self.sync, Sync::FinishLine) && Self::horizontal(at) == 0 {
            self.sync = Sync::Held;
        }
        if self.held() {
            return None;
        }
        // WinUAE custom.cpp check_vsyncs and check_hsyncs. The last
        // line inhibits sprite DMA one CCK after the vertical compare.
        // Its refresh strobe was selected before that edge.
        if matches!(self.blanking, Blanking::Pending) {
            self.blanking = Blanking::SpriteInhibit;
        }
        if Self::line_start(at) {
            self.line += 1;
            if self.line == self.lines() - 1 && matches!(self.blanking, Blanking::Off) {
                self.blanking = Blanking::Pending;
            }
            if self.line == self.lines() || self.line == FIELD_LINES + 1 {
                self.long ^= self.lace;
                self.line = 0;
                self.blanking = Blanking::Active;
            }
        }
        if Pal::from_reset(at).0 != STROBE * CCK {
            return None;
        }
        Some(match self.line {
            VBLANK_END => {
                self.blanking = Blanking::Off;
                LineStrobe::VerticalBlank
            }
            1..=8 if matches!(self.blanking, Blanking::Active) => LineStrobe::Equalization,
            _ if matches!(self.blanking, Blanking::Active) => LineStrobe::VerticalBlank,
            _ => LineStrobe::Horizontal,
        })
    }

    /// OCS VPOSR and VHPOSR at a bus strobe. The horizontal read
    /// comparator is one CCK ahead. The line has already advanced at HP=1.
    #[must_use]
    pub const fn position(&self, at: Tick) -> (u16, u16) {
        let h = if self.held() {
            0
        } else {
            (Self::horizontal(self.phase(at)) + 1) % LINE_CCK
        };
        let line = match self.pending_line[0] {
            Some(v) => v,
            None => self.line,
        };
        (
            (line >> 8) & 1 | ((self.long as u16) << 15),
            (line << 8) | h,
        )
    }

    /// Rising edges on the active-low sync pins of a PAL field.
    /// Agnus HPOS (not the DMA slot) is the comparator input. See
    /// `WinUAE` 877cde8b custom.cpp `check_hsyncs_hardwired`.
    #[must_use]
    pub const fn sync_end(&self, at: Tick) -> Option<SyncEnd> {
        if !at.0.is_multiple_of(CCK) || !matches!(self.sync, Sync::Internal) {
            return None;
        }
        match Self::horizontal(self.phase(at)) {
            35 => Some(SyncEnd::Horizontal),
            hp if self.line == 5 && hp == if self.long { 132 } else { 18 } => {
                Some(SyncEnd::Vertical)
            }
            _ => None,
        }
    }

    #[must_use]
    const fn horizontal(at: Tick) -> u16 {
        ((at.0 / CCK) % SLOTS).to_le_bytes()[0] as u16
    }

    /// Vertical wrap on the same line trigger used by the Copper.
    /// The argument is the running raster phase.
    #[must_use]
    pub const fn field_start(&self, phase: Tick) -> bool {
        self.line == 0 && !self.held() && Self::line_start(phase)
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
        const LINE: u64 = PAL_LINE_TICKS as u64;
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

mod audio;
pub use audio::{AudioBus, AudioDma, AudioGrant};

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
