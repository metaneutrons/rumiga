//! Controlled CPU port for synthetic programs. This does not advertise an
//! EC020 socket on an A500 or implement the rest of the A1200 motherboard.
use crate::{Error, Input, Lanes, MachineState, Reply, Tick};
use rumiga_agnus::{CCK, Owner, Pal};
pub use rumiga_cpu::{Access, Edge, Kind, Model, Step, Width};
use rumiga_cpu::{Cpu, Pins};
use rumiga_gary::{Select, decode};

#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub model: Model,
    pub operand: u32,
    pub copper: bool,
    pub ipl: Option<(Tick, u8)>,
}
impl Probe {
    #[must_use]
    pub const fn new(model: Model, operand: u32) -> Self {
        Self {
            model,
            operand,
            copper: false,
            ipl: None,
        }
    }
}

/// A bounded diagnostic sink. Saturation is reported without stopping time.
#[derive(Clone)]
pub struct Trace {
    records: [(Tick, Edge); 128],
    used: usize,
    overflow: bool,
}
impl Default for Trace {
    fn default() -> Self {
        Self {
            records: [(Tick(0), Edge::Sample(0)); 128],
            used: 0,
            overflow: false,
        }
    }
}
impl Trace {
    pub const fn clear(&mut self) {
        self.used = 0;
        self.overflow = false;
    }
    #[must_use]
    pub fn events(&self) -> &[(Tick, Edge)] {
        &self.records[..self.used]
    }
    #[must_use]
    pub const fn overflowed(&self) -> bool {
        self.overflow
    }
}
#[derive(Clone)]
pub(crate) struct Engine {
    cpu: Cpu,
    config: Probe,
    failed: bool,
}

struct Port<'s, 'a> {
    machine: &'s mut MachineState<'a>,
    config: Probe,
    trace: &'s mut Trace,
    fault: Option<Error>,
}

impl MachineState<'_> {
    pub(crate) fn connect(&mut self, config: Probe, trace: &mut Trace) -> Result<Tick, Error> {
        if self.engine.is_some() || self.fabric.busy() {
            return Err(Error::InvalidTransition);
        }
        let mut port = Port {
            machine: self,
            config,
            trace,
            fault: None,
        };
        let cpu = Cpu::reset(&mut port, config.model, config.operand);
        let fault = port.fault;
        self.engine = Some(Engine {
            cpu,
            config,
            failed: fault.is_some(),
        });
        if let Some(error) = fault {
            return Err(error);
        }
        Ok(self.fabric.now)
    }
    pub(crate) fn cpu_step(&mut self, trace: &mut Trace) -> Result<Step, Error> {
        let mut engine = self.engine.take().ok_or(Error::InvalidTransition)?;
        let result = if engine.failed {
            Err(Error::InvalidTransition)
        } else {
            let mut port = Port {
                machine: self,
                config: engine.config,
                trace,
                fault: None,
            };
            let step = engine.cpu.step(&mut port);
            port.fault
                .map_or_else(|| step.map_err(Error::MissingEdge), Err)
        };
        engine.failed = result.is_err();
        self.engine = Some(engine);
        result
    }
}

impl Port<'_, '_> {
    fn drive_word(&mut self, address: u32, write: Option<(Lanes, u16)>) -> u16 {
        if self.fault.is_some() {
            return 0;
        }
        let pins = write.map_or(Input::Read(address), |(lanes, value)| {
            Input::Write(address, lanes, value)
        });
        match self.machine.apply(pins) {
            Reply::Data(value) => value,
            Reply::Applied => 0,
            _ => {
                self.fault = Some(Error::UnsupportedPort);
                0
            }
        }
    }

    fn transfer(&mut self, a: Access) -> u32 {
        let writing = a.kind == Kind::Write;
        let [b0, b1, b2, b3] = a.value.to_be_bytes();
        let lower = u16::from_be_bytes([b2, b3]);
        match a.width {
            Width::Byte => {
                let high = a.addr.is_multiple_of(2);
                let lanes = if high { Lanes::Upper } else { Lanes::Lower };
                let data = self.drive_word(
                    a.addr & !1,
                    writing.then_some((lanes, u16::from_be_bytes([b3, b3]))),
                );
                u32::from(data.to_be_bytes()[usize::from(!high)])
            }
            Width::Word => {
                u32::from(self.drive_word(a.addr, writing.then_some((Lanes::Both, lower))))
            }
            Width::Long => {
                let hi = self.drive_word(
                    a.addr,
                    writing.then_some((Lanes::Both, u16::from_be_bytes([b0, b1]))),
                );
                let lo = self.drive_word(
                    a.addr.wrapping_add(2),
                    writing.then_some((Lanes::Both, lower)),
                );
                u32::from(hi) << 16 | u32::from(lo)
            }
        }
    }

    fn chip_address(&mut self, addr: u32) {
        self.idle(CCK);
        // Re-evaluate the *current* slot after every wait, never predict a line.
        while self.fault.is_none() {
            let phase = Pal::from_reset(self.now());
            if Pal::owner(phase, self.config.copper) == Owner::Cpu {
                break;
            }
            self.idle(CCK);
        }
        self.observe(Edge::Grant(addr));
    }
}

impl Pins for Port<'_, '_> {
    fn idle(&mut self, dt: u64) {
        if self.fault.is_none() {
            self.fault = self.machine.advance(dt).err();
        }
    }
    fn now(&self) -> Tick {
        self.machine.fabric.now
    }
    fn level(&self) -> u8 {
        self.config
            .ipl
            .filter(|(tick, _)| self.now() >= *tick)
            .map_or(0, |(_, lvl)| lvl)
    }
    fn observe(&mut self, edge: Edge) {
        // The synchronous interpreter can still call back while unwinding
        // a rejected step. Never report a completion after the first error.
        if self.fault.is_some() {
            return;
        }
        let now = self.now();
        if let Some(slot) = self.trace.records.get_mut(self.trace.used) {
            *slot = (now, edge);
            self.trace.used += 1;
        } else {
            self.trace.overflow = true;
        }
    }
    fn access(&mut self, a: Access) -> u32 {
        if self.fault.is_some() {
            return 0;
        }
        if a.width != Width::Byte && !a.addr.is_multiple_of(2) {
            self.fault = Some(Error::UnsupportedPort);
            return 0;
        }
        if a.kind == Kind::Vector {
            // The benchmark origin is after reset vector load. Both reads
            // are visible without adding an invented reset delay.
            return self.transfer(Access {
                addr: 0xfc_0000 + a.addr,
                ..a
            });
        }
        let chip = matches!(
            decode(
                a.addr,
                self.machine.fabric.overlay,
                self.machine.board.expanded()
            ),
            Some(Select::Chip(_) | Select::Slow(_))
        );
        if chip {
            self.chip_address(a.addr);
        } else if self.config.model == Model::M68000 {
            self.idle(CCK);
        }
        if self.fault.is_some() {
            return 0;
        }
        let data = self.transfer(a);
        self.observe(Edge::Strobe(
            a.addr,
            if a.kind == Kind::Write { a.value } else { data },
        ));
        self.idle(if chip || self.config.model == Model::M68000 {
            CCK
        } else {
            6
        });
        data
    }
}
