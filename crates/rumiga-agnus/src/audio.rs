//! OCS audio DMAL. `WinUAE` 877cde8b custom.cpp `process_dmal`, `handle_dmal`
//! and audio.cpp `audio_getloadpt`. Paula owns length, timing and requests.
use super::{CCK, Pal};
use rumiga_signals::{AudioRequest, Tick};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioGrant {
    pub channel: u8,
    pub address: u32,
    pub request: AudioRequest,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AudioBus {
    pub grant: Option<AudioGrant>,
    /// The address phase of the preceding CCK, now strobing RAM.
    pub fetch: Option<AudioGrant>,
}

#[derive(Clone, Copy, Default)]
pub struct AudioDma {
    location: [u32; 4],
    /// Location registers before the strobes of the preceding CCK.
    settled: [u32; 4],
    pointer: [u32; 4],
    requests: [Option<AudioRequest>; 4],
    bus: AudioBus,
}

impl AudioDma {
    #[must_use]
    pub const fn view(&self) -> AudioBus {
        self.bus
    }

    /// `AUDxLCH` and `AUDxLCL`.
    pub fn write(&mut self, reg: u16, value: u16) -> bool {
        if !matches!(reg, 0x0a0..=0x0d2) || reg & 0xd != 0 {
            return false;
        }
        let channel = usize::from((reg - 0x0a0) / 16);
        super::write_pointer(&mut self.location[channel], reg & 2 == 0, value);
        true
    }

    /// Samples arrive once per line at slot zero.
    #[must_use]
    pub const fn samples(at: Tick) -> bool {
        Pal::from_reset(at).0 == 0
    }
    pub const fn latch(&mut self, requests: [Option<AudioRequest>; 4]) {
        self.requests = requests;
    }

    /// Retire the preceding address phase, then drive at most one new one.
    /// A location strobe in the preceding CCK misses a coincident reload.
    pub fn clock(&mut self, at: Tick) {
        self.bus.fetch = self.bus.grant.take();
        if let Some(beat) = self.bus.fetch {
            let n = usize::from(beat.channel);
            self.pointer[n] = match beat.request {
                AudioRequest::Next => (beat.address + 2) & 0x7fffe,
                AudioRequest::Reload => self.settled[n],
            };
        }
        self.settled = self.location;
        let (channel, slot) = match Pal::from_reset(at).0 / CCK {
            12 => (0, 0),
            14 => (1, 1),
            16 => (2, 2),
            18 => (3, 3),
            _ => return,
        };
        self.bus.grant = self.requests[slot].take().map(|request| AudioGrant {
            channel,
            address: self.pointer[slot],
            request,
        });
    }
}
