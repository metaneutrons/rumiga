//! Controlled CPU port for synthetic programs. This does not advertise an
//! EC020 socket on an A500 or implement the rest of the A1200 motherboard.
extern crate alloc;
use crate::{Error, Lanes, MachineState, PinsView, Reply, Tick};
use alloc::{boxed::Box, vec};
use rumiga_agnus::CCK;
pub use rumiga_cpu::{Access, Edge, Kind, Model, Registers, Step, Width};
use rumiga_cpu::{Cpu, Pins};
use rumiga_gary::{CIA_RELEASE, Select, cia_wait};

#[derive(Clone, Copy, Debug)]
pub struct Probe {
    pub model: Model,
    pub operand: u32,
    pub ipl: Option<(Tick, u8)>,
}
impl Probe {
    #[must_use]
    pub const fn new(model: Model, operand: u32) -> Self {
        Self {
            model,
            operand,
            ipl: None,
        }
    }
}

// A four-plane hires window can hold the CPU across 160 consecutive
// transfers. Allow a full PAL line of slot changes plus edge transitions.
const PIN_CHANGES: usize = 256;
// MOVEM.L can transfer 32 words plus a trailing read and prefetch.
// Each beat can emit a request, grant, strobe and IPL sample.
const CPU_EDGES: usize = 192;

/// A bounded diagnostic sink. The pin buffer is allocated at construction
/// or explicit clone. Saturation is reported without stopping time.
#[derive(Clone)]
pub struct Trace {
    records: [(Tick, Edge); CPU_EDGES],
    changes: Box<[(Tick, PinsView)]>,
    changed: usize,
    used: usize,
    overflow: bool,
    pub initial: Option<Registers>,
    /// Last Agnus vertical wrap since the trace was cleared.
    pub field_start: Option<Tick>,
    /// INTENA and INTREQ at the last tick before its DMA register write.
    pub dispatch_interrupts: Option<(u16, u16)>,
}
impl Default for Trace {
    fn default() -> Self {
        Self {
            records: [(Tick(0), Edge::Sample(0)); CPU_EDGES],
            changes: vec![(Tick(0), PinsView::default()); PIN_CHANGES].into_boxed_slice(),
            changed: 0,
            used: 0,
            overflow: false,
            initial: None,
            field_start: None,
            dispatch_interrupts: None,
        }
    }
}
impl Trace {
    pub const fn clear(&mut self) {
        self.used = 0;
        self.changed = 0;
        self.overflow = false;
        self.initial = None;
        self.field_start = None;
        self.dispatch_interrupts = None;
    }
    #[must_use]
    pub fn events(&self) -> &[(Tick, Edge)] {
        &self.records[..self.used]
    }
    #[must_use]
    pub fn changes(&self) -> &[(Tick, PinsView)] {
        &self.changes[..self.changed]
    }

    fn change(&mut self, at: Tick, old: PinsView, new: PinsView) {
        if old != new {
            if let Some(slot) = self.changes.get_mut(self.changed) {
                *slot = (at, new);
                self.changed += 1;
            } else {
                self.overflow = true;
            }
        }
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
    undriven: u16,
}

struct Port<'s, 'a, V> {
    video: V,
    machine: &'s mut MachineState<'a>,
    config: Probe,
    trace: &'s mut Trace,
    fault: Option<Error>,
    undriven: u16,
}

impl MachineState<'_> {
    pub(crate) fn connect(
        &mut self,
        config: Probe,
        trace: &mut Trace,
        video: impl FnMut(Tick, u16),
    ) -> Result<Tick, Error> {
        if self.engine.is_some() || self.fabric.busy() {
            return Err(Error::InvalidTransition);
        }
        let mut port = Port {
            video,
            machine: self,
            config,
            trace,
            fault: None,
            undriven: 0,
        };
        let cpu = Cpu::reset(&mut port, config.model, config.operand);
        let fault = port.fault;
        port.trace.initial = Some(cpu.registers());
        self.engine = Some(Engine {
            cpu,
            config,
            failed: fault.is_some(),
            undriven: port.undriven,
        });
        if let Some(error) = fault {
            return Err(error);
        }
        Ok(self.fabric.now)
    }
    pub(crate) fn cpu_step(
        &mut self,
        trace: &mut Trace,
        video: impl FnMut(Tick, u16),
    ) -> Result<Step, Error> {
        let mut engine = self.engine.take().ok_or(Error::InvalidTransition)?;
        let result = if engine.failed {
            Err(Error::InvalidTransition)
        } else {
            let mut port = Port {
                video,
                machine: self,
                config: engine.config,
                trace,
                fault: None,
                undriven: engine.undriven,
            };
            let step = engine.cpu.step(&mut port);
            engine.undriven = port.undriven;
            port.fault
                .map_or_else(|| step.map_err(Error::MissingEdge), Err)
        };
        engine.failed = result.is_err();
        self.engine = Some(engine);
        result
    }
}

