//! Main execution loop.
//!
//! Implements the fetch-decode-execute cycle.

use super::cpu::{CpuCore, SFLAG_SET};
use super::decode::dispatch_instruction;
use super::memory::AddressBus;
use super::types::{
    CpuType, CycleBatchControl, CycleBatchExit, CycleBatchResult, CycleBoundaryEvent, StepResult,
};

/// Stop level constants.
pub const STOP_LEVEL_STOP: u32 = 1;
/// Halted after a double bus/address fault; only reset can resume execution.
pub const STOP_LEVEL_HALT: u32 = 2;

/// Run mode constants.
pub const RUN_MODE_NORMAL: u32 = 0;
/// Bus/address-error recovery or reset processing is active.
pub const RUN_MODE_BERR_AERR_RESET: u32 = 1;

/// The 020 timing tables select their Cache Case only when every
/// instruction-stream fetch for the retiring instruction hit the cache.
#[inline]
fn timing_uses_full_fetch_stream(cpu_type: CpuType) -> bool {
    matches!(
        cpu_type,
        CpuType::M68EC020 | CpuType::M68020 | CpuType::M68EC030 | CpuType::M68030
    )
}

impl CpuCore {
    /// Execute instructions for the given number of cycles.
    ///
    /// Returns the number of cycles actually consumed.
    ///
    /// Trap instructions are taken as hardware exceptions. Use
    /// [`step`](Self::step) when the host needs to intercept trap opcodes.
    pub fn execute<B: AddressBus>(&mut self, bus: &mut B, num_cycles: i32) -> i32 {
        // Handle reset cycles
        if self.reset_cycles > 0 {
            let rc = self.reset_cycles as i32;
            self.reset_cycles = 0;
            let remaining = num_cycles - rc;
            if remaining <= 0 {
                return rc;
            }
            self.cycles_remaining = remaining;
        } else {
            self.cycles_remaining = num_cycles;
        }
        self.initial_cycles = num_cycles;

        // Check for pending interrupts
        self.check_and_service_interrupts(bus);

        // If stopped, run the stopped-state supervisor check (a STOP that
        // loaded an S-clear SR wakes into a privilege violation here);
        // otherwise consume no cycles.
        if self.stopped != 0 {
            if let Some(cycles) = self.stopped_supervisor_check(bus) {
                self.cycles_remaining -= cycles;
            } else {
                self.cycles_remaining = 0;
                return self.initial_cycles;
            }
        }

        // Main execution loop
        while self.cycles_remaining > 0 {
            // Flow/timing belongs to the instruction about to execute.
            self.change_of_flow = false;
            self.timing_ext.begin_instruction();
            self.instruction_exception_vector = None;
            bus.begin_instruction_fetches();
            // Save previous PC
            self.ppc = self.pc;

            // Save D/A registers for bus error recovery
            self.dar_save = self.dar;
            // Save SR for bus/address error recovery
            self.sr_save = self.get_sr();

            // Fetch opcode
            self.ir = self.fetch_opcode(bus) as u32;

            // If a bus/address error occurred during fetch, the exception is already taken.
            if self.run_mode == RUN_MODE_BERR_AERR_RESET {
                self.end_faulted_instruction();
                // A double fault halts the CPU: no further fetches, and the
                // fault run mode is left set for is_halted().
                if self.stopped != 0 {
                    break;
                }
                continue;
            }

            // Dispatch instruction (sampling whether the opcode fetch
            // hit the icache before dispatch consumes more of the stream).
            let opcode_fetch_cached = bus.last_fetch_was_cached();
            let result = dispatch_instruction(self, bus, self.ir as u16);
            let fetch_cached = if timing_uses_full_fetch_stream(self.cpu_type) {
                bus.instruction_fetches_were_cached()
            } else {
                opcode_fetch_cached
            };
            let fetch_stall = bus.instruction_fetch_stall_cycles();
            self.timing_ext.data_stall = bus.take_data_stall();

            // Auto-take all trap exceptions, extract cycles
            use crate::core::types::InternalStepResult;
            let cycles = match result {
                InternalStepResult::Ok { cycles } => {
                    self.finalize_cycles(cycles, fetch_cached, fetch_stall)
                }
                InternalStepResult::AlineTrap { .. } => self.take_aline_exception(bus),
                InternalStepResult::FlineTrap { .. } => self.take_fline_exception(bus),
                InternalStepResult::TrapInstruction { trap_num } => {
                    self.take_trap_exception(bus, trap_num)
                }
                InternalStepResult::Breakpoint { .. } => self.take_bkpt_exception(bus),
                InternalStepResult::IllegalInstruction { .. } => self.take_illegal_exception(bus),
            };
            self.cycles_remaining -= cycles;

            // If a bus/address error occurred mid-instruction, we already built the exception frame
            // and jumped to the handler. Skip trace/interrupt checks for the faulting instruction.
            if self.run_mode == RUN_MODE_BERR_AERR_RESET {
                self.end_faulted_instruction();
                // A double fault halts the CPU: stop the batch dead instead
                // of letting another opcode through before the bottom-of-loop
                // stopped check.
                if self.stopped != 0 {
                    break;
                }
                continue;
            }

            // End-of-instruction prefetch: top the queue back up to two words
            // (a no-op after flow changes, whose refill already filled it).
            self.top_up_prefetch(bus);

            // Check for trace exception (T1 flag set before instruction)
            if self.check_trace() {
                let trace_cycles = self.exception_trace(bus);
                self.cycles_remaining = self.cycles_remaining.saturating_sub(trace_cycles);
            }

            // Check for interrupts after each instruction
            if self.int_level > 0 {
                self.check_and_service_interrupts(bus);
            }

            // Check if stopped/halted
            if self.stopped != 0 {
                break;
            }
        }

        // Return cycles consumed
        self.initial_cycles.saturating_sub(self.cycles_remaining)
    }

