//! EC020 supervisor instruction port. The cache and all four queued words
//! survive a fence. Clock credit refers to the previous access, never a
//! second scheduler. See reference probes for the limited timing domain.
use super::{
    Edge, Kind, Model, Pins, Width,
    bridge::{Bridge, Progress},
};

#[derive(Clone, Copy)]
struct Line {
    tag: u32,
    data: u32,
}

#[derive(Clone)]
pub struct Stream {
    pub pc: u32,
    pub words: [u16; 4],
    lines: [Option<Line>; 64],
    holding: Option<Line>,
    end_slot: u64,
    overlap: u64,
}
impl Default for Stream {
    fn default() -> Self {
        Self {
            pc: 0,
            words: [0; 4],
            lines: [None; 64],
            holding: None,
            end_slot: 0,
            overlap: 0,
        }
    }
}
impl Stream {
    // WinUAE 877cde8b end_read_ce020 overlaps one CPU clock.
    pub const fn data_read(&mut self) {
        self.overlap = 2;
    }
}

impl<P: Pins> Bridge<'_, P> {
    fn fill_word(&mut self, addr: u32) -> u16 {
        let tag = addr & !3;
        let line = if let Some(line) = self.stream.holding.filter(|l| l.tag == tag) {
            line
        } else {
            let index = (tag as usize >> 2) & 63;
            let enabled = self.model == Model::Ec020 { cache: true };
            let line =
                if let Some(line) = self.stream.lines[index].filter(|l| enabled && l.tag == tag) {
                    self.pins.observe(Edge::CacheHit(tag));
                    line
                } else {
                    self.cached = false;
                    // The reference compares CCK boundaries, retaining the sub-slot
                    // residue separately. Consecutive opcode fills have a 2-clock gap.
                    if self.pins.now().0 / 8 == self.stream.end_slot {
                        self.pins.idle(4);
                    }
                    let start = self.pins.now().0 / 8;
                    let data = self.cycle(Kind::Fetch, tag, Width::Long, 0);
                    let line = Line { tag, data };
                    self.stream.end_slot = self.pins.now().0 / 8;
                    self.stream.overlap = (self.stream.end_slot - start) * 8;
                    if enabled {
                        self.stream.lines[index] = Some(line);
                    }
                    line
                };
            self.stream.holding = Some(line);
            line
        };
        let [a, b, c, d] = line.data.to_be_bytes();
        if addr & 2 == 0 {
            u16::from_be_bytes([a, b])
        } else {
            u16::from_be_bytes([c, d])
        }
    }
    fn internal_pair(&mut self) {
        let overlap = self.stream.overlap.min(4);
        self.stream.overlap -= overlap;
        self.pins.idle(4 - overlap);
    }
    pub fn refill(&mut self, pc: u32) {
        self.stream.pc = pc;
        for i in 0..4_u32 {
            self.stream.words[i as usize] = self.fill_word(pc.wrapping_add(i * 2));
        }
        self.internal_pair();
    }
    pub fn shift(&mut self, next: u32) {
        if self.progress != Progress::Waiting || next != self.stream.pc.wrapping_add(2) {
            self.progress = Progress::Invalid;
            return;
        }
        self.progress = Progress::Advanced;
        self.stream.pc = next;
        self.stream.words.rotate_left(1);
        self.stream.words[3] = self.fill_word(next.wrapping_add(6));
        self.internal_pair();
    }
}