impl<V: FnMut(Tick, u16)> Port<'_, '_, V> {
    fn drive_word(&mut self, select: Select, lanes: Lanes, write: Option<u16>) -> u16 {
        match self.machine.strobe_word(select, lanes, write) {
            Reply::Data(value) => value,
            Reply::NoSelect if matches!(select, Select::EmptyExtension | Select::VacantChipBus) => {
                self.undriven
            }
            // The ROM has no write enable, but Gary still terminates
            // this cycle. Retain ReadOnly for the scripted observer.
            Reply::Applied | Reply::ReadOnly => 0,
            _ => {
                self.fault = Some(Error::UnsupportedPort);
                0
            }
        }
    }

    fn transfer(&mut self, a: Access, select: Select) -> u32 {
        let writing = a.kind == Kind::Write;
        let [b0, b1, b2, b3] = a.value.to_be_bytes();
        let lower = u16::from_be_bytes([b2, b3]);
        match a.width {
            Width::Byte => {
                let high = a.addr.is_multiple_of(2);
                let lanes = if high { Lanes::Upper } else { Lanes::Lower };
                let data = self.drive_word(
                    select,
                    if matches!(select, Select::Custom(_) | Select::LocalCustom(_)) {
                        Lanes::Both
                    } else {
                        lanes
                    },
                    writing.then_some(u16::from_be_bytes([b3, b3])),
                );
                u32::from(data.to_be_bytes()[usize::from(!high)])
            }
            Width::Word => {
                u32::from(self.drive_word(select, Lanes::Both, writing.then_some(lower)))
            }
            Width::Long => {
                let Some(second) = self.machine.route(a.addr.wrapping_add(2)) else {
                    self.fault = Some(Error::UnsupportedPort);
                    return 0;
                };
                let hi = self.drive_word(
                    select,
                    Lanes::Both,
                    writing.then_some(u16::from_be_bytes([b0, b1])),
                );
                let lo = self.drive_word(second, Lanes::Both, writing.then_some(lower));
                u32::from(hi) << 16 | u32::from(lo)
            }
        }
    }

    fn sample_level(&self, stopped: bool) -> u8 {
        // M2 fixture supplies an already sampled level. A real A500 signal
        // traverses the input pipeline, including the STOP idle interval.
        self.config.ipl.map_or_else(
            || self.machine.fabric.io.level(stopped),
            |(at, lvl)| if self.now() >= at { lvl } else { 0 },
        )
    }

    fn advance(&mut self, dt: u64, strobe: Option<Select>) {
        if self.fault.is_none() {
            let mut last = self.machine.fabric.io.pins();
            self.fault = self
                .machine
                .advance_observed(dt, strobe, &mut self.video, |tick, io, interrupts| {
                    self.trace.dispatch_interrupts = Some(interrupts);
                    if tick.0.is_multiple_of(CCK) && io.raster.field_start(io.raster.phase(tick)) {
                        self.trace.field_start = Some(tick);
                    }
                    let pins = io.pins();
                    self.trace.change(tick, last, pins);
                    last = pins;
                })
                .err();
        }
    }

