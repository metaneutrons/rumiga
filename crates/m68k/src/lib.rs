//! A safe, embeddable Motorola M68000-family CPU emulator.
//!
//! The core supports the M68000, M68010, M68EC020, M68020, M68EC030,
//! M68030, M68EC040, M68LC040, M68040, M68060, and SCC68070. It includes
//! generation-specific exception frames, instruction prefetch, integer and
//! floating-point execution, 68030/68040/68060 MMU translation, and
//! per-generation timing models.
//!
//! # Getting started
//!
//! Implement [`AddressBus`] for a machine with devices, or use
//! [`LinearMemoryBus`] for a contiguous RAM-backed address space:
//!
//! ```no_run
//! use m68k::{CpuCore, CpuType, LinearMemoryBus, StepResult};
//!
//! let mut memory = LinearMemoryBus::new(1024 * 1024);
//! memory.write_long_at(0, 0x0008_0000); // reset SSP
//! memory.write_long_at(4, 0x0000_1000); // reset PC
//! memory.write_word_at(0x1000, 0x4E71); // NOP
//!
//! let mut cpu = CpuCore::new();
//! cpu.set_cpu_type(CpuType::M68000);
//! cpu.reset(&mut memory);
//! assert!(matches!(cpu.step(&mut memory), StepResult::Ok { .. }));
//! ```
//!

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(all(feature = "std", feature = "no_std"))]
compile_error!("features `std` and `no_std` are mutually exclusive");

#[cfg(not(any(feature = "std", feature = "no_std")))]
compile_error!("select exactly one runtime feature: `std` or `no_std`");

#[cfg(all(feature = "fpu", not(feature = "std")))]
compile_error!("feature `fpu` requires the `std` runtime profile");

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod core;
pub mod dasm;
pub mod fpu;
pub mod mmu;

// Re-export the embedding API at the crate root.
pub use core::cpu::CpuCore;
pub use core::cpu::{
    CACR_040_DE, CACR_040_IE, CACR_060_CABC, CACR_060_CUBC, CACR_060_EBC, CACR_060_EDC,
    CACR_060_EIC, CACR_060_ESB, CACR_CD, CACR_CED, CACR_CEI, CACR_CI, CACR_ED, CACR_EI, CACR_FD,
    CACR_FI, PCR_060_RESET, PCR_DFP, PCR_EC060_RESET, PCR_ESS,
};
pub use core::memory::{AddressBus, LinearMemoryBus};
pub use core::types::{
    CpuType, CycleBatchControl, CycleBatchExit, CycleBatchResult, CycleBoundaryEvent, HleHandler,
    NoOpHleHandler, Size, StepResult,
};
