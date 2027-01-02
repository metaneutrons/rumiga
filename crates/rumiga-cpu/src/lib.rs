//! Portable CPU-side adapter. The board owns the physical address map.
#![no_std]
#![forbid(unsafe_code)]
use m68k::{CpuCore, CpuType, NoOpHleHandler, StepResult};
use rumiga_signals::Tick;
mod bridge;
mod stream;
use bridge::Bridge;
use stream::Stream;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Model {
    M68000,
    Ec020 { cache: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Vector,
    Fetch,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Width {
    Byte,
    Word,
    Long,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Access {
    pub kind: Kind,
    pub addr: u32,
    pub width: Width,
    pub value: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Request(Access),
    CacheHit(u32),
    Sample(u8),
    Hold(u8),
    Acknowledge(u8),
    Internal(u32),
    Grant(u32),
    Strobe(u32, u32),
    Ready(u32),
}

/// The fabric advances time synchronously, including any waits. Each request
/// has exactly one completion before the next request can be issued.
pub trait Pins {
    fn now(&self) -> Tick;
    fn idle(&mut self, ticks: u64);
    fn access(&mut self, access: Access) -> u32;
    fn observe(&mut self, edge: Edge);
    fn level(&self) -> u8;
    /// STOP tests the pins at the start of its four-clock idle interval.
    fn stop_level(&self) -> u8 {
        self.level()
    }
}

#[derive(Clone)]
pub struct Cpu {
    core: CpuCore,
    model: Model,
    stream: Stream,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Step {
    pub pc: u32,
    pub end: Tick,
    pub nominal: u32,
    pub stopped: bool,
    pub d0: u32,
    pub d1: u32,
    pub sp: u32,
    pub sr: u16,
    pub next_pc: u32,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Missing {
    StreamEdge,
    Exception,
    Timing,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Registers {
    pub pc: u32,
    pub d0: u32,
    pub d1: u32,
    pub sp: u32,
    pub sr: u16,
}
impl Cpu {
    #[must_use]
    pub fn registers(&self) -> Registers {
        Registers {
            pc: self.core.pc,
            d0: self.core.d(0),
            d1: self.core.d(1),
            sp: self.core.a(7),
            sr: self.core.get_sr(),
        }
    }
    /// Bind the reset vectors, then fill the hardware instruction queue.
    /// A0 is a controlled operand pin fixture, not a power-on register claim.
    pub fn reset(pins: &mut impl Pins, model: Model, operand: u32) -> Self {
        let mut core = CpuCore::new();
        core.set_cpu_type(match model {
            Model::M68000 => CpuType::M68000,
            Model::Ec020 { .. } => CpuType::M68EC020,
        });
        let mut stream = Stream::default();
        let mut bridge = Bridge::new(pins, model, &mut stream);
        bridge.vectors = true;
        core.reset(&mut bridge);
        // Deterministic cold initialization, WinUAE 877cde8b m68k_reset2.
        // The interpreter defaults to the Musashi Z=1 convention.
        core.set_ccr(0);
        bridge.vectors = false;
        core.set_a(0, operand);
        match model {
            Model::M68000 => core.full_prefetch(&mut bridge),
            Model::Ec020 { cache } => {
                core.cacr = u32::from(cache);
                bridge.refill(core.pc);
            }
        }
        bridge.pins.observe(Edge::Ready(core.pc));
        Self {
            core,
            model,
            stream,
        }
    }

    /// Controlled second entry for testing a warm cache without rewriting RAM.
    /// # Errors
    /// Requires an EC020 port.
    pub fn refill(&mut self, pins: &mut impl Pins, address: u32) -> Result<(), Missing> {
        if self.model == Model::M68000 || !address.is_multiple_of(2) {
            return Err(Missing::StreamEdge);
        }
        self.core.pc = address;
        Bridge::new(pins, self.model, &mut self.stream).refill(address);
        pins.observe(Edge::Ready(self.core.pc));
        Ok(())
    }

    /// Run to one settled return. A stopped processor still polls its pins.
    /// # Errors
    /// Missing edges invalidate the probe. Discard its continuation.
    pub fn step(&mut self, pins: &mut impl Pins) -> Result<Step, Missing> {
        let pc = self.core.pc;
        let mut bridge = Bridge::new(pins, self.model, &mut self.stream);
        bridge.entry_mask = self.core.get_sr().to_be_bytes()[0] & 7;
        if self.core.is_stopped() {
            bridge.pins.idle(16);
            self.core.set_irq(bridge.sample_stop());
        }
        let result = self
            .core
            .step_with_hle_handler(&mut bridge, &mut NoOpHleHandler);
        let nominal = match result {
            StepResult::Ok { cycles } => u32::try_from(cycles).map_err(|_| Missing::Timing)?,
            StepResult::Stopped => 0,
            _ => return Err(Missing::Exception),
        };
        match self.model {
            Model::M68000 => {
                // Account only for a remaining internal tail. Waits are already
                // on the board clock and do not enter this subtraction.
                let tail = nominal.checked_sub(bridge.fixed).ok_or(Missing::Timing)?;
                bridge.pins.idle(u64::from(tail) * 4);
            }
            Model::Ec020 { .. } if bridge.progress != bridge::Progress::Advanced => {
                return Err(Missing::StreamEdge);
            }
            Model::Ec020 { .. } => {}
        }
        if !self.core.is_stopped() {
            bridge.pins.observe(Edge::Ready(self.core.pc));
        }
        let end = bridge.pins.now();
        let registers = self.registers();
        Ok(Step {
            pc,
            end,
            nominal,
            stopped: self.core.is_stopped(),
            d0: registers.d0,
            d1: registers.d1,
            sp: registers.sp,
            sr: registers.sr,
            next_pc: registers.pc,
        })
    }
}