    /// Execute complete instructions until `cycle_budget` is met or crossed,
    /// or until an event requiring host attention occurs.
    ///
    /// This cycle-scheduled runner
    /// it keeps the transaction-exact [`AddressBus`] execution contract and
    /// reports the actual cycle count, while surfacing traps in the same CPU
    /// and PC state as [`step`](Self::step).
    ///
    /// # Boundary semantics
    ///
    /// - Instructions are never split. The final instruction may overshoot
    ///   the budget.
    /// - A surfaced A-line/F-line/TRAP/BKPT/illegal instruction is not counted
    ///   in `instructions`, and no exception-entry cycles are charged.
    /// - RESET executes synchronously, calls [`AddressBus::reset_devices`],
    ///   and counts as an instruction.
    /// - Exceptions raised internally by an instruction (for example,
    ///   divide-by-zero, privilege, bus, and address faults) complete their
    ///   exception entry and the faulting instruction is counted.
    /// - A serviceable interrupt is taken on entry or after an instruction.
    ///   Its entry cycles are included, but it does not increment the
    ///   instruction count. An interrupt can therefore satisfy the budget
    ///   before the first handler instruction executes.
    /// - A non-positive budget returns immediately with
    ///   [`CycleBatchExit::BudgetExhausted`].
    /// - A bus boundary request is polled after each normally completed
    ///   instruction and after interrupt entry on batch entry. Completed work
    ///   is included in the totals, and the request takes precedence over
    ///   simultaneous budget exhaustion. STOP and surfaced traps retain their
    ///   existing exit reasons.
    pub fn run_for_cycles<B: AddressBus>(
        &mut self,
        bus: &mut B,
        cycle_budget: i32,
    ) -> CycleBatchResult {
        self.run_for_cycles_inner::<B, _, false, false>(bus, cycle_budget, &mut |_, _, _| {
            CycleBatchControl::Continue
        })
    }

    /// Execute complete instructions with host synchronization after each
    /// normally completed instruction.
    ///
    /// The hook receives the CPU, bus, and cycles consumed by the just-completed
    /// instruction. [`CpuCore::ppc`](Self::ppc) identifies that instruction;
    /// [`CpuCore::pc`](Self::pc) identifies the next instruction or an exception
    /// handler selected while the instruction completed. CPU and bus changes
    /// made by the hook are visible before another instruction is fetched.
    ///
    /// Returning [`CycleBatchControl::Return`] exits with
    /// [`CycleBatchExit::BoundaryRequested`]. The completed instruction and its
    /// cycles remain included in the result, and no further interrupt entry or
    /// instruction executes. Returning [`CycleBatchControl::Continue`] allows a
    /// newly serviceable interrupt to be taken before the next instruction.
    /// Interrupt-entry cycles are included in the batch total but are not passed
    /// to the hook as instruction cycles.
    ///
    /// The hook is not called for surfaced traps, STOP, interrupt entry, or an
    /// already-stopped CPU. Bus boundary requests and STOP retain their existing
    /// precedence over budget exhaustion. A bus request raised by an instruction
    /// or the hook is honored before a newly raised interrupt is serviced.
    ///
    /// The hook must not call CPU execution methods or modify the runner's cycle
    /// bookkeeping fields; doing so would invalidate the returned totals.
    ///
    /// Use [`run_for_cycles`](Self::run_for_cycles) when synchronization is not
    /// required; its hook branch is disabled at compile time.
    pub fn run_for_cycles_with_hook<B, F>(
        &mut self,
        bus: &mut B,
        cycle_budget: i32,
        mut hook: F,
    ) -> CycleBatchResult
    where
        B: AddressBus,
        F: FnMut(&mut CpuCore, &mut B, i32) -> CycleBatchControl,
    {
        self.run_for_cycles_inner::<B, _, true, false>(bus, cycle_budget, &mut |cpu, bus, event| {
            match event {
                CycleBoundaryEvent::Instruction { cycles } => hook(cpu, bus, cycles),
                CycleBoundaryEvent::InterruptEntry { .. } => {
                    unreachable!("the instruction hook does not receive interrupt entry")
                }
            }
        })
    }