    fn chip_address(&mut self, addr: u32, custom: Option<Select>) {
        self.advance(CCK, custom);
        // Re-evaluate the *current* slot after every wait, never predict a line.
        while self.fault.is_none() {
            if self.machine.fabric.io.cpu_slot(self.now()) {
                break;
            }
            let wait = &mut self.machine.fabric.io.cpu_wait;
            *wait = wait.saturating_add(1);
            if custom.is_some() {
                self.machine.settle_disk_line();
            }
            self.advance(CCK, custom);
        }
        self.machine.fabric.io.cpu_wait = 0;
        self.observe(Edge::Grant(addr));
    }
}

impl<V: FnMut(Tick, u16)> Pins for Port<'_, '_, V> {
    fn idle(&mut self, dt: u64) {
        self.advance(dt, None);
    }
    fn now(&self) -> Tick {
        self.machine.fabric.now
    }
    fn level(&self) -> u8 {
        self.sample_level(false)
    }
    fn stop_level(&self) -> u8 {
        self.sample_level(true)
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
        // Cold start uses Gary overlay. Only a detached RAM fixture needs a vector alias.
        // Latch the word select before waiting for a grant or E phase.
        let address = if a.kind == Kind::Vector && !self.machine.fabric.overlay {
            0xfc_0000 + a.addr
        } else {
            a.addr
        };
        let Some(select) = self.machine.route(address) else {
            self.fault = Some(Error::UnsupportedPort);
            return 0;
        };
        if a.kind == Kind::Vector {
            return self.transfer(Access { addr: address, ..a }, select);
        }
        // A coincident line service may have to sample this strobe first.
        let strobe = (matches!(select, Select::Custom(_) | Select::LocalCustom(_))
            || a.kind == Kind::Write && crate::fabric::drive_port(select))
        .then_some(select);
        let release = match select {
            Select::CiaA(_) | Select::CiaB(_)
                if self.config.model == Model::M68000 && a.width != Width::Long =>
            {
                self.advance(cia_wait(self.now()), strobe);
                CIA_RELEASE
            }
            Select::Custom(_) | Select::LocalCustom(_)
                if self.config.model != Model::M68000
                    || a.width == Width::Long
                    || (a.width == Width::Byte && a.kind == Kind::Write) =>
            {
                self.fault = Some(Error::UnsupportedPort);
                return 0;
            }
            Select::Chip(_) | Select::Slow(_) | Select::Custom(_) => {
                self.chip_address(a.addr, strobe);
                CCK
            }
            // Unpopulated I/O including the clock still consumes a chip cycle.
            // Expansion space is on the local bus. WinUAE 877cde8b,
            // memory.cpp fill_ce_banks and cia.cpp clock_wget.
            Select::VacantChipBus
                if self.config.model == Model::M68000 && a.kind != Kind::Fetch =>
            {
                self.chip_address(a.addr, strobe);
                CCK
            }
            Select::EmptyExtension
                if self.config.model == Model::M68000 && a.kind == Kind::Read =>
            {
                self.idle(CCK);
                CCK
            }
            Select::LocalCustom(_) | Select::Rom(_) if self.config.model == Model::M68000 => {
                self.advance(CCK, strobe);
                CCK
            }
            Select::Rom(_) => 6,
            _ => {
                self.fault = Some(Error::UnsupportedPort);
                return 0;
            }
        };
        if self.fault.is_some() {
            return 0;
        }
        let before = self.machine.fabric.io.pins();
        let data = self.transfer(a, select);
        if strobe.is_some() {
            self.machine.settle_disk_line();
        }
        // WinUAE 877cde8b memory.cpp dummy_get_safe. No ROM data is
        // driven onto the open bus. Otherwise retain the prefetch word.
        if a.kind == Kind::Fetch && self.config.model == Model::M68000 {
            let [lo, hi, ..] = data.to_le_bytes();
            self.undriven = if matches!(select, Select::Rom(_)) {
                0
            } else {
                u16::from_le_bytes([lo, hi])
            };
        }
        self.trace
            .change(self.now(), before, self.machine.fabric.io.pins());
        self.observe(Edge::Strobe(
            a.addr,
            if a.kind == Kind::Write { a.value } else { data },
        ));
        self.idle(release);
        data
    }
}
