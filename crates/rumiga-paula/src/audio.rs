//! Audio channel sequencers. HRM 3rd ed., chapter 5, audio state machine.
//! Sequence and modulation follow `WinUAE` 877cde8b audio.cpp, without its
//! host speed workarounds. `AUDxDAT` and `AUDxIR` share an input register of
//! one CCK, and a request reaches INTREQ one CCK after its transition. A500
//! photographs of the vAmigaTS audio timing disks decide both delays, see
//! finding AUDIO-005.
use super::{Paula, set_clear};
use rumiga_signals::AudioRequest;

pub const CHANNELS: usize = 4;
const AUDIO_IRQ: u16 = 1 << 7;
const DMA_MASTER: u16 = 1 << 9;

/// Digital channel output. The 64-step pulse width modulation and the analog
/// filters belong to the host. A channel attached as modulator outputs zero.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AudioLevel {
    pub sample: i8,
    pub volume: u8,
}

// HRM states 000, 001, 101, 010 and 011 in this order.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum State {
    #[default]
    Idle,
    FirstWord,
    SecondWord,
    High,
    Low,
}

#[derive(Clone, Copy, Default)]
struct Channel {
    state: State,
    data: u16,
    buffer: u16,
    sample: i8,
    length: u16,
    remaining: u16,
    period: u16,
    volume: u8,
    /// Color clocks until the current byte ends.
    timer: u32,
    /// `AUDxDAT` as strobed in the preceding CCK.
    input: Option<u16>,
    request: Option<AudioRequest>,
    /// A reload joins the request latch one CCK after its decision.
    reload_next: bool,
    /// The block ended. Interrupt when its last word moves to the buffer.
    block_irq: bool,
}

impl Channel {
    const fn cycles(&self) -> u32 {
        if self.period == 0 {
            1 << 16
        } else {
            self.period as u32
        }
    }

    const fn playing(&self) -> bool {
        matches!(self.state, State::High | State::Low)
    }

    const fn output(&mut self, state: State) {
        let [high, low] = self.buffer.to_be_bytes();
        self.sample = if matches!(state, State::High) {
            high.cast_signed()
        } else {
            low.cast_signed()
        };
        self.state = state;
        self.timer = self.cycles();
    }

    const fn stop(&mut self) {
        self.state = State::Idle;
        self.timer = 0;
    }

    const fn count(&mut self) {
        self.remaining = if self.remaining == 1 {
            self.length
        } else {
            self.remaining.wrapping_sub(1)
        };
    }