    /// Execute complete instructions with host synchronization after every
    /// instruction and interrupt-entry boundary.
    ///
    /// The hook receives [`CycleBoundaryEvent::Instruction`] after an
    /// instruction retires and [`CycleBoundaryEvent::InterruptEntry`] after
    /// interrupt entry completes. An interrupt-entry event occurs before the
    /// first handler instruction is fetched or executed, contributes cycles
    /// but no retired instruction, and can request a return. CPU and bus
    /// changes made for either event are visible before execution continues.
    ///
    /// A bus boundary request raised during interrupt entry remains pending
    /// while the hook runs and forces [`CycleBatchExit::BoundaryRequested`]
    /// afterward. Use [`run_for_cycles_with_hook`](Self::run_for_cycles_with_hook)
    /// when only retired instructions need synchronization, or
    /// [`run_for_cycles`](Self::run_for_cycles) when no synchronization hook is
    /// required.
    pub fn run_for_cycles_with_boundary_hook<B, F>(
        &mut self,
        bus: &mut B,
        cycle_budget: i32,
        mut hook: F,
    ) -> CycleBatchResult
    where
        B: AddressBus,
        F: FnMut(&mut CpuCore, &mut B, CycleBoundaryEvent) -> CycleBatchControl,
    {
        self.run_for_cycles_inner::<B, F, true, true>(bus, cycle_budget, &mut hook)
    }

    #[inline]
    fn service_interrupt_boundary<B, F, const CALL_INTERRUPT_HOOK: bool>(
        &mut self,
        bus: &mut B,
        hook: &mut F,
    ) -> Option<CycleBatchControl>
    where
        B: AddressBus,
        F: FnMut(&mut CpuCore, &mut B, CycleBoundaryEvent) -> CycleBatchControl,
    {
        let before_interrupt = self.cycles_remaining;
        if !self.check_and_service_interrupts(bus) {
            return None;
        }
        let entry_cycles = before_interrupt.saturating_sub(self.cycles_remaining);
        Some(if CALL_INTERRUPT_HOOK {
            hook(
                self,
                bus,
                CycleBoundaryEvent::InterruptEntry {
                    cycles: entry_cycles,
                },
            )
        } else {
            CycleBatchControl::Continue
        })
    }

