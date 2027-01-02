use super::{Access, Edge, Kind, Model, Pins, Stream, Width};
use m68k::{AddressBus, core::memory::BusFault};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Waiting,
    Advanced,
    Invalid,
}

pub struct Bridge<'a, P> {
    pub pins: &'a mut P,
    pub stream: &'a mut Stream,
    pub model: Model,
    pub fixed: u32,
    pub vectors: bool,
    pub progress: Progress,
    pub cached: bool,
    sample: Option<u8>,
    pub entry_mask: u8,
    held: bool,
}
impl<'a, P: Pins> Bridge<'a, P> {
    pub const fn new(pins: &'a mut P, model: Model, stream: &'a mut Stream) -> Self {
        Self {
            pins,
            stream,
            model,
            fixed: 0,
            vectors: false,
            progress: Progress::Waiting,
            cached: true,
            sample: None,
            entry_mask: 0,
            held: false,
        }
    }

    pub fn poll(&mut self) -> u8 {
        self.latch(self.pins.level())
    }
    pub fn sample_stop(&mut self) -> u8 {
        self.latch(self.pins.stop_level())
    }
    fn latch(&mut self, level: u8) -> u8 {
        let value = level & 7;
        self.sample = Some(value);
        self.pins.observe(Edge::Sample(value));
        value
    }

    pub fn cycle(&mut self, kind: Kind, addr: u32, width: Width, value: u32) -> u32 {
        if self.model == Model::M68000 && kind != Kind::Vector {
            self.fixed += 4;
            if !self.held {
                self.poll();
            }
        }
        let access = Access {
            kind,
            addr,
            width,
            value,
        };
        self.pins.observe(Edge::Request(access));
        self.pins.access(access)
    }
    fn split(&self, address: u32) -> bool {
        self.model == Model::M68000 || !address.is_multiple_of(4)
    }
    fn word(&mut self, kind: Kind, addr: u32) -> u16 {
        let [_, _, hi, lo] = self.cycle(kind, addr, Width::Word, 0).to_be_bytes();
        u16::from_be_bytes([hi, lo])
    }
}
impl<P: Pins> AddressBus for Bridge<'_, P> {
    fn read_byte(&mut self, address: u32) -> u8 {
        self.cycle(Kind::Read, address, Width::Byte, 0)
            .to_le_bytes()[0]
    }
    fn read_word(&mut self, address: u32) -> u16 {
        self.word(Kind::Read, address)
    }
    fn read_long(&mut self, address: u32) -> u32 {
        if self.vectors {
            return self.cycle(Kind::Vector, address, Width::Long, 0);
        }
        let value = if self.split(address) {
            let hi = self.read_word(address);
            let lo = self.read_word(address.wrapping_add(2));
            u32::from(hi) << 16 | u32::from(lo)
        } else {
            self.cycle(Kind::Read, address, Width::Long, 0)
        };
        if self.model != Model::M68000 {
            self.stream.data_read();
        }
        value
    }
    fn write_byte(&mut self, address: u32, v: u8) {
        self.cycle(Kind::Write, address, Width::Byte, v.into());
    }
    fn write_word(&mut self, address: u32, v: u16) {
        self.cycle(Kind::Write, address, Width::Word, v.into());
    }
    fn write_long(&mut self, address: u32, value: u32) {
        if self.split(address) {
            let [a, b, c, d] = value.to_be_bytes();
            self.write_word(address, u16::from_be_bytes([a, b]));
            self.write_word(address.wrapping_add(2), u16::from_be_bytes([c, d]));
        } else {
            self.cycle(Kind::Write, address, Width::Long, value);
        }
    }
    fn try_prefetch_word(&mut self, address: u32) -> Result<u16, BusFault> {
        Ok(self.word(Kind::Fetch, address))
    }
    fn read_immediate_word(&mut self, address: u32) -> u16 {
        if self.stream.pc != address {
            self.progress = Progress::Invalid;
        }
        self.stream.words[0]
    }
    fn advance_020_stream(&mut self, next: u32) {
        self.shift(next);
    }
    fn last_fetch_was_cached(&self) -> bool {
        self.cached
    }
    fn sync(&mut self, clocks: u32) {
        self.fixed += clocks;
        self.pins.observe(Edge::Internal(clocks));
        self.pins.idle(u64::from(clocks) * 4);
    }
    fn interrupt_acknowledge(&mut self, level: u8) -> u32 {
        // service_interrupt already called sync(4) for the IACK cycle.
        // This callback latches the vector at its end.
        self.pins.observe(Edge::Acknowledge(level));
        u32::MAX
    }
    fn sampled_ipl(&self) -> Option<u8> {
        self.sample
    }
    fn ipl_hold_sample(&mut self) {
        self.held = true;
        if let Some(level) = self.sample {
            self.pins.observe(Edge::Hold(level));
        }
    }
    fn ipl_poll_now(&mut self) {
        // Later bus cycles must not replace an explicit boundary sample.
        self.poll();
        self.ipl_hold_sample();
    }
    fn ipl_poll_internal(&mut self) {
        self.ipl_poll_now();
    }
    fn ipl_release_sample(&mut self) {
        self.held = false;
        self.sample = None;
    }
    fn enter_stop_68000(&mut self) -> u8 {
        self.sync(4);
        // The first wait samples the same pipeline as later waits. The
        // incoming mask still qualifies that sample (WinUAE MakeFromSR_STOP).
        // Keep the observed pins intact. The interpreter applies the new
        // SR to the qualified sample and handles the exception normally.
        let level = self.sample_stop();
        if level != 7 && level <= self.entry_mask {
            self.sample = Some(0);
        }
        4
    }
}
