//! Internal PAL DD drive. The host supplies interleaved surfaces of raw MFM cells.
//! Geometry and select lines follow `WinUAE` 877cde8b disk.cpp, `DISK_select`,
//! `DISK_status_ciaa`, `FLOPPY_WRITE_LEN_PAL` and `NORMAL_FLOPPY_SPEED`.
#![no_std]
#![forbid(unsafe_code)]
use rumiga_signals::TICKS_PER_CCK;
pub const TRACK_WORDS: usize = 6334;
pub const TRACK_BITS: usize = TRACK_WORDS * 16;
pub const DISK_WORDS: usize = 160 * TRACK_WORDS;
pub use rumiga_signals::DD_CELL as CELL;
// Lower limit of WinUAE's randomized DSKREADY_UP_TIME. No host entropy.
pub const READY_TICKS: u32 = 18 * 312 * 227 * TICKS_PER_CCK as u32;

enum Store<'a> {
    Protected(&'a [u16]),
    Writable(&'a mut [u16]),
}
#[must_use = "retain modified track data"]
pub struct Medium<'a> {
    store: Store<'a>,
    dirty: bool,
    skip_at: Option<usize>,
}
impl<'a> Medium<'a> {
    #[must_use]
    pub fn protected(words: &'a [u16]) -> Option<Self> {
        (words.len() == DISK_WORDS).then_some(Self {
            store: Store::Protected(words),
            dirty: false,
            skip_at: None,
        })
    }
    pub fn writable(words: &'a mut [u16]) -> Option<Self> {
        (words.len() == DISK_WORDS).then_some(Self {
            store: Store::Writable(words),
            dirty: false,
            skip_at: None,
        })
    }
    /// Mark a leading gap of this many MFM words on every track.
    /// Only buffered image reads apply the variable skip at one third
    /// of the gap (rounded down to an even cell).
    #[must_use]
    pub const fn with_index_gap(mut self, words: usize) -> Option<Self> {
        if words == 0 || words > TRACK_WORDS {
            return None;
        }
        self.skip_at = Some(words * 8 / 3 * 2);
        Some(self)
    }
    #[must_use]
    pub const fn dirty(&self) -> bool {
        self.dirty
    }
    #[must_use]
    pub const fn read_only(&self) -> bool {
        matches!(self.store, Store::Protected(_))
    }
    #[must_use]
    pub const fn words(&self) -> &[u16] {
        match &self.store {
            Store::Protected(w) => w,
            Store::Writable(w) => w,
        }
    }
    /// Return the original caller-owned buffer after ejection.
    #[must_use]
    pub const fn into_writable(self) -> Option<&'a mut [u16]> {
        match self.store {
            Store::Protected(_) => None,
            Store::Writable(w) => Some(w),
        }
    }
    #[must_use]
    pub fn duplicate<'b>(&self, storage: Option<&'b mut [u16]>) -> Option<Medium<'b>>
    where
        'a: 'b,
    {
        let store = match &self.store {
            Store::Protected(words) => Store::Protected(words),
            Store::Writable(words) => {
                let dst = storage?.get_mut(..DISK_WORDS)?;
                dst.copy_from_slice(words);
                Store::Writable(dst)
            }
        };
        Some(Medium {
            store,
            dirty: self.dirty,
            skip_at: self.skip_at,
        })
    }
    const fn read_bit(&self, cell: usize) -> bool {
        self.words()[cell / 16] & (0x8000 >> (cell % 16)) != 0
    }

    const fn bit(&mut self, cell: usize, write: Option<bool>) -> bool {
        let i = cell / 16;
        let mask = 0x8000 >> (cell % 16);
        let old = self.read_bit(cell);
        if let (Some(value), Store::Writable(words)) = (write, &mut self.store)
            && value != old
        {
            words[i] ^= mask;
            self.dirty = true;
        }
        old
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Drive {
    lines: u8,
    motor: bool,
    cylinder: u8,
    phase: u8,
    position: usize,
    spin: u32,
    changed: bool,
}

impl Default for Drive {
    fn default() -> Self {
        Self {
            lines: 0xff,
            motor: false,
            cylinder: 0,
            phase: 0,
            position: 0,
            spin: 0,
            // A disk already present at reset has no pending exchange.
            // An empty drive asserts /CHNG independently in status().
            changed: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pulse {
    pub bit: Option<bool>,
    pub index: bool,
}
impl Drive {
    #[must_use]
    pub const fn selected(self) -> bool {
        self.lines & 8 == 0
    }
    #[must_use]
    pub const fn running(self) -> bool {
        self.motor
    }
    #[must_use]
    pub const fn track(self) -> usize {
        self.cylinder as usize * 2 + ((!self.lines >> 2) & 1) as usize
    }
    #[must_use]
    pub const fn position(self) -> (usize, u8) {
        (self.position, self.phase)
    }
    /// Establish the index-relative position before the motor can move.
    #[must_use]
    pub fn at_cell(cell: usize) -> Option<Self> {
        (cell < TRACK_BITS).then_some(Self {
            position: cell,
            ..Self::default()
        })
    }
    pub const fn exchange(&mut self) {
        self.changed = true;
        self.spin = 0;
        self.phase = 0;
        self.position = 0;
    }
    /// Return the accepted rising STEP edge, including a step against
    /// the cylinder stop. Selection is sampled before the transition.
    pub const fn select(&mut self, lines: u8, present: bool) -> bool {
        if !self.selected() && lines & 8 == 0 {
            self.motor = lines & self.lines & 0x80 == 0;
            if !self.motor {
                self.spin = 0;
            }
        }
        let stepped = self.selected() && self.lines & 1 == 0 && lines & 1 != 0;
        if stepped {
            if lines & 2 != 0 {
                self.cylinder = self.cylinder.saturating_sub(1);
            } else if self.cylinder < 79 {
                self.cylinder += 1;
            }
            if present {
                self.changed = false;
            }
        }
        self.lines = lines;
        stepped
    }
    #[must_use]
    pub fn status(self, disk: Option<&Medium<'_>>) -> u8 {
        if !self.selected() {
            return 0xff;
        }
        let mut pins = 0xff;
        if self.cylinder == 0 {
            pins &= !0x10;
        }
        if disk.is_none_or(Medium::read_only) {
            pins &= !8;
        }
        if self.changed || disk.is_none() {
            pins &= !4;
        }
        if self.spin == READY_TICKS && disk.is_some() {
            pins &= !0x20;
        }
        pins
    }
    const fn advance(&mut self, cells: usize) -> bool {
        self.position += cells;
        if self.position < TRACK_BITS {
            return false;
        }
        self.position -= TRACK_BITS;
        self.selected()
    }

    /// Motor warm-up always counts board ticks, even on a buffered surface.
    pub const fn spin_tick(&mut self) {
        if self.motor && self.spin < READY_TICKS {
            self.spin += 1;
        }
    }

    /// Buffered DD media only. One sample budget per seven CCK. Starting
    /// a block discards the fractional budget, never any whole cells.
    pub const fn restart_window(&mut self) {
        self.phase = 0;
    }

    /// # Panics
    /// Only if the DD period exceeds the size of the phase register.
    pub fn read_windows(&mut self, ticks: u16) -> u16 {
        let period = u32::from(CELL);
        let total = u32::from(self.phase) + u32::from(ticks);
        self.phase = u8::try_from(total % period).expect("remainder < period");
        u16::try_from(total / period).expect("windows <= ticks")
    }

    /// Consume one buffered DD sample. In slow mode a transition in the
    /// second cell postpones the next pair by one cell. See `WinUAE`
    /// 877cde8b disk.cpp getonebit. No lookahead past the current track.
    pub const fn buffered_read(&mut self, disk: &Medium<'_>, fast: bool, jitter: u8) -> Pulse {
        if !self.motor {
            return Pulse {
                bit: None,
                index: false,
            };
        }
        if !self.selected() {
            self.advance(1);
            return Pulse {
                bit: None,
                index: false,
            };
        }
        let base = self.track() * TRACK_BITS;
        let first = disk.read_bit(base + self.position);
        let second = !fast && disk.read_bit(base + (self.position + 1) % TRACK_BITS);
        let width = if fast { 1 } else { 2 };
        let index = self.advance(width + second as usize);
        // WinUAE disk.cpp disk_doupdate_read skips sample widths
        // after advancing the head, without clocking the receiver.
        if let Some(at) = disk.skip_at
            && self.position == at
        {
            self.advance(jitter as usize * width);
        }
        Pulse {
            bit: Some(first || second),
            index,
        }
    }

    /// DKWD strobes replace the cell under the head. DKRD pulses are
    /// delivered at cell boundaries. Deselect leaves the spindle running.
    pub fn tick(&mut self, disk: Option<&mut Medium<'_>>, write: Option<bool>) -> Pulse {
        let mut pulse = Pulse::default();
        if !self.motor {
            return pulse;
        }
        let Some(disk) = disk else {
            return pulse;
        };
        self.spin_tick();
        self.phase += 1;
        if self.selected() && (self.phase == CELL || write.is_some()) {
            let bit = disk.bit(self.track() * TRACK_BITS + self.position, write);
            if self.phase == CELL {
                pulse.bit = Some(bit);
            }
        }
        if self.phase == CELL {
            self.phase = 0;
            pulse.index = self.advance(1);
        }
        pulse
    }
}