    #[inline]
    fn run_for_cycles_inner<
        B,
        F,
        const CALL_INSTRUCTION_HOOK: bool,
        const CALL_INTERRUPT_HOOK: bool,
    >(
        &mut self,
        bus: &mut B,
        cycle_budget: i32,
        hook: &mut F,
    ) -> CycleBatchResult
    where
        B: AddressBus,
        F: FnMut(&mut CpuCore, &mut B, CycleBoundaryEvent) -> CycleBatchControl,
    {
        self.initial_cycles = cycle_budget;

        if cycle_budget <= 0 {
            self.cycles_remaining = cycle_budget;
            return CycleBatchResult {
                cycles: 0,
                instructions: 0,
                exit: CycleBatchExit::BudgetExhausted,
            };
        }

        if self.reset_cycles > 0 {
            let reset_cycles = self.reset_cycles as i32;
            self.reset_cycles = 0;
            self.cycles_remaining = cycle_budget - reset_cycles;
        } else {
            self.cycles_remaining = cycle_budget;
        }

        // Interrupts are instruction-boundary events. Service one before the
        // first fetch, including when it wakes a stopped CPU.
        if let Some(hook_control) =
            self.service_interrupt_boundary::<B, F, CALL_INTERRUPT_HOOK>(bus, hook)
            && (bus.take_boundary_request() || hook_control == CycleBatchControl::Return)
        {
            return CycleBatchResult {
                cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                instructions: 0,
                exit: CycleBatchExit::BoundaryRequested,
            };
        }

        let mut instructions = 0;
        loop {
            if self.cycles_remaining <= 0 {
                return CycleBatchResult {
                    cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                    instructions,
                    exit: CycleBatchExit::BudgetExhausted,
                };
            }
            if self.stopped != 0 {
                return CycleBatchResult {
                    cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                    instructions,
                    exit: CycleBatchExit::Stopped,
                };
            }

            // The cycle runner owns interrupt boundaries and retirement counts.
            let step_result = self.step_inner(bus, false);
            match step_result {
                StepResult::Ok { cycles } => {
                    self.cycles_remaining -= cycles;
                    instructions += 1;
                    // STOP is an observable exit even when its own cycles
                    // simultaneously exhaust the budget. If STOP itself
                    // unmasked a pending interrupt, service that entry first
                    // without turning STOP into an ordinary instruction-hook
                    // event.
                    if self.stopped != 0 {
                        if let Some(interrupt_control) =
                            self.service_interrupt_boundary::<B, F, CALL_INTERRUPT_HOOK>(bus, hook)
                        {
                            if bus.take_boundary_request()
                                || interrupt_control == CycleBatchControl::Return
                            {
                                return CycleBatchResult {
                                    cycles: self
                                        .initial_cycles
                                        .saturating_sub(self.cycles_remaining),
                                    instructions,
                                    exit: CycleBatchExit::BoundaryRequested,
                                };
                            }
                            continue;
                        }
                        return CycleBatchResult {
                            cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                            instructions,
                            exit: CycleBatchExit::Stopped,
                        };
                    }

                    let hook_control = if CALL_INSTRUCTION_HOOK {
                        hook(self, bus, CycleBoundaryEvent::Instruction { cycles })
                    } else {
                        CycleBatchControl::Continue
                    };

                    // Preserve the bus boundary before performing additional
                    // CPU work requested by a hook update. This also consumes a
                    // request raised from inside the hook.
                    if bus.take_boundary_request() || hook_control == CycleBatchControl::Return {
                        return CycleBatchResult {
                            cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                            instructions,
                            exit: CycleBatchExit::BoundaryRequested,
                        };
                    }

                    // Service a pending interrupt, including one
                    // newly raised by the instruction hook, before the next
                    // fetch.
                    if let Some(interrupt_control) =
                        self.service_interrupt_boundary::<B, F, CALL_INTERRUPT_HOOK>(bus, hook)
                        && (bus.take_boundary_request()
                            || interrupt_control == CycleBatchControl::Return)
                    {
                        return CycleBatchResult {
                            cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                            instructions,
                            exit: CycleBatchExit::BoundaryRequested,
                        };
                    }
                }
                StepResult::Stopped => {
                    return CycleBatchResult {
                        cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                        instructions,
                        exit: CycleBatchExit::Stopped,
                    };
                }
                StepResult::AlineTrap { opcode } => {
                    return CycleBatchResult {
                        cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                        instructions,
                        exit: CycleBatchExit::AlineTrap { opcode },
                    };
                }
                StepResult::FlineTrap { opcode } => {
                    return CycleBatchResult {
                        cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                        instructions,
                        exit: CycleBatchExit::FlineTrap { opcode },
                    };
                }
                StepResult::TrapInstruction { trap_num } => {
                    return CycleBatchResult {
                        cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                        instructions,
                        exit: CycleBatchExit::TrapInstruction { trap_num },
                    };
                }
                StepResult::Breakpoint { bp_num } => {
                    return CycleBatchResult {
                        cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                        instructions,
                        exit: CycleBatchExit::Breakpoint { bp_num },
                    };
                }
                StepResult::IllegalInstruction { opcode } => {
                    return CycleBatchResult {
                        cycles: self.initial_cycles.saturating_sub(self.cycles_remaining),
                        instructions,
                        exit: CycleBatchExit::IllegalInstruction { opcode },
                    };
                }
            }
        }
    }

    /// Execute one instruction or a pending interrupt entry.
    ///
    /// Returns a `StepResult` indicating:
    /// - `Ok { cycles }` - Normal instruction execution
    /// - `Stopped` - CPU is stopped
    ///
    /// Traps are surfaced as `StepResult` variants; exceptions are not taken
    /// automatically in this mode. For HLE interception with automatic fallback
    /// to exceptions, use `step_with_hle_handler()`.
    pub fn step<B: AddressBus>(&mut self, bus: &mut B) -> StepResult {
        self.step_inner(bus, true)
    }

