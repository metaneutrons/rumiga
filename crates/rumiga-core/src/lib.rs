//! Portable board bench. No CPU, chipset timing or boot support yet.
#![no_std]
#![forbid(unsafe_code)]

mod catalog;
pub use catalog::{A500, KIB, MachineConfig, ValidatedBoard};
pub use rumiga_signals::{Lanes, Tick};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Error {
    UnsupportedExpansion,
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
mod state;

pub use controller::{Activation, Change, Generation, MachineController, Mode};
pub use fabric::{Input, Interval, Reply};
pub use state::{MachineState, Prepared};
