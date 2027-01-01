//! PAL OCS block and line sequencer. See `WinUAE` 877cde8b blitter.cpp
//! `generate_blitter`, `process_blitter` and custom.cpp `blit_busy`.
use super::DmaControl;

const A: usize = 0;
const B: usize = 1;
const C: usize = 2;
const D: usize = 3;
const MASK: u32 = 0x7_fffe;
const REGISTER_ORDER: [usize; 4] = [C, B, A, D];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlitChannel {
    A,
    B,
    C,
    D,
}

/// One committed transfer on the Chip RAM bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlitBeat {
    pub channel: BlitChannel,
    pub address: u32,
    pub data: u16,
}

#[derive(Clone, Copy, Default)]
enum Stage {
    #[default]
    Idle,
    Start(u8),
    Area(u8),
    Line(u8),
    Drain,
}

#[derive(Clone, Copy)]
enum Action {
    Transfer,
    Combine { first: bool, last: bool },
    Pixel,
    Pattern,
}

#[derive(Clone, Copy)]
struct Cycle {
    channel: Option<usize>,
    action: Action,
    modulo: bool,
}

impl Cycle {
    const fn destination(modulo: bool) -> Self {
        Self {
            channel: Some(D),
            action: Action::Transfer,
            modulo,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Blitter {
    control: [u16; 2],
    masks: [u16; 2],
    pointers: [u32; 4],
    modulo: [i16; 4],
    data: [u16; 4],
    old: [u16; 2],
    b_hold: u16,
    size_strobe: Option<u16>,
    width: u16,
    rows: u16,
    column: u16,
    stage: Stage,
    pending: Option<Cycle>,
    result: Option<Cycle>,
    carry: bool,
    dotted: bool,
    zero: bool,
    dma: DmaControl,
    busy_delay: u8,
    bus: Option<BlitBeat>,
}

impl Blitter {
    /// OCS word register decoder. Size zero encodes the maximum in each axis.
    pub fn write(&mut self, reg: u16, value: u16) -> bool {
        if reg & 1 != 0 {
            return false;
        }
        match reg {
            0x040 | 0x042 => self.control[usize::from((reg >> 1) & 1)] = value,
            0x044 | 0x046 => self.masks[usize::from((reg >> 1) & 1)] = value,
            0x048..=0x056 => {
                let ptr = &mut self.pointers[REGISTER_ORDER[usize::from((reg - 0x048) / 4)]];
                if reg & 2 == 0 {
                    *ptr = (*ptr & 0xffff) | (u32::from(value & 7) << 16);
                } else {
                    *ptr = (*ptr & 0x7_0000) | u32::from(value & 0xfffe);
                }
            }
            0x058 => self.size_strobe = Some(value),
            0x060..=0x066 => {
                self.modulo[REGISTER_ORDER[usize::from((reg - 0x060) / 2)]] =
                    (value & !1).cast_signed();
            }
            0x070..=0x074 => self.load(usize::from((0x074 - reg) / 2), value),
            _ => return false,
        }
        true
    }

    const fn uses(&self, channel: usize) -> bool {
        self.control[0] & (0x800 >> channel) != 0
    }

    const fn descending(&self) -> bool {
        self.control[1] & 3 == 2
    }

    #[must_use]
    pub const fn status(&self) -> u16 {
        let busy = !matches!(self.stage, Stage::Drain | Stage::Idle) || self.busy_delay == 2;
        ((busy as u16) << 14) | ((self.zero as u16) << 13)
    }
    #[must_use]
    pub const fn copper_busy(&self) -> bool {
        self.busy_delay != 0 || self.status() & 0x4000 != 0
    }
    #[must_use]
    pub const fn bus(&self) -> Option<BlitBeat> {
        self.bus
    }

    /// The board supplies RAM. Only D drives data out.
    #[must_use]
    pub const fn read_address(&self) -> Option<u32> {
        match self.pending {
            Some(Cycle {
                channel: Some(ch), ..
            }) if ch != D => Some(self.pointers[ch]),
            _ => None,
        }
    }

    const fn shift(&mut self, ch: usize, value: u16) -> u16 {
        let old = self.old[ch];
        self.old[ch] = value;
        let shift = self.control[ch] >> 12;
        let (hi, lo, n) = if self.descending() {
            (value, old, 16 - shift)
        } else {
            (old, value, shift)
        };
        let [_, _, upper, lower] = ((((hi as u32) << 16) | lo as u32) >> n).to_be_bytes();
        u16::from_be_bytes([upper, lower])
    }
    const fn load(&mut self, ch: usize, value: u16) {
        self.data[ch] = value;
        if ch == B {
            self.b_hold = self.shift(B, value);
        }
    }

    fn area_word(&mut self, first: bool, last: bool) {
        let mut a = self.data[A];
        if first {
            a &= self.masks[0];
            self.carry = self.control[1] & 4 != 0;
        }
        if last {
            a &= self.masks[1];
        }
        let a = self.shift(A, a);
        let mut d = minterm(self.control[0], a, self.b_hold, self.data[C]);
        let fill = self.control[1] & 0x18;
        if fill != 0 {
            for bit in 0..16 {
                let mask = 1 << bit;
                let edge = d & mask != 0;
                if self.carry {
                    if fill == 8 {
                        d |= mask;
                    } else {
                        d ^= mask;
                    }
                }
                self.carry ^= edge;
            }
        }
        self.zero &= d == 0;
        self.data[D] = d;
        if self.uses(D) {
            self.result = Some(Cycle::destination(last));
        }
    }

    const fn line_word(&self) -> u16 {
        let a = (self.data[A] & self.masks[0]) >> (self.control[0] >> 12);
        let b = 0u16.wrapping_sub(self.data[B].rotate_right((self.control[1] >> 12) as u32) & 1);
        minterm(self.control[0], a, b, self.data[C])
    }
    fn pixel(&mut self) {
        let mode = self.control[1];
        let negative = mode & 0x40 != 0;
        let horizontal = mode & 0x10 != 0;
        let shift = self.control[0] >> 12;
        let d = self.line_word();
        self.data[D] = d;
        self.zero &= d == 0;
        if self.uses(C) && (!self.dotted || mode & 2 == 0) {
            self.result = Some(Cycle::destination(false));
        }
        self.dotted = true;
        if self.uses(A) {
            let delta = self.modulo[if negative { B } else { A }];
            self.pointers[A] = self.pointers[A].wrapping_add_signed(i32::from(delta)) & MASK;
        }
        if horizontal || !negative {
            let left = mode & if horizontal { 4 } else { 8 } != 0;
            let position = if left {
                shift.wrapping_sub(1)
            } else {
                shift + 1
            };
            if position >= 16 {
                self.pointers[C] =
                    self.pointers[C].wrapping_add_signed(if left { -2 } else { 2 }) & MASK;
            }
            self.control[0] = (self.control[0] & 0xfff) | (position << 12);
        }
        if self.uses(C) && (!horizontal || !negative) {
            let up = mode & if horizontal { 8 } else { 4 } != 0;
            let stride = i32::from(self.modulo[C]);
            self.pointers[C] =
                self.pointers[C].wrapping_add_signed(if up { -stride } else { stride }) & MASK;
            self.dotted = false;
        }
        self.control[1] = (mode.wrapping_sub(0x1000) & !0x40)
            | if self.pointers[A] & 0x8000 != 0 {
                0x40
            } else {
                0
            };
    }

    /// Commit the previous slot. D consumes the older result before the
    /// datapath replaces it, including on the last word of a row.
    pub fn retire(&mut self, data: u16) {
        self.busy_delay = self.busy_delay.saturating_sub(1);
        self.bus = None;
        self.complete(data);
        // BLTSIZE enters the pipeline one CCK after the register write.
        if let Some(value) = self.size_strobe.take() {
            self.width = ((value.wrapping_sub(1)) & 63) + 1;
            self.rows = ((value >> 6).wrapping_sub(1) & 1023) + 1;
            self.column = 0;
            self.stage = Stage::Start(2);
            self.old = [0; 2];
            self.dotted = false;
            self.carry = self.control[1] & 4 != 0;
            self.busy_delay = 0;
        }
    }

    fn complete(&mut self, data: u16) {
        let Some(cycle) = self.pending.take() else {
            return;
        };
        if let Some(ch) = cycle.channel {
            let ptr = self.pointers[ch];
            if ch != D {
                self.load(ch, data);
            }
            self.bus = Some(BlitBeat {
                channel: [
                    BlitChannel::A,
                    BlitChannel::B,
                    BlitChannel::C,
                    BlitChannel::D,
                ][ch],
                address: ptr,
                data: self.data[ch],
            });
            if self.control[1] & 1 == 0 {
                let step = 2 + if cycle.modulo {
                    i32::from(self.modulo[ch])
                } else {
                    0
                };
                self.pointers[ch] =
                    ptr.wrapping_add_signed(if self.descending() { -step } else { step }) & MASK;
            } else if ch == D {
                self.pointers[D] = self.pointers[C];
            }
        }
        match cycle.action {
            Action::Transfer => {}
            Action::Combine { first, last } => self.area_word(first, last),
            Action::Pixel => self.pixel(),
            // The next pattern bit reaches the zero detector while the
            // previous pixel stays latched for the D write.
            Action::Pattern => self.zero &= self.line_word() == 0,
        }
    }

    fn area(&mut self, phase: u8) {
        // A always takes one sequencer step. B is optional. The logic
        // step can write D unless C needs that slot. Fill adds an idle
        // step when C is off and D is on.
        let logic = 1 + u8::from(self.uses(B));
        let end = logic + u8::from(self.uses(D) && (self.uses(C) || self.control[1] & 0x18 != 0));
        let last = self.column + 1 == self.width;
        let mut cycle = Cycle {
            channel: None,
            action: Action::Transfer,
            modulo: last,
        };
        if phase == 0 {
            cycle.channel = self.uses(A).then_some(A);
        } else if phase < logic {
            cycle.channel = Some(B);
        } else if phase == logic && self.uses(C) {
            cycle.channel = Some(C);
        } else if let Some(dest) = self.result.take() {
            cycle = dest;
        }
        if phase == end {
            cycle.action = Action::Combine {
                first: self.column == 0,
                last,
            };
            self.column = if last { 0 } else { self.column + 1 };
            self.rows -= u16::from(last);
            self.stage = Stage::Area(0);
        } else {
            self.stage = Stage::Area(phase + 1);
        }
        self.pending = Some(cycle);
    }

    fn line(&mut self, phase: u8) {
        if phase == 1 {
            self.pending = Some(Cycle {
                channel: self.uses(C).then_some(C),
                action: Action::Pixel,
                modulo: false,
            });
        }
        if phase == 2 {
            self.pending = Some(Cycle {
                channel: None,
                action: Action::Pattern,
                modulo: false,
            });
        }
        if phase == 3 {
            self.pending = self.result.take();
            if self.pending.is_none() {
                self.pointers[D] = self.pointers[C];
            }
            self.rows -= 1;
        }
        self.stage = Stage::Line((phase + 1) & 3);
    }

    /// Resolve the next slot after the fixed DMA channels and Copper.
    /// Returns the completion edge. A final D transfer can still be pending.
    pub fn clock(&mut self, control: DmaControl, available: bool, cpu_wait: u8) -> bool {
        let active = self.dma.blitter();
        self.dma = control;
        if !active || !available || (cpu_wait >= 3 && !control.blitter_priority()) {
            return false;
        }
        match self.stage {
            Stage::Idle => return false,
            Stage::Start(n) => {
                if n == 2 {
                    self.zero = true;
                    self.result = None;
                }
                self.stage = if n > 1 {
                    Stage::Start(n - 1)
                } else if self.control[1] & 1 != 0 {
                    Stage::Line(0)
                } else {
                    Stage::Area(0)
                };
            }
            Stage::Area(phase) => self.area(phase),
            Stage::Line(phase) => self.line(phase),
            Stage::Drain => {
                if self.busy_delay == 0 {
                    self.pending = self.result.take();
                    self.stage = Stage::Idle;
                }
                return false;
            }
        }
        if self.rows == 0 {
            self.busy_delay = 2;
            self.stage = Stage::Drain;
            return true;
        }
        false
    }
}

// Select the 16-bit lanes for the eight possible ABC combinations.
const fn minterm(table: u16, a: u16, b: u16, c: u16) -> u16 {
    let mut result = 0;
    let mut i = 0;
    while i < 8 {
        if table & (1 << i) != 0 {
            let mask_a = if i & 4 == 0 { !a } else { a };
            let mask_b = if i & 2 == 0 { !b } else { b };
            let mask_c = if i & 1 == 0 { !c } else { c };
            result |= mask_a & mask_b & mask_c;
        }
        i += 1;
    }
    result
}
