use crate::{Error, Input, Interval, MachineState, Prepared, Tick};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Stopped,
    Running,
    Suspended,
}

/// Local to a single controller. Never part of machine state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Generation(u64);

struct Session<'a> {
    machine: MachineState<'a>,
    paused: bool,
}

#[derive(Default)]
pub struct MachineController<'a> {
    session: Option<Session<'a>>,
    generation: Generation,
}

impl<'a> MachineController<'a> {
    #[must_use]
    pub const fn mode(&self) -> Mode {
        match &self.session {
            None => Mode::Stopped,
            Some(s) if s.paused => Mode::Suspended,
            Some(_) => Mode::Running,
        }
    }

    #[must_use]
    pub const fn generation(&self) -> Generation {
        self.generation
    }

    const fn check(&self, id: Generation) -> Result<(), Error> {
        if self.generation.0 == id.0 {
            Ok(())
        } else {
            Err(Error::StaleGeneration)
        }
    }

    /// Reserve an exclusive cut. Dropping this guard cancels the change.
    /// No candidate storage is consumed until all checks have succeeded.
    ///
    /// # Errors
    /// Rejects stale requests, unretained dirty media and exhausted generations.
    pub fn change(&mut self, id: Generation) -> Result<Change<'_, 'a>, Error> {
        self.check(id)?;
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.machine.dirty_medium().is_some())
        {
            return Err(Error::DirtyMedia);
        }
        let next = id.0.checked_add(1).ok_or(Error::GenerationOverflow)?;
        Ok(Change {
            controller: self,
            next: Generation(next),
        })
    }

    /// # Errors
    /// Requires a stopped controller and an available generation.
    pub fn start(&mut self, board: Prepared<'a>) -> Result<Generation, Error> {
        if self.session.is_some() {
            return Err(Error::InvalidTransition);
        }
        Ok(self.change(self.generation)?.activate(board).generation)
    }

    /// Stop and hand the entire machine to the caller, including dirty bytes.
    ///
    /// # Errors
    /// Requires a current live session.
    pub fn stop(&mut self, id: Generation) -> Result<MachineState<'a>, Error> {
        self.check(id)?;
        self.session
            .take()
            .map(|s| s.machine)
            .ok_or(Error::InvalidTransition)
    }

    /// # Errors
    /// Only a running session may be suspended.
    pub fn suspend(&mut self) -> Result<Tick, Error> {
        let s = self
            .session
            .as_mut()
            .filter(|s| !s.paused)
            .ok_or(Error::InvalidTransition)?;
        s.paused = true;
        Ok(s.machine.fabric.now)
    }

    /// # Errors
    /// Only a suspended session may be resumed.
    pub fn resume(&mut self) -> Result<(), Error> {
        let s = self
            .session
            .as_mut()
            .filter(|s| s.paused)
            .ok_or(Error::InvalidTransition)?;
        s.paused = false;
        Ok(())
    }

    /// # Errors
    /// State views are only available at suspended cuts.
    pub fn capture(&self) -> Result<&MachineState<'a>, Error> {
        self.session
            .as_ref()
            .filter(|s| s.paused)
            .map(|s| &s.machine)
            .ok_or(Error::InvalidTransition)
    }

    /// Non-destructive observation at the most recent settled cut.
    #[must_use]
    pub fn pins(&self) -> Option<crate::PinsView> {
        self.session.as_ref().map(|s| s.machine.fabric.io.pins())
    }

    /// Settled CIA-A and CIA-B samples. Reading them leaves IRQ asserted.
    #[must_use]
    pub fn cia_serial(&self) -> Option<[crate::SerialView; 2]> {
        self.session
            .as_ref()
            .map(|s| s.machine.fabric.io.cia_serial())
    }

    fn running(&mut self) -> Result<&mut MachineState<'a>, Error> {
        self.session
            .as_mut()
            .filter(|s| !s.paused)
            .map(|s| &mut s.machine)
            .ok_or(Error::InvalidTransition)
    }

    #[must_use]
    pub fn drive(&self) -> Option<crate::Drive> {
        self.session.as_ref().map(|s| s.machine.fabric.io.drive)
    }
    /// Transfer a mounted medium at a settled fence.
    /// # Errors
    /// Failure returns ownership without replacing a mounted disk.
    pub fn insert(
        &mut self,
        id: Generation,
        disk: crate::Medium<'a>,
    ) -> Result<(), (Error, crate::Medium<'a>)> {
        if let Err(e) = self.check(id) {
            return Err((e, disk));
        }
        let Some(s) = self.session.as_mut() else {
            return Err((Error::InvalidTransition, disk));
        };
        if s.machine.disk.is_some() {
            return Err((Error::DriveOccupied, disk));
        }
        s.machine.fabric.io.exchange_drive(None);
        s.machine.disk = Some(disk);
        Ok(())
    }
    /// Remove DF0 or collect a scheduled ejection. The caller retains the
    /// full surface, including incomplete writes.
    /// # Errors
    /// Reject stale handles, stopped boards and empty drives.
    pub fn eject(&mut self, id: Generation) -> Result<crate::Medium<'a>, Error> {
        self.check(id)?;
        let s = self.session.as_mut().ok_or(Error::InvalidTransition)?;
        if s.machine.fabric.eject_pending() {
            return Err(Error::InvalidTransition);
        }
        let disk = s.machine.disk.take().ok_or(Error::DriveEmpty)?;
        if !s.machine.fabric.removed {
            s.machine.fabric.io.exchange_drive(Some(&disk));
        }
        s.machine.fabric.removed = false;
        Ok(disk)
    }

    /// Connect a CPU probe in place of the scripted requester.
    /// # Errors
    /// Requires a live, current, running board with no pending stimulus.
    pub fn connect(
        &mut self,
        id: Generation,
        config: crate::probe::Probe,
        trace: &mut crate::probe::Trace,
    ) -> Result<Tick, Error> {
        self.connect_with_video(id, config, trace, |_, _| {})
    }

    /// Deliver the video dots produced during reset vector and prefetch cycles.
    /// # Errors
    /// Same as [`Self::connect`].
    pub fn connect_with_video(
        &mut self,
        id: Generation,
        config: crate::probe::Probe,
        trace: &mut crate::probe::Trace,
        video: impl FnMut(Tick, u16),
    ) -> Result<Tick, Error> {
        self.check(id)?;
        self.running()?.connect(config, trace, video)
    }

    /// # Errors
    /// An inactive or unqualified CPU port cannot produce an instruction fence.
    pub fn step_cpu(
        &mut self,
        trace: &mut crate::probe::Trace,
    ) -> Result<crate::probe::Step, Error> {
        self.step_cpu_with_video(trace, |_, _| {})
    }

    /// Deliver each Hires dot as (end tick, RGB4) while the CPU runs.
    /// # Errors
    /// Same as [`Self::step_cpu`].
    pub fn step_cpu_with_video(
        &mut self,
        trace: &mut crate::probe::Trace,
        video: impl FnMut(Tick, u16),
    ) -> Result<crate::probe::Step, Error> {
        self.running()?.cpu_step(trace, video)
    }

    /// # Errors
    /// Rejects stale generations, stopped boards, late input and a full slot.
    pub fn schedule(&mut self, id: Generation, at: Tick, input: Input) -> Result<(), Error> {
        self.check(id)?;
        let machine = &mut self
            .session
            .as_mut()
            .ok_or(Error::InvalidTransition)?
            .machine;
        if input == Input::Eject {
            if machine.medium().is_none() {
                return Err(Error::DriveEmpty);
            }
        } else if machine.engine.is_some() && !matches!(input, Input::Port(..) | Input::Key(_)) {
            return Err(Error::InvalidTransition);
        }
        machine
            .fabric
            .schedule(crate::fabric::Trigger::At(at), input)
    }

    /// Drive a connector at the next actual Agnus wrap, including mid-instruction.
    /// The host owns the recording and field count.
    /// # Errors
    /// Rejects stale generations, stopped boards and a full stimulus slot.
    pub fn schedule_port_at_wrap(
        &mut self,
        id: Generation,
        port: crate::GamePort,
        event: crate::PortInput,
    ) -> Result<(), Error> {
        self.check(id)?;
        self.session
            .as_mut()
            .ok_or(Error::InvalidTransition)?
            .machine
            .fabric
            .schedule(crate::fabric::Trigger::Wrap, Input::Port(port, event))
    }

    /// # Errors
    /// Requires a running session and a representable end tick.
    pub fn run_for(&mut self, ticks: u64) -> Result<Interval, Error> {
        self.run_for_with_video(ticks, |_, _| {})
    }

    /// Deliver each Hires dot as (end tick, RGB4) during a scripted interval.
    /// # Errors
    /// Same as [`Self::run_for`].
    pub fn run_for_with_video(
        &mut self,
        ticks: u64,
        video: impl FnMut(Tick, u16),
    ) -> Result<Interval, Error> {
        let machine = self.running()?;
        if machine.engine.is_some() {
            return Err(Error::InvalidTransition);
        }
        machine.advance_observed(ticks, false, video, |_, _, _| {})
    }
}

/// Only a clean machine can be displaced. Return its entire backing buffer for reuse.
#[must_use = "use the new generation and reclaim retired storage"]
pub struct Activation<'a> {
    pub generation: Generation,
    pub retired_ram: Option<&'a mut [u8]>,
    pub retired_disk: Option<crate::Medium<'a>>,
}

pub struct Change<'s, 'a> {
    controller: &'s mut MachineController<'a>,
    next: Generation,
}

impl<'a> Change<'_, 'a> {
    /// Start a fresh session or cold-replace the active board.
    pub fn activate(self, board: Prepared<'a>) -> Activation<'a> {
        self.commit(board.0, false)
    }

    /// A restored continuation always starts suspended.
    pub fn restore(self, saved: MachineState<'a>) -> Activation<'a> {
        self.commit(saved, true)
    }

    fn commit(self, machine: MachineState<'a>, paused: bool) -> Activation<'a> {
        let mut old = self.controller.session.replace(Session { machine, paused });
        self.controller.generation = self.next;
        Activation {
            generation: self.next,
            retired_disk: old.as_mut().and_then(|s| s.machine.disk.take()),
            retired_ram: old.map(|s| s.machine.ram),
        }
    }
}
