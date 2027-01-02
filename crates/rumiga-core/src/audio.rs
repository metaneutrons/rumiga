//! Audio wiring. Paula requests a line in advance, Agnus addresses RAM and
//! the word returns through the same `AUDxDAT` input as a processor write.
use crate::{MachineState, Output, Reply, Tick, io::Io};
use rumiga_agnus::{AudioDma, CCK};
use rumiga_memory::sample;

impl Io {
    pub(crate) fn audio_register(&mut self, reg: u16, value: u16) -> Reply {
        let channel = usize::from((reg - 0x0a0) / 16);
        match reg & 15 {
            4 => self.paula.audio_length(channel, value),
            6 => self.paula.audio_period(channel, value),
            8 => self.paula.audio_volume(channel, value),
            10 => self.paula.audio_data(channel, value),
            _ => return Reply::NoSelect,
        }
        Reply::Applied
    }

    pub(crate) fn emit_audio(&mut self, at: Tick, output: &mut impl Output) {
        if !at.0.is_multiple_of(CCK) {
            return;
        }
        let levels = self.paula.audio_levels();
        for (channel, (old, new)) in self.heard.iter_mut().zip(levels).enumerate() {
            if *old != new {
                *old = new;
                output.audio(at, channel, new);
            }
        }
    }
}

impl MachineState<'_> {
    pub(crate) fn audio_tick(&mut self, now: Tick) {
        let io = &mut self.fabric.io;
        if !now.0.is_multiple_of(CCK) || io.raster.held() {
            return;
        }
        let phase = io.raster.phase(now);
        if AudioDma::samples(phase) {
            io.audio.latch(io.paula.audio_requests());
        }
        io.audio.clock(phase);
        if let Some(beat) = io.audio.view().fetch {
            let chip = &self.ram[..self.board.chip_bytes()];
            let word = sample(chip, beat.address as usize).expect("OCS Chip RAM");
            io.chip_latch = word;
            io.paula.audio_data(usize::from(beat.channel), word);
        }
    }
}
