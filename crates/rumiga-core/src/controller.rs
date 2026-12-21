// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Single-owner lifecycle at instruction, scanline or frame boundaries.

use crate::{
    emulator::{Emulator, SuspendedMachine},
    memory::MemoryConfig,
};
use core::mem;

/// Host-visible lifecycle, independent of the guest CPU's STOP instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MachineStatus {
    Running,
    Suspended,
    Stopped,
}

#[derive(Default)]
enum Session {
    Running(Emulator),
    Suspended(SuspendedMachine),
    #[default]
    Stopped,
}

/// Owns at most one machine. Only a running session exposes the emulator.
/// Finish each execution call before changing the lifecycle. The host owns
/// scheduling, external input, transports and persistence.
///
/// Use `from(emulator)` for a prepared machine or `from(suspended_machine)`
/// for a loaded session that must stay frozen until explicitly resumed.
#[derive(Default)]
pub struct MachineController(Session);

impl From<Emulator> for MachineController {
    fn from(machine: Emulator) -> Self {
        Self(Session::Running(machine))
    }
}

impl From<SuspendedMachine> for MachineController {
    fn from(machine: SuspendedMachine) -> Self {
        Self(Session::Suspended(machine))
    }
}

impl MachineController {
    /// Create an empty, stopped controller.
    #[must_use]
    pub const fn new() -> Self {
        Self(Session::Stopped)
    }

    /// Inspect the lifecycle without borrowing the machine.
    #[must_use]
    pub const fn status(&self) -> MachineStatus {
        match self.0 {
            Session::Running(_) => MachineStatus::Running,
            Session::Suspended(_) => MachineStatus::Suspended,
            Session::Stopped => MachineStatus::Stopped,
        }
    }

    /// Start a fresh machine for the host to configure. Returns `None` if
    /// another session still owns RAM or mounted media.
    pub fn start(&mut self, config: MemoryConfig) -> Option<&mut Emulator> {
        if !matches!(self.0, Session::Stopped) {
            return None;
        }
        self.0 = Session::Running(Emulator::new(config));
        self.running_mut()
    }

    /// Borrow the machine for input and execution without changing its status.
    pub fn running_mut(&mut self) -> Option<&mut Emulator> {
        match &mut self.0 {
            Session::Running(machine) => Some(machine),
            _ => None,
        }
    }

    /// Borrow the frozen session for inspection or host persistence.
    #[must_use]
    pub const fn suspended(&self) -> Option<&SuspendedMachine> {
        match &self.0 {
            Session::Suspended(machine) => Some(machine),
            _ => None,
        }
    }

    /// Freeze once, returning the same session on repeated calls. Returns
    /// `None` when stopped. No instruction executes and no media is copied.
    pub fn suspend(&mut self) -> Option<&SuspendedMachine> {
        if matches!(self.0, Session::Running(_)) {
            self.0 = Session::Suspended(self.stop()?);
        }
        self.suspended()
    }

    /// Make the current session runnable without advancing it. A stopped
    /// controller stays stopped and returns `None`.
    pub fn resume(&mut self) -> Option<&mut Emulator> {
        if matches!(self.0, Session::Suspended(_)) {
            self.0 = Session::Running(self.stop()?.resume());
        }
        self.running_mut()
    }

    /// Detach the complete session for host cleanup or saving. Flushes a
    /// running trace once. A second stop returns `None`.
    #[must_use = "retain the detached machine until host cleanup is complete"]
    pub fn stop(&mut self) -> Option<SuspendedMachine> {
        match mem::take(&mut self.0) {
            Session::Running(machine) => Some(machine.suspend()),
            Session::Suspended(machine) => Some(machine),
            Session::Stopped => None,
        }
    }
}