    fn step_inner<B: AddressBus>(&mut self, bus: &mut B, sample_irq: bool) -> StepResult {
        use crate::core::types::InternalStepResult;

        if let Some(result) = self.begin_step(bus) {
            return result;
        }

        // A trace-disabled batch or fault may leave the previous flow latch set.
        // Reset it only when a new instruction starts, before its own effects.
        self.change_of_flow = false;
        self.timing_ext.begin_instruction();
        self.instruction_exception_vector = None;
        bus.begin_instruction_fetches();
        self.ppc = self.pc;
        self.dar_save = self.dar;
        self.sr_save = self.get_sr();
        self.ir = self.fetch_opcode(bus) as u32;

        if self.run_mode == RUN_MODE_BERR_AERR_RESET {
            self.end_faulted_instruction();
            return StepResult::Ok { cycles: 0 };
        }

        let opcode_fetch_cached = bus.last_fetch_was_cached();
        let result = dispatch_instruction(self, bus, self.ir as u16);
        let fetch_cached = if timing_uses_full_fetch_stream(self.cpu_type) {
            bus.instruction_fetches_were_cached()
        } else {
            opcode_fetch_cached
        };
        let fetch_stall = bus.instruction_fetch_stall_cycles();
        self.timing_ext.data_stall = bus.take_data_stall();

        if !matches!(result, InternalStepResult::Ok { .. }) {
            self.clear_execution_pipeline_state();
        }

        let res = match result {
            InternalStepResult::Ok { cycles } => StepResult::Ok {
                cycles: self.finalize_cycles(cycles, fetch_cached, fetch_stall),
            },
            InternalStepResult::AlineTrap { opcode } => StepResult::AlineTrap { opcode },
            InternalStepResult::FlineTrap { opcode } => StepResult::FlineTrap { opcode },
            InternalStepResult::TrapInstruction { trap_num } => {
                StepResult::TrapInstruction { trap_num }
            }
            InternalStepResult::Breakpoint { bp_num } => StepResult::Breakpoint { bp_num },
            InternalStepResult::IllegalInstruction { opcode } => {
                StepResult::IllegalInstruction { opcode }
            }
        };

        if let StepResult::Ok { cycles } = res {
            if self.run_mode == RUN_MODE_BERR_AERR_RESET {
                self.end_faulted_instruction();
                return res;
            }

            // End-of-instruction prefetch: top the queue back up to two words
            // (a no-op after flow changes, whose refill already filled it).
            self.top_up_prefetch(bus);

            // Check for trace exception
            if !self.sst_m68000_compat && self.check_trace() {
                let trace_cycles = self.exception_trace(bus);
                return StepResult::Ok {
                    cycles: cycles.saturating_add(trace_cycles),
                };
            }
            if sample_irq {
                return self.finish_step(bus, cycles);
            }
        }

        res
    }

