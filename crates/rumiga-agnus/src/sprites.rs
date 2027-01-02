//! OCS fixed sprite slots. See `WinUAE` 877cde8b custom.cpp
//! `generate_sprites`, `sprstartstop` and `bitplane_rga_ptmod`.
use super::{DmaControl, Raster};
use rumiga_signals::Tick;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpriteGrant {
    pub reg: u16,
    pub address: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SpriteFetch {
    pub grant: SpriteGrant,
    pub data: u16,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct SpriteBus {
    pub selected: Option<u16>,
    pub grant: Option<SpriteGrant>,
    pub fetch: Option<SpriteFetch>,
}

#[derive(Clone, Copy, Default)]
struct Channel {
    pointer: u32,
    start: u16,
    stop: u16,
    active: bool,
    second: bool,
}

impl Channel {
    const fn compare(&mut self, raster: Raster) -> bool {
        if raster.sprites_inhibited() {
            return false;
        }
        let reload = raster.line == super::VBLANK_END || raster.line == self.stop;
        if reload {
            self.active = false;
        } else if raster.line == self.start {
            self.active = true;
        }
        reload
    }

    const fn control(&mut self, raster: Raster, reg: u16, value: u16) {
        self.compare(raster);
        if reg & 2 == 0 {
            self.start = (self.start & 256) | (value >> 8);
        } else {
            self.start = (self.start & 255) | ((value & 4) << 6);
            self.stop = (value >> 8) | ((value & 2) << 7);
        }
        self.compare(raster);
    }
}

#[derive(Clone, Copy, Default)]
pub struct Sprites {
    channels: [Channel; 8],
    bus: SpriteBus,
}

const fn channel(reg: u16) -> usize {
    ((reg >> 3) & 7) as usize
}

impl Sprites {
    #[must_use]
    pub const fn view(&self) -> SpriteBus {
        self.bus
    }

    pub fn write(&mut self, raster: &Raster, reg: u16, value: u16) -> bool {
        match reg {
            0x120..=0x13e if reg & 1 == 0 => {
                let ptr = &mut self.channels[usize::from((reg - 0x120) / 4)].pointer;
                super::write_pointer(ptr, reg & 2 == 0, value);
            }
            0x140..=0x17a if reg & 5 == 0 => {
                self.channels[channel(reg)].control(*raster, reg, value);
            }
            _ => return false,
        }
        true
    }

    fn select(&mut self, h: u16, raster: Raster, enabled: bool) -> Option<u16> {
        // The DMAL token advances by one channel every four CCKs.
        if !(23..=53).contains(&h) || h & 1 == 0 || raster.sprites_inhibited() {
            return None;
        }
        let offset = h - 23;
        let s = &mut self.channels[usize::from(offset / 4)];
        let request = if offset & 2 == 0 {
            s.second = s.compare(raster) || s.active;
            s.second
        } else {
            core::mem::take(&mut s.second)
        };
        let base = 0x140 + 8 * (offset / 4);
        (request && enabled).then_some(base + (offset & 2) + 4 * u16::from(s.active))
    }

    /// The OCS fetch sequencer can suppress a request even on a vacant
    /// plane slot. Once granted, the RAM word still retires.
    pub fn clock(
        &mut self,
        at: Tick,
        raster: &Raster,
        control: DmaControl,
        playfield: bool,
        word: u16,
    ) {
        let retiring = self.bus.grant;
        self.bus.grant = self
            .bus
            .selected
            .filter(|_| !playfield)
            .map(|reg| SpriteGrant {
                reg,
                address: self.channels[channel(reg)].pointer,
            });
        self.bus.selected = self.select(
            Raster::horizontal(at),
            *raster,
            control.sprites() && !playfield,
        );
        self.bus.fetch = retiring.map(|grant| {
            let s = &mut self.channels[channel(grant.reg)];
            s.pointer = (grant.address + 2) & 0x7fffe;
            if grant.reg & 4 == 0 {
                s.control(*raster, grant.reg, word);
            }
            SpriteFetch { grant, data: word }
        });
    }
}
