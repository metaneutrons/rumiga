//! Floating-point emulation for the 68881/68882 and the on-chip
//! 68040/68060 FPUs.
//!
//! The public register value is [`FloatX80`]. Instruction execution uses a
//! pure-Rust 80-bit extended-precision engine, including FPCR rounding modes,
//! exception accumulation, packed-decimal conversion, and transcendental
//! operations. CPU-specific instruction availability and exception behavior
//! are enforced by [`CpuCore`](crate::CpuCore).

mod types;
pub use types::*;
#[cfg(feature = "fpu")]
mod dd;
#[cfg(feature = "fpu")]
mod exceptions_040;
#[cfg(feature = "fpu")]
mod exceptions_060;
#[cfg(feature = "fpu")]
mod operations;
#[cfg(feature = "fpu")]
mod packed;
#[cfg(feature = "fpu")]
mod softfloat;
#[cfg(feature = "fpu")]
mod state_040;
#[cfg(feature = "fpu")]
mod transcendental;
#[cfg(feature = "fpu")]
mod two_over_pi;
#[cfg(feature = "fpu")]
pub(crate) use exceptions_060::Fpu060Excp;
#[cfg(feature = "fpu")]
pub use state_040::{Fpu040Frame, Fpu040State};