    /// Execute one instruction or a pending interrupt entry with HLE trap handling (CPU + bus access).
    ///
    /// This method is the preferred way to run the CPU with High-Level Emulation.
    /// When a trap instruction is encountered, the appropriate `HleHandler` method
    /// is called. If the handler returns `true`, the trap is considered handled
    /// and execution continues. If it returns `false` (or is not implemented),
    /// the real hardware exception is taken automatically.
    ///
    /// # Example
    /// ```
    /// use m68k::{AddressBus, CpuCore, HleHandler};
    ///
    /// struct MyHandler { handled: bool }
    /// impl HleHandler for MyHandler {
    ///     fn handle_aline(
    ///         &mut self,
    ///         _cpu: &mut CpuCore,
    ///         _bus: &mut dyn AddressBus,
    ///         _opcode: u16,
    ///     ) -> bool {
    ///         self.handled = true;
    ///         true // HLE handled it
    ///     }
    /// }
    /// ```
    pub fn step_with_hle_handler<B: AddressBus, T: super::types::HleHandler>(
        &mut self,
        bus: &mut B,
        handler: &mut T,
    ) -> StepResult {
        use crate::core::types::{InternalStepResult, StepResult};

        if let Some(result) = self.begin_step(bus) {
            return result;
        }

        // A trace-disabled batch or fault may leave the previous flow latch set.
        // Reset it only when a new instruction starts, before its own effects.
        self.change_of_flow = false;
        self.timing_ext.begin_instruction();
        self.instruction_exception_vector = None;
        bus.begin_instruction_fetches();
        self.ppc = self.pc;
        self.dar_save = self.dar;
        self.sr_save = self.get_sr();
        self.ir = self.fetch_opcode(bus) as u32;

        if self.run_mode == RUN_MODE_BERR_AERR_RESET {
            self.end_faulted_instruction();
            return StepResult::Ok { cycles: 0 };
        }

        let opcode_fetch_cached = bus.last_fetch_was_cached();
        let result = dispatch_instruction(self, bus, self.ir as u16);
        let fetch_cached = if timing_uses_full_fetch_stream(self.cpu_type) {
            bus.instruction_fetches_were_cached()
        } else {
            opcode_fetch_cached
        };
        let fetch_stall = bus.instruction_fetch_stall_cycles();
        self.timing_ext.data_stall = bus.take_data_stall();

        // A surfaced or HLE-handled trap still represents an architectural
        // execution boundary. Clear timing state before invoking callbacks,
        // since a handler may itself resume execution.
        if !matches!(result, InternalStepResult::Ok { .. }) {
            self.clear_execution_pipeline_state();
        }

        // Handle trap results via callbacks, fallback to exception if not handled
        let cycles = match result {
            InternalStepResult::Ok { cycles } => {
                self.finalize_cycles(cycles, fetch_cached, fetch_stall)
            }
            InternalStepResult::AlineTrap { opcode } => {
                if !handler.handle_aline(self, bus, opcode) {
                    self.take_aline_exception(bus)
                } else {
                    0 // HLE handled, 0 cycles for now
                }
            }
            InternalStepResult::FlineTrap { opcode } => {
                if !handler.handle_fline(self, bus, opcode) {
                    self.take_fline_exception(bus)
                } else {
                    0
                }
            }
            InternalStepResult::TrapInstruction { trap_num } => {
                if !handler.handle_trap(self, bus, trap_num) {
                    self.take_trap_exception(bus, trap_num)
                } else {
                    0
                }
            }
            InternalStepResult::Breakpoint { bp_num } => {
                if !handler.handle_breakpoint(self, bus, bp_num) {
                    self.take_bkpt_exception(bus)
                } else {
                    0
                }
            }
            InternalStepResult::IllegalInstruction { opcode } => {
                if !handler.handle_illegal(self, bus, opcode) {
                    self.take_illegal_exception(bus)
                } else {
                    0
                }
            }
        };

        if self.run_mode == RUN_MODE_BERR_AERR_RESET {
            self.end_faulted_instruction();
            return StepResult::Ok { cycles };
        }

        // End-of-instruction prefetch: top the queue back up to two words
        // (a no-op after flow changes, whose refill already filled it).
        self.top_up_prefetch(bus);

        // Check for trace exception
        if !self.sst_m68000_compat && self.check_trace() {
            let trace_cycles = self.exception_trace(bus);
            return StepResult::Ok {
                cycles: cycles.saturating_add(trace_cycles),
            };
        }

        self.finish_step(bus, cycles)
    }

    // ========== Stack Operations ==========

    /// Push a word onto the stack.
    #[inline]
    pub fn push_16<B: AddressBus>(&mut self, bus: &mut B, value: u16) {
        self.dar[15] = self.dar[15].wrapping_sub(2);
        self.write_16(bus, self.dar[15], value);
    }

    /// Push a long onto the stack.
    #[inline]
    pub fn push_32<B: AddressBus>(&mut self, bus: &mut B, value: u32) {
        self.dar[15] = self.dar[15].wrapping_sub(4);
        self.write_32(bus, self.dar[15], value);
    }

    /// Pull a word from the stack.
    #[inline]
    pub fn pull_16<B: AddressBus>(&mut self, bus: &mut B) -> u16 {
        let value = self.read_16(bus, self.dar[15]);
        self.dar[15] = self.dar[15].wrapping_add(2);
        value
    }

    /// Pull a long from the stack.
    #[inline]
    pub fn pull_32<B: AddressBus>(&mut self, bus: &mut B) -> u32 {
        let value = self.read_32(bus, self.dar[15]);
        self.dar[15] = self.dar[15].wrapping_add(4);
        value
    }

    // ========== Program Flow ==========

    /// Jump to a new PC.
    #[inline]
    pub fn jump(&mut self, new_pc: u32) {
        self.pc = self.address(new_pc);
    }

    /// Jump to an exception vector.
    pub fn jump_vector<B: AddressBus>(&mut self, bus: &mut B, vector: u32) {
        // Any exception entry breaks open execution-pipeline state.
        self.clear_execution_pipeline_state();
        // An earlier poll-point hold must not survive into the handler:
        // the refill below is a fresh IPL poll point (Moira jumpToVector
        // polls during the final refill read).
        bus.ipl_release_sample();
        // Any vectored dispatch ends 68010 loop mode; the refill below
        // restores normal instruction fetching.
        self.loop_mode = false;
        self.last_exception_vector = Some(vector);
        self.instruction_exception_vector = Some(vector);
        let addr = (vector << 2).wrapping_add(self.vbr);
        self.pc = self.read_32(bus, addr);
        // Exception entry refills the prefetch queue from the handler
        // address, with 2 internal clocks between the two refill reads.
        self.prefetch_first(bus);
        self.internal_cycles(2);
        self.prefetch_second(bus);
    }

