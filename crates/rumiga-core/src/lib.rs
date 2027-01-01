//! Portable board bench. Scripted and interpreter-driven probes share one clock.
#![no_std]
#![forbid(unsafe_code)]

mod catalog;
pub use catalog::{A500, KIB, MachineConfig, ValidatedBoard};
pub use rumiga_signals::{Lanes, Tick};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    UnsupportedExpansion,
    UnsupportedPort,
    MissingEdge(rumiga_cpu::Missing),
    RomGeometry,
    RamCapacity,
    WrongRom,
    InvalidTransition,
    StaleGeneration,
    DirtyMedia,
    Late,
    Full,
    TimeOverflow,
    GenerationOverflow,
}

mod controller;
mod fabric;
mod io;
pub use io::PinsView;
mod state;

pub use controller::{Activation, Change, Generation, MachineController, Mode};
pub use fabric::{Input, Interval, Reply};
pub use state::{MachineState, Prepared};
mod boundary;
pub use boundary::{Beat, Boundary};

#[path = "cpu_bus.rs"]
pub mod probe;