    // The final word of a block asks Agnus to reload the pointer.
    const fn demand(&mut self) {
        if self.remaining == 1 {
            self.reload_next = true;
        } else {
            self.request = Some(match self.request {
                Some(AudioRequest::Reload) => AudioRequest::Reload,
                _ => AudioRequest::Next,
            });
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Audio {
    channels: [Channel; CHANNELS],
    control: u16,
    /// Requests on their way to INTREQ.
    due: u16,
    /// INTREQ one CCK ago.
    requests: u16,
}

const fn volume(value: u16) -> u8 {
    let level = value.to_le_bytes()[0] & 127;
    if level > 64 { 64 } else { level }
}

impl Paula {
    /// A running byte keeps its length. The next one uses the new period.
    /// # Panics
    /// Channel must be in 0..4, as for every audio register.
    pub const fn audio_period(&mut self, channel: usize, value: u16) {
        self.audio.channels[channel].period = value;
    }

    /// Seven bits with bit six forcing full volume.
    /// See `WinUAE` 877cde8b audio.cpp `update_volume`.
    /// # Panics
    /// Channel must be in 0..4.
    pub const fn audio_volume(&mut self, channel: usize, value: u16) {
        self.audio.channels[channel].volume = volume(value);
    }

    /// The word count reaches the sequencer at the next block start.
    /// # Panics
    /// Channel must be in 0..4.
    pub const fn audio_length(&mut self, channel: usize, value: u16) {
        self.audio.channels[channel].length = value;
    }

    /// Paula keeps its own copy of the channel enables and DMAEN.
    pub fn dmacon(&mut self, command: u16) {
        let old = self.audio.control;
        self.audio.control = set_clear(old, command) & (DMA_MASTER | 15);
        if old != self.audio.control {
            for n in 0..CHANNELS {
                self.advance_audio(n, false, false);
            }
        }
    }

    const fn audio_dma(&self, n: usize) -> bool {
        self.audio.control & DMA_MASTER != 0 && self.audio.control & (1 << n) != 0
    }

    /// `AUDxDAT`, written by the processor, the Copper or Agnus.
    /// # Panics
    /// Channel must be in 0..4.
    pub const fn audio_data(&mut self, channel: usize, value: u16) {
        let dma = self.audio_dma(channel);
        let c = &mut self.audio.channels[channel];
        c.input = Some(value);
        c.block_irq |= dma && c.playing() && c.remaining == 1;
    }

    /// Transfer the four request latches at the line strobe.
    pub fn audio_requests(&mut self) -> [Option<AudioRequest>; CHANNELS] {
        self.audio.channels.each_mut().map(|c| c.request.take())
    }

    #[must_use]
    pub fn audio_levels(&self) -> [AudioLevel; CHANNELS] {
        core::array::from_fn(|n| {
            let c = &self.audio.channels[n];
            let attached = self.adkconr() & (0x11 << n) != 0;
            AudioLevel {
                sample: if attached { 0 } else { c.sample },
                volume: c.volume,
            }
        })
    }

    /// One color clock. Independent of the raster, including external sync.
    pub fn audio_clock(&mut self) {
        let due = core::mem::take(&mut self.audio.due);
        self.request |= due;
        self.pin_request |= due;
        for n in 0..CHANNELS {
            let c = &mut self.audio.channels[n];
            if core::mem::take(&mut c.reload_next) {
                c.request = Some(AudioRequest::Reload);
            }
            if let Some(word) = c.input.take() {
                c.data = word;
                if !c.playing() {
                    self.advance_audio(n, true, false);
                    continue;
                }
                if self.audio_dma(n) {
                    self.audio.channels[n].count();
                }
            }
            let c = &mut self.audio.channels[n];
            if c.timer != 0 {
                c.timer -= 1;
                if c.timer == 0 {
                    self.advance_audio(n, false, true);
                }
            }
        }
        self.audio.requests = self.request;
    }

    const fn audio_pending(&self, n: usize) -> bool {
        self.audio.requests & (AUDIO_IRQ << n) != 0
    }

    const fn audio_interrupt(&mut self, n: usize) {
        self.audio.due |= AUDIO_IRQ << n;
    }

    // Move the holding word to the output buffer or to the next channel.
    // Attached channel 3 has no target and its buffer never changes.
    fn load_audio(&mut self, n: usize, period: bool) {
        let attach = self.adkconr() >> n;
        let word = self.audio.channels[n].data;
        if attach & 1 == 0 && !period {
            self.audio.channels[n].buffer = word;
        } else if let Some(target) = self.audio.channels.get_mut(n + 1) {
            if period {
                target.period = word;
            } else {
                target.volume = volume(word);
            }
        }
    }

    fn advance_audio(&mut self, n: usize, word: bool, ended: bool) {
        let dma = self.audio_dma(n);
        let attach = self.adkconr() >> n;
        let period = attach & 0x10 != 0;
        // Period modulation alone consumes its words at the high byte.
        let consumes = attach & 1 != 0 || !period;
        match self.audio.channels[n].state {
            State::Idle if dma => {
                let c = &mut self.audio.channels[n];
                c.state = State::FirstWord;
                c.remaining = c.length;
                c.request = Some(AudioRequest::Reload);
                if core::mem::take(&mut c.block_irq) {
                    self.audio_interrupt(n);
                }
            }
            State::Idle if word && !self.audio_pending(n) => {
                self.audio_interrupt(n);
                self.load_audio(n, false);
                self.audio.channels[n].output(State::High);
            }
            State::FirstWord | State::SecondWord if !dma => self.audio.channels[n].stop(),
            State::FirstWord if word => {
                self.audio_interrupt(n);
                let c = &mut self.audio.channels[n];
                c.demand();
                if c.remaining != 1 {
                    c.count();
                }
                c.state = State::SecondWord;
            }
            State::SecondWord if word => {
                self.load_audio(n, false);
                let c = &mut self.audio.channels[n];
                if consumes {
                    c.demand();
                }
                c.output(State::High);
            }
            State::High if ended => {
                if period {
                    self.load_audio(n, true);
                    self.finish_word(n, dma);
                }
                self.audio.channels[n].output(State::Low);
            }
            State::Low if ended => {
                // An unserved request ends direct output without a new one.
                if !dma && self.audio_pending(n) {
                    self.audio.channels[n].stop();
                } else {
                    if consumes {
                        self.finish_word(n, dma);
                    }
                    self.load_audio(n, false);
                    self.audio.channels[n].output(State::High);
                }
            }
            _ => {}
        }
    }

    // DMA interrupts once per block, direct output once per word.
    const fn finish_word(&mut self, n: usize, dma: bool) {
        let c = &mut self.audio.channels[n];
        if dma {
            c.demand();
            if !c.block_irq {
                return;
            }
            c.block_irq = false;
        }
        self.audio_interrupt(n);
    }
}