    /// Branch with 8-bit displacement.
    #[inline]
    pub fn branch_8(&mut self, offset: u8) {
        self.pc = self.pc.wrapping_add(offset as i8 as i32 as u32);
    }

    /// Branch with 16-bit displacement.
    #[inline]
    pub fn branch_16(&mut self, offset: u16) {
        self.pc = self.pc.wrapping_add(offset as i16 as i32 as u32);
    }

    /// Branch with 32-bit displacement.
    #[inline]
    pub fn branch_32(&mut self, offset: u32) {
        self.pc = self.pc.wrapping_add(offset);
    }

    // ========== Interrupt Handling ==========

    // A stopped CPU cannot retire another instruction to sample IPL.
    #[inline]
    fn begin_step<B: AddressBus>(&mut self, bus: &mut B) -> Option<StepResult> {
        if self.stopped == 0 {
            return None;
        }
        Some(
            self.take_pending_interrupt(bus)
                .or_else(|| self.stopped_supervisor_check(bus))
                .map_or(StepResult::Stopped, |cycles| StepResult::Ok { cycles }),
        )
    }

    // Keep the upstream post-instruction sampling point. Single-step hosts
    // consume the returned cycles, not the cycle executor's private budget.
    #[inline]
    fn finish_step<B: AddressBus>(&mut self, bus: &mut B, cycles: i32) -> StepResult {
        self.int_level = bus.sampled_ipl(self.int_level);
        StepResult::Ok {
            cycles: cycles.saturating_add(self.take_pending_interrupt(bus).unwrap_or(0)),
        }
    }

    fn take_pending_interrupt<B: AddressBus>(&mut self, bus: &mut B) -> Option<i32> {
        if self.int_level == 0 || self.is_halted() || !self.check_interrupts() {
            return None;
        }
        let cycles = self.service_interrupt(bus, (self.int_level & 7) as u8);
        self.int_level = 0;
        Some(cycles)
    }

    fn check_and_service_interrupts<B: AddressBus>(&mut self, bus: &mut B) -> bool {
        let Some(cycles) = self.take_pending_interrupt(bus) else {
            return false;
        };
        self.cycles_remaining = self.cycles_remaining.saturating_sub(cycles);
        true
    }

    /// Map an interrupt-acknowledge response to a vector number.
    #[inline]
    fn iack_vector(response: u32, level: u8) -> u32 {
        if response == 0xFFFFFFFF {
            // Autovector
            24 + level as u32
        } else {
            response & 0xFF
        }
    }

