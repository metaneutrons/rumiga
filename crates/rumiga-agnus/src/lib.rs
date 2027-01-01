//! PAL OCS short-line arbiter. The caller supplies the line-relative slot origin.
#![no_std]
#![forbid(unsafe_code)]
pub use rumiga_signals::CCK;
use rumiga_signals::Tick;
const SLOTS: u64 = 227;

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
            226 => Owner::Strobe,
            1 | 3 | 5 => Owner::Refresh,
            224 if copper => Owner::Dummy,
            225 if copper => Owner::Copper,
            _ if copper && h.is_multiple_of(2) => Owner::Copper,
            _ => Owner::Cpu,
        }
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

mod disk;
pub use disk::{Beat, Command, DiskDma};
