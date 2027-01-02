//! Raw outputs before any host conversion.
use crate::{AudioLevel, Tick};

/// Receives machine outputs in time order. Any `FnMut(Tick, u16)` closure
/// is a video sink that ignores audio.
pub trait Output {
    /// A Hires dot with its exclusive end tick and 12-bit RGB value.
    fn video(&mut self, at: Tick, rgb: u16);
    /// A changed Paula channel. Changes at the last tick of an interval
    /// arrive when time next advances, independently of the partition.
    fn audio(&mut self, _at: Tick, _channel: usize, _level: AudioLevel) {}
}

impl<F: FnMut(Tick, u16)> Output for F {
    fn video(&mut self, at: Tick, rgb: u16) {
        self(at, rgb);
    }
}
