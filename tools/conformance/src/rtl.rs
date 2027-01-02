//! CPU-free CIA and Paula pins. Each enabled Minimig clock spans four board ticks.
mod comparison;
pub use comparison::{Report, command_fixture, compare_capture};

use rumiga_cia::Cia;
use rumiga_paula::{EXTER, PORTS, Paula};
use rumiga_signals::{CCK, E_PERIOD, EPhase, Tick};

const STEP: u64 = CCK / 2;

#[derive(Clone, Copy, Default)]
enum Source {
    #[default]
    Idle,
    Tod,
    Serial,
    Flag,
}

#[derive(Clone, Copy, Default)]
struct Drive {
    source: Source,
    write: bool,
    reg: u8,
    byte: u8,
    custom: u8,
    word: u16,
}

/// One rising edge. The simulator receives only the stimulus, never the result.
pub struct Edge {
    pub name: String,
    pub tick: u64,
    pub checkpoint: bool,
    pub stimulus: String,
    pub pins: String,
}

impl std::fmt::Display for Edge {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "{} {} {} {}",
            self.name,
            u8::from(self.checkpoint),
            self.stimulus,
            self.pins
        )
    }
}

struct Bench<'a> {
    name: String,
    exter: bool,
    cia: Cia,
    paula: Paula,
    tick: u64,
    last_read: u8,
    rows: &'a mut Vec<Edge>,
}

impl<'a> Bench<'a> {
    fn new(rows: &'a mut Vec<Edge>, name: &str, exter: bool) -> Self {
        Self {
            name: name.into(),
            exter,
            cia: Cia::default(),
            paula: Paula::default(),
            tick: 0,
            last_read: 0,
            rows,
        }
    }

    fn clock(&mut self, d: Drive, checkpoint: bool) {
        for _ in 0..STEP {
            self.tick += 1;
            self.paula.tick();
            self.cia.tick(EPhase::at(Tick(self.tick)));
            self.connect();
        }
        match d.source {
            Source::Idle => (),
            Source::Tod => assert!(self.cia.tod_pulse(Tick(self.tick))),
            Source::Serial => self.cia.receive_serial_byte(0x55),
            Source::Flag => self.cia.flag(),
        }
        if d.write {
            assert!(self.cia.write(d.reg, d.byte));
        } else if d.reg != 0 {
            self.last_read = self.cia.read(d.reg).unwrap();
        }
        self.connect();
        match d.custom {
            0x9a => self.paula.intena(d.word),
            0x9c => self.paula.intreq(d.word),
            0 => {}
            _ => unreachable!(),
        }
        let byte = |reg| self.cia.peek(reg).unwrap();
        self.rows.push(Edge {
            name: self.name.clone(),
            tick: self.tick,
            checkpoint,
            stimulus: format!(
                "{} {} {} {} {} {} {} {}",
                self.tick,
                u8::from(self.exter),
                d.source as u8,
                u8::from(d.write),
                d.reg,
                d.byte,
                d.custom,
                d.word
            ),
            pins: format!(
                "{:02x} {:02x}{:02x}{:02x} {:02x} {} {:04x} {:04x} {}",
                self.last_read,
                byte(10),
                byte(9),
                byte(8),
                self.cia.icr(),
                u8::from(self.cia.irq()),
                self.paula.enabled(),
                self.paula.requests(),
                self.paula.level()
            ),
        });
    }

    const fn connect(&mut self) {
        let irq = self.cia.irq();
        self.paula.external(irq && !self.exter, irq && self.exter);
    }

    fn drive(&mut self, d: Drive) {
        // Fixed intervals from the stimulus, independent of both responses.
        let periods = match d.source {
            Source::Tod => 20,
            Source::Serial | Source::Flag => 4,
            Source::Idle => 1,
        };
        let cycles = periods * E_PERIOD / STEP;
        self.clock(d, false);
        for i in 1..cycles {
            self.clock(Drive::default(), i + 1 == cycles);
        }
    }

    fn write(&mut self, reg: u8, byte: u8) {
        self.drive(Drive {
            reg,
            byte,
            write: true,
            ..Drive::default()
        });
    }