    /// Service an interrupt.
    fn service_interrupt<B: AddressBus>(&mut self, bus: &mut B, level: u8) -> i32 {
        // Match Musashi `m68ki_exception_interrupt`:
        // - save old SR
        // - clear trace, enter supervisor (but do not modify M)
        // - set interrupt mask
        // - stack format-0 frame; if M=1 and 68020+ also stack a format-1 throwaway frame on ISP
        let old_sr = self.get_sr();
        self.t1_flag = 0;
        self.t0_flag = 0;
        self.set_s_flag(SFLAG_SET);
        self.int_mask = ((level as u32) & 7) << 8;

        let stacked_pc = self.pc;
        let vector;

        if self.cpu_type == super::types::CpuType::M68000 {
            // 68000 interrupt microcode (per Moira execInterrupt, same
            // sequence as yacht): 6 idle clocks, PC-low write, the 4-clock
            // interrupt-acknowledge bus cycle that latches the vector
            // number, 4 more internal clocks, then the SR and PC-high
            // writes. The idle periods are billed in place so every frame
            // write and the IACK land at their hardware bus-time offsets
            // (previously the frame writes ran back to back and all idle
            // time was paid after the handler prefetch, letting the
            // handler's first instruction start ~14 clocks early).
            self.internal_cycles(6);
            let sp = self.dar[15].wrapping_sub(6);
            self.dar[15] = sp;
            self.write_16(bus, sp.wrapping_add(4), (stacked_pc & 0xFFFF) as u16);
            self.internal_cycles(4);
            self.flush_sync(bus);
            vector = Self::iack_vector(bus.interrupt_acknowledge(level), level);
            self.internal_cycles(4);
            self.write_16(bus, sp, old_sr);
            self.write_16(bus, sp.wrapping_add(2), (stacked_pc >> 16) as u16);
        } else if self.cpu_type == super::types::CpuType::M68010 {
            // 68010 interrupt microcode (Moira execInterrupt): 12 idle
            // clocks with the IACK at their end, then the format-0 frame
            // in hardware bus order PC low, SR, PC high, vector word.
            self.internal_cycles(12);
            self.flush_sync(bus);
            vector = Self::iack_vector(bus.interrupt_acknowledge(level), level);
            let sp = self.dar[15].wrapping_sub(8);
            self.dar[15] = sp;
            self.write_16(bus, sp.wrapping_add(4), (stacked_pc & 0xFFFF) as u16);
            self.write_16(bus, sp, old_sr);
            self.write_16(bus, sp.wrapping_add(2), (stacked_pc >> 16) as u16);
            self.write_16(bus, sp.wrapping_add(6), (vector as u16) << 2);
        } else {
            vector = Self::iack_vector(bus.interrupt_acknowledge(level), level);
            let vec_word = (vector as u16) << 2;
            // 68020+: format 0 frame: (vector<<2), PC, SR (vector word ends up at +6)
            self.push_16(bus, vec_word);
            self.push_32(bus, stacked_pc);
            self.push_16(bus, old_sr);
        }

        // If we were in supervisor master state, generate a throwaway frame on ISP.
        // (Musashi: clear M, force S in the stacked SR, then stack format-1 frame.)
        let is_ec020_plus = matches!(
            self.cpu_type,
            super::types::CpuType::M68EC020
                | super::types::CpuType::M68020
                | super::types::CpuType::M68EC030
                | super::types::CpuType::M68030
                | super::types::CpuType::M68EC040
                | super::types::CpuType::M68LC040
                | super::types::CpuType::M68040
        );
        if is_ec020_plus && self.m_flag != 0 {
            self.set_sm_flag(SFLAG_SET); // clear M => ISP active
            let sr2 = old_sr | 0x2000;
            self.push_16(bus, 0x1000 | (((vector as u16) << 2) & 0x0FFF));
            self.push_32(bus, stacked_pc);
            self.push_16(bus, sr2);
        } else if self.cpu_type == super::types::CpuType::M68060 && self.m_flag != 0 {
            // The 68060 clears M on interrupt entry but has a single
            // supervisor stack: no bank switch and no throwaway frame.
            self.m_flag = 0;
        }

        // Jump to vector
        self.jump_vector(bus, vector);

        // Clear stopped state
        self.stopped = 0;

        // Use exception cycles: 44 clocks on the 68000, 46 on the 68010
        // (12 leading internal clocks + the four-word frame), matching the
        // internal + bus clocks billed above so the accounting equals the
        // bus time actually consumed.
        if self.cpu_type == super::types::CpuType::M68010 {
            46
        } else {
            44
        }
    }

    /// Stopped-state supervisor check, run at every instruction boundary
    /// while stopped: STOP loads its SR operand verbatim (a single-stepped
    /// STOP observes S and T exactly as written), and a loaded S-clear SR
    /// wakes the CPU here with a privilege violation -- 4 internal clocks,
    /// then the exception, stacking the STOP instruction itself so the
    /// handler's RTE re-executes it. Returns the cycles consumed when the
    /// wake fired; None leaves the CPU stopped (including a HALT).
    fn stopped_supervisor_check<B: AddressBus>(&mut self, bus: &mut B) -> Option<i32> {
        if self.stopped != STOP_LEVEL_STOP || self.s_flag != 0 || self.is_halted() {
            return None;
        }
        self.stopped = 0;
        self.internal_cycles(4);
        // PC sits past the STOP opcode and its SR operand word.
        self.ppc = self.pc.wrapping_sub(4);
        Some(4 + self.exception_privilege(bus))
    }

    /// Halt the CPU.
    pub fn halt(&mut self) {
        self.clear_execution_pipeline_state();
        self.stopped |= STOP_LEVEL_HALT;
    }

    /// Stop the CPU (STOP instruction).
    pub fn stop(&mut self, new_sr: u16) {
        self.clear_execution_pipeline_state();
        self.set_sr(new_sr);
        self.stopped |= STOP_LEVEL_STOP;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_fetch_stream_timing_covers_020_and_030_families() {
        for cpu_type in [
            CpuType::M68EC020,
            CpuType::M68020,
            CpuType::M68EC030,
            CpuType::M68030,
        ] {
            assert!(timing_uses_full_fetch_stream(cpu_type));
        }
        for cpu_type in [
            CpuType::M68000,
            CpuType::M68010,
            CpuType::M68040,
            CpuType::M68060,
        ] {
            assert!(!timing_uses_full_fetch_stream(cpu_type));
        }
    }
}
