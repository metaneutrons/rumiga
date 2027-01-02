//! Values shared across the board. A tick is one eighth of a PAL color clock.
#![no_std]
#![forbid(unsafe_code)]
pub const TICKS_PER_CCK: u8 = 8;
pub const CCK: u64 = TICKS_PER_CCK as u64;
/// Nominal raw DD cell at PAL speed. ADKCON selects the receiver divisor.
pub const DD_CELL: u8 = 7 * TICKS_PER_CCK;
pub const E_PERIOD: u64 = 5 * CCK;
pub const E_SYNC: u64 = CCK;
pub const E_SETUP: u64 = 2 * CCK;

/// Shared E landmarks for the bus decoder and the CIA pipelines.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EPhase {
    Sync,
    Data,
    Between,
}
impl EPhase {
    #[must_use]
    pub const fn at(tick: Tick) -> Self {
        match tick.0 % E_PERIOD {
            E_SYNC => Self::Sync,
            t if t == E_SYNC + E_SETUP => Self::Data,
            _ => Self::Between,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub struct Tick(pub u64);

impl Tick {
    #[must_use]
    pub const fn after(self, elapsed: u64) -> Option<Self> {
        match self.0.checked_add(elapsed) {
            Some(tick) => Some(Self(tick)),
            None => None,
        }
    }
}

/// Agnus refresh strobes decoded by the other custom chips.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LineStrobe {
    Horizontal,
    VerticalBlank,
    Equalization,
}

/// Rising edges of a clock sampled on the board grid. No more than one edge per tick.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Clock {
    rate: u64,
    period: u64,
    phase: u64,
}

impl Clock {
    #[must_use]
    pub const fn new(rate: u64, period: u64) -> Option<Self> {
        if rate == 0 || rate > period {
            return None;
        }
        Some(Self {
            rate,
            period,
            phase: 0,
        })
    }

    #[must_use]
    pub const fn next_edge(self) -> u64 {
        (self.period - self.phase).div_ceil(self.rate)
    }

    /// Return the number of edges in the interval, retaining the fractional phase.
    ///
    /// # Panics
    /// Only if the internal clock invariant is violated by an implementation bug.
    pub fn advance(&mut self, ticks: u64) -> u64 {
        // rate <= period and phase < period bound the quotient by ticks,
        // the remainder by period and the multiply-add strictly below 2^128.
        let total = u128::from(ticks) * u128::from(self.rate) + u128::from(self.phase);
        let period = u128::from(self.period);
        self.phase = u64::try_from(total % period).expect("remainder < period");
        u64::try_from(total / period).expect("edges <= ticks")
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Lanes {
    Upper,
    Lower,
    Both,
}

impl Lanes {
    #[must_use]
    pub const fn mask(self) -> u16 {
        match self {
            Self::Upper => 0xff00,
            Self::Lower => 0xff,
            Self::Both => 0xffff,
        }
    }
}

/// Direction as seen from the disk medium.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiskDirection {
    Read,
    Write,
}

/// Paula's two DMAL bits for an audio channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioRequest {
    Next,
    /// Fetch at the current pointer, then reload it from `AUDxLC`.
    Reload,
}