    fn read(&mut self, reg: u8) {
        self.drive(Drive {
            reg,
            ..Drive::default()
        });
    }

    fn paula(&mut self, custom: u8, word: u16) {
        self.drive(Drive {
            custom,
            word,
            ..Drive::default()
        });
    }

    fn pulse(&mut self) {
        self.drive(Drive {
            source: Source::Tod,
            ..Drive::default()
        });
    }

    fn counter(&mut self, alarm: bool, value: u32) {
        self.write(15, if alarm { 0x80 } else { 0 });
        let [lo, mid, hi, _] = value.to_le_bytes();
        self.write(10, hi);
        self.write(9, mid);
        self.write(8, lo);
    }

    fn acknowledge(&mut self, line: u16, held: bool) {
        if held {
            self.paula(0x9c, line);
            self.read(13);
        } else {
            self.read(13);
            self.paula(0x9c, line);
        }
    }
}

fn acknowledgements(rows: &mut Vec<Edge>) {
    for (route, line) in [("ports", PORTS), ("exter", EXTER)] {
        for (prior, first) in [("cia", false), ("paula", true)] {
            for (ack, held) in [("cia", false), ("paula", true)] {
                let name = format!("{route}-{prior}-{ack}");
                let mut b = Bench::new(rows, &name, line == EXTER);
                b.counter(true, 1);
                b.counter(false, 0);
                b.write(13, 0x84);
                b.pulse();
                b.acknowledge(line, first);
                b.paula(0x9c, line);
                b.paula(0x9a, 0xc000 | line);
                b.counter(true, 2);
                b.write(15, 0);
                b.pulse();
                b.acknowledge(line, held);
                b.read(13);
                b.paula(0x9c, line);
            }
        }
    }
}

fn counters(rows: &mut Vec<Edge>) {
    for (name, write) in [("count", false), ("count-ddra", true)] {
        let mut b = Bench::new(rows, name, false);
        b.counter(true, 2);
        b.counter(false, 0);
        b.drive(Drive {
            source: Source::Tod,
            write,
            reg: if write { 2 } else { 0 },
            ..Drive::default()
        });
        b.read(8);
        b.read(13);
    }
    let mut b = Bench::new(rows, "masked", false);
    b.counter(true, 1);
    b.counter(false, 0);
    b.pulse();
    b.write(13, 0x84);
    b.read(13);
    b.read(13);

    let mut b = Bench::new(rows, "carry", false);
    b.counter(true, 0x1000);
    b.counter(false, 0x1fff);
    b.pulse();
    b.read(13);

    let mut b = Bench::new(rows, "latch", false);
    b.counter(true, 2);
    b.counter(false, 0xff_ffff);
    b.read(10);
    b.pulse();
    b.read(9);
    b.read(8);
    b.read(8);
    b.write(10, 1);
    b.pulse();
    b.write(8, 3);
    b.pulse();
    b.read(8);
}

/// Deterministic reset-to-end records, including transient states.
/// # Panics
/// An invalid fixture access or overlapping TOD pulse invalidates the run.
#[must_use]
pub fn traces() -> Vec<Edge> {
    let mut rows = Vec::new();
    acknowledgements(&mut rows);
    counters(&mut rows);
    for (name, source, mask) in [("serial", Source::Serial, 8), ("flag", Source::Flag, 16)] {
        let mut b = Bench::new(&mut rows, name, false);
        b.paula(0x9a, 0xc000 | PORTS);
        b.write(13, 0x80 | mask);
        b.drive(Drive {
            source,
            ..Drive::default()
        });
        b.acknowledge(PORTS, false);
        b.read(13);
    }
    let mut b = Bench::new(&mut rows, "priority", false);
    b.paula(0x9a, 0xbfff);
    b.paula(0x9c, 0xbfff);
    b.paula(0x9a, 0xc000);
    for clear in [0x2000, 0x1800, 0x0780, 0x70, 8, 7] {
        b.paula(0x9c, clear);
    }
    rows
}
