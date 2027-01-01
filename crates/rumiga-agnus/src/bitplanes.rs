//! PAL OCS playfield sequencer. `WinUAE` 877cde8b custom.cpp
//! `check_bpl_vdiw`, `decide_bpl`, `generate_bpl` and `bitplane_rga_ptmod`.
use super::{DmaControl, Raster};
use rumiga_signals::Tick;

/// Plane numbers on the bus are one-based, as on BPL1DAT through BPL6DAT.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Selection {
    pub plane: u8,
    pub modulo: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Grant {
    pub plane: u8,
    pub address: u32,
    pub modulo: i16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Fetch {
    pub plane: u8,
    pub address: u32,
    pub data: u16,
}

/// Three simultaneous stages, one CCK apart.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct BitplaneBus {
    pub selected: Option<Selection>,
    pub grant: Option<Grant>,
    pub fetch: Option<Fetch>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Running,
    Stopping,
    Final,
}

#[derive(Clone, Copy, Default)]
pub struct Bitplanes {
    pointers: [u32; 6],
    modulo: [i16; 2],
    vertical: [u8; 2],
    inside: bool,
    start: u16,
    stop: u16,
    next_stop: Option<u16>,
    mode: u16,
    next_mode: [Option<u16>; 2],
    enabled: bool,
    limited: bool,
    phase: Phase,
    cycle: u8,
    bus: BitplaneBus,
}

impl Bitplanes {
    #[must_use]
    pub fn running(&self) -> bool {
        self.phase != Phase::Idle
    }

    #[must_use]
    pub const fn view(&self) -> BitplaneBus {
        self.bus
    }

    /// The horizontal DIW edges affect display, not Agnus fetches.
    pub fn write(&mut self, reg: u16, value: u16) -> bool {
        match reg {
            0x08e | 0x090 => self.vertical[usize::from(reg == 0x090)] = value.to_be_bytes()[0],
            // At the next comparison DDFSTRT matches neither value,
            // while DDFSTOP still matches the previous value.
            0x092 => self.start = value & 0xfc,
            0x094 => self.next_stop = Some(value & 0xfc),
            0x0e0..=0x0f6 if reg & 1 == 0 => {
                let ptr = &mut self.pointers[usize::from((reg - 0xe0) >> 2)];
                super::write_pointer(ptr, reg & 2 == 0, value);
            }
            0x100 => self.next_mode[1] = Some(value),
            0x108 | 0x10a => self.modulo[usize::from(reg == 0x10a)] = (value & !1).cast_signed(),
            _ => return false,
        }
        true
    }

    fn select(&mut self, enabled: bool) -> Option<Selection> {
        if self.phase == Phase::Idle {
            return None;
        }
        let cycle = self.cycle;
        let hires = self.mode & 0x8000 != 0;
        let count = (self.mode >> 12) & 7;
        let (plane, limit) = if hires {
            (
                [4, 2, 3, 1][usize::from(cycle & 3)],
                if count > 4 { 0 } else { count },
            )
        } else {
            (
                [8, 4, 6, 2, 7, 3, 5, 1][usize::from(cycle)],
                if count == 7 { 4 } else { count },
            )
        };
        let modulo = self.phase == Phase::Final && (!hires || cycle >= 4);
        self.cycle = (cycle + 1) & 7;
        if self.cycle == 0 {
            self.phase = match self.phase {
                Phase::Final => {
                    self.limited = true;
                    Phase::Idle
                }
                Phase::Stopping => Phase::Final,
                other => other,
            };
        }
        (enabled && u16::from(plane) <= limit).then_some(Selection { plane, modulo })
    }

    fn compare(&mut self, h: u16, raster: &Raster) {
        let line = raster.line;
        let [first, last] = self.vertical;
        let end = u16::from(last) | if last < 128 { 0x100 } else { 0 };
        if line == end || line == raster.lines() - 1 {
            self.inside = false;
        } else if line == u16::from(first) {
            self.inside = true;
        }

        if h == 0x18 {
            self.limited = false;
        }
        if !self.enabled || !self.inside {
            self.phase = Phase::Idle;
        } else if (h == self.stop || h == 0xd7) && self.phase == Phase::Running {
            self.phase = Phase::Stopping;
        } else if h & 1 != 0 && h == self.start && !self.limited && self.phase == Phase::Idle {
            self.phase = Phase::Running;
            self.cycle = 0;
        }
        self.start |= 1;
        if let Some(value) = self.next_stop.take() {
            self.stop = value;
        }
    }

    /// Sample RAM for the previous grant, latch the previous selection's
    /// address and modulo, then generate the next request. Disabling DMA
    /// cannot cancel an in-flight bus transfer.
    pub fn clock(&mut self, at: Tick, raster: &Raster, control: DmaControl, word: u16) {
        if let Some(mode) = self.next_mode[0] {
            self.mode = mode;
        }
        self.next_mode = [self.next_mode[1], None];
        let retiring = self.bus.grant;
        self.bus.grant = self.bus.selected.map(|selection| {
            let index = usize::from(selection.plane - 1);
            Grant {
                plane: selection.plane,
                address: self.pointers[index],
                modulo: if selection.modulo {
                    self.modulo[index & 1]
                } else {
                    0
                },
            }
        });
        self.bus.fetch = retiring.map(|grant| {
            let Grant {
                plane,
                address,
                modulo,
            } = grant;
            self.pointers[usize::from(plane - 1)] =
                (address + 2).wrapping_add_signed(i32::from(modulo)) & 0x7fffe;
            Fetch {
                plane,
                address,
                data: word,
            }
        });
        self.bus.selected = self.select(control.bitplanes());
        self.compare(Raster::horizontal(at), raster);
        self.enabled = control.bitplanes();
    }
}
