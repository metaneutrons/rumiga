//! OCS Denise serializer and collision matrix. `WinUAE` 877cde8b drawing.cpp
//! `denise_sprite_colour`, `denise_collide_sprites` and `expand_clxcon`.
#[derive(Clone, Copy, Default)]
struct Channel {
    x: u16,
    armed: bool,
    data: [u16; 2],
    shift: [u16; 2],
}

impl Channel {
    const fn clock(&mut self, x: u16) -> u16 {
        let bits = (self.shift[0] >> 15) | ((self.shift[1] >> 14) & 2);
        if self.armed && x == self.x {
            self.shift = self.data;
        } else {
            self.shift[0] <<= 1;
            self.shift[1] <<= 1;
        }
        bits
    }
}

#[derive(Clone, Copy, Default)]
pub struct Sprites {
    channels: [Channel; 8],
    attached: u16,
    control: u16,
    latch: u16,
    groups: u16,
    front: Option<(usize, usize)>,
}

impl Sprites {
    pub(super) fn write(&mut self, reg: u16, value: u16) {
        if reg == 0x098 {
            self.control = value;
            return;
        }
        let n = (reg - 0x140) / 8;
        let s = &mut self.channels[usize::from(n)];
        match reg & 6 {
            0 => s.x = ((value & 255) << 1) | (s.x & 1),
            2 => {
                s.armed = false;
                s.x = (s.x & !1) | (value & 1);
                if n & 1 != 0 {
                    let bit = 1 << (n / 2);
                    self.attached = (self.attached & !bit) | (bit * ((value >> 7) & 1));
                }
            }
            4 => {
                s.data[0] = value;
                s.armed = true;
            }
            _ => s.data[1] = value,
        }
    }

    pub(super) fn read(&mut self) -> u16 {
        core::mem::take(&mut self.latch) | 0x8000
    }

    // One lores clock from the horizontal comparator to the mixer. Keep
    // shifting in the border so a partially visible sprite stays aligned.
    pub(super) fn shift(&mut self, dot: u16) {
        self.groups = 0;
        self.front = None;
        let x = dot / 2;
        for (pair, channels) in self.channels.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let low = channels[0].clock(x);
            let high = channels[1].clock(x);
            if low | high == 0 {
                continue;
            }
            let bit = 1 << pair;
            if low != 0 || (self.control >> 12) & bit != 0 {
                self.groups |= bit;
            }
            if self.front.is_none() {
                let index = if self.attached & bit != 0 {
                    usize::from(low | (high << 2))
                } else {
                    pair * 4 + usize::from(if low == 0 { high } else { low })
                };
                self.front = Some((pair, 16 + index));
            }
        }
    }

    // Collision inputs precede the priority encoder. Bits 9..14 encode
    // group pairs 01, 02, 03, 12, 13 and 23 in that order.
    pub(super) fn collide(&mut self, planes: Option<u16>, dual: bool) {
        let diff = (planes.unwrap_or(0) ^ self.control) & (self.control >> 6) & 63;
        self.latch |= u16::from(planes.is_some() && diff == 0);
        let groups = self.groups;
        if groups == 0 {
            return;
        }
        if groups & 1 != 0 {
            self.latch |= (groups & 0b1110) << 8;
        }
        if groups & 2 != 0 {
            self.latch |= (groups & 0b1100) << 10;
        }
        if groups & 0b1100 == 0b1100 {
            self.latch |= 1 << 14;
        }
        let even = diff & 0x2a == 0;
        if even {
            self.latch |= groups << 5;
        }
        if (dual || even) && diff & 0x15 == 0 {
            self.latch |= groups << 1;
        }
    }

    pub(super) fn color(&self, priority: u16, opaque: bool, pf2: bool) -> Option<usize> {
        let (pair, index) = self.front?;
        let limit = if pf2 { priority >> 3 } else { priority };
        (!opaque || pair < usize::from(limit & 7)).then_some(index)
    }
}
