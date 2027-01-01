//! OCS disk DMAL. `WinUAE` 877cde8b custom.cpp `handle_dmal`, `dmal_emu_disk`
//! and disk.cpp `DSKLEN_2`, `disk_dmal`. Addresses are byte addresses.
use super::{CCK, Pal};
use DiskDirection::{Read, Write};
use rumiga_signals::{DiskDirection, Tick};

#[derive(Default, Clone, Copy)]
pub struct DiskDma {
    control: u16,
    last: u16,
    pointer: u32,
    remaining: u16,
    direction: Option<DiskDirection>,
    requests: u8,
    pending: Option<Beat>,
    occupied: bool,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Beat {
    pub slot: u8,
    pub address: u32,
    pub direction: DiskDirection,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Abort,
    Arm,
    Reload,
    Start,
}

impl DiskDma {
    #[must_use]
    pub const fn control(self) -> u16 {
        self.control
    }
    #[must_use]
    pub const fn enabled(self) -> bool {
        self.control & 0x210 == 0x210
    }
    #[must_use]
    pub const fn direction(self) -> Option<DiskDirection> {
        self.direction
    }
    #[must_use]
    pub const fn remaining(self) -> u16 {
        self.remaining
    }
    #[must_use]
    pub const fn address(self) -> u32 {
        self.pointer
    }
    #[must_use]
    pub const fn pending(self) -> Option<Beat> {
        self.pending
    }

    pub const fn dmacon(&mut self, v: u16) {
        if v & 0x8000 != 0 {
            self.control |= v & 0x7ff;
        } else {
            self.control &= !v;
        }
    }
    pub const fn pointer(&mut self, high: bool, v: u16) {
        if high {
            self.pointer = (self.pointer & 0xffff) | (((v & 7) as u32) << 16);
        } else {
            self.pointer = (self.pointer & 0x70000) | ((v & 0xfffe) as u32);
        }
    }
    pub const fn stop(&mut self) {
        self.remaining = 0;
        self.direction = None;
        self.requests = 0;
        self.pending = None;
    }
    pub const fn length(&mut self, v: u16) -> Command {
        let pair = v & self.last;
        self.last = v;
        if v & 0x8000 == 0 {
            self.stop();
            return Command::Abort;
        }
        self.remaining = v & 0x3fff;
        if pair & 0x8000 == 0 {
            return Command::Arm;
        }
        if matches!(self.direction, Some(Read)) && v & 0x4000 == 0 {
            return Command::Reload;
        }
        self.direction = Some(if pair & 0x4000 == 0 { Read } else { Write });
        self.pending = None;
        self.requests = 0;
        Command::Start
    }
    /// Serial words, including queued words that have not reached RAM.
    pub const fn counted(&mut self) {
        self.remaining = self.remaining.saturating_sub(1);
    }
    /// Sample FIFO occupancy once at the line strobe. Read requests occupy
    /// the trailing slots. Writes fetch into the leading free slots.
    pub fn grant(&mut self, at: Tick, used: u8) -> Option<Beat> {
        let h = Pal::from_reset(at).0 / CCK;
        let direction = self.direction?;
        if h == 0 {
            let filled = used.min(3);
            self.requests = match direction {
                Read => (7 << (3 - filled)) & 7,
                Write => (1 << (3 - filled).min(self.remaining.min(3) as u8)) - 1,
            };
        }
        let slot = match h {
            6 => 0,
            8 => 1,
            10 => 2,
            _ => return None,
        };
        if !self.enabled() || self.requests & (1 << slot) == 0 || self.pending.is_some() {
            return None;
        }
        self.requests &= !(1 << slot);
        let beat = Beat {
            slot,
            address: self.pointer,
            direction,
        };
        self.pending = Some(beat);
        Some(beat)
    }
    /// After an accepted read, the last slot can close the block with a
    /// single late word left behind. `WinUAE` 877cde8b disk.cpp DSKDATR.
    #[must_use]
    pub const fn read_complete(&self, slot: u8, depth: u8) -> bool {
        self.remaining == 0 && (depth == 0 || (slot == 2 && depth == 1))
    }

    /// The data phase, one CCK after DMAL grant, occupies the chip slot.
    #[must_use]
    pub const fn occupied(self) -> bool {
        self.occupied
    }
    /// Consume a reservation at the following data phase only.
    pub const fn retire(&mut self) -> Option<Beat> {
        self.occupied = self.pending.is_some();
        if let Some(beat) = self.pending.take() {
            self.pointer = (beat.address + 2) & 0x7fffe;
            return Some(beat);
        }
        None
    }
}
