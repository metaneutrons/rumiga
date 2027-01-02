//! Portable board bench. Scripted and interpreter-driven probes share one clock.
#![no_std]
#![forbid(unsafe_code)]

mod catalog;
pub use catalog::{A500, KIB, MachineConfig, ValidatedBoard};
pub use rumiga_floppy::{DISK_WORDS, Drive, Medium, TRACK_WORDS};
pub use rumiga_signals::{DiskDirection, Lanes, Tick};
mod buffered;
mod disk;
pub use disk::DiskView;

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
    DiskCapacity,
    DiskPosition,
    DriveOccupied,
    DriveEmpty,
    Late,
    Full,
    TimeOverflow,
    GenerationOverflow,
}

mod audio;
mod controller;
mod fabric;
mod io;
mod keyboard;
mod output;
mod ports;
pub use io::{PinsView, SerialView};
pub use output::Output;
pub use ports::{Buttons, Direction, GamePort, PortInput};
pub use rumiga_paula::AudioLevel;
mod state;

pub use controller::{Activation, Change, Generation, MachineController, Mode};
pub use fabric::{Input, Interval, Reply};
pub use state::{MachineState, Prepared};
mod boundary;
pub use boundary::{Beat, Boundary};

#[path = "cpu_bus.rs"]
pub mod probe;
