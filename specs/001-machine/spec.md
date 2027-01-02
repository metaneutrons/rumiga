# 001 · A programmable Amiga motherboard

Proposed for Rumiga 1.0.0. All cases below are acceptance targets. No machine
is qualified by the existence of this specification.

Use the [review checklist](checklists/requirements.md) before approving a milestone.

## User stories

1. **US1 · P1 · Reconfigure a machine.** I run a stock A500, add slow RAM,
   then select another complete board in the same host process. After each
   cold start the guest observes exactly the installed hardware. A failed
   change leaves the old session usable.
2. **US2 · P1 · Investigate a difference.** I can identify which device
   drove a transfer and which event made a value visible, including across
   the end of a line. Repeating the run with observation disabled produces
   the same guest result.
3. **US3 · P1 · Suspend and continue.** I can freeze the whole machine,
   save it with a host of my choice and continue from the same boundary
   with the same future behavior.
4. **US4 · P2 · Qualify additional boards.** I can run a fixed workload on
   each supported population, compare independent executions and distinguish
   a measurement from evidence of compatibility.

## Functional requirements

| ID | Observable requirement |
| --- | --- |
| FR-001 | One full build enumerates its available boards, components and constraints, including reasons for unavailable combinations. It supports switching between the two PAL A500 populations, A600 and A1200 without recompiling or restarting the host. |
| FR-002 | Validate every requested component, resource and immutable input before activation. A failed preparation, stale request or rejected media disposition must preserve the session and its unsaved data. |
| FR-003 | Distinguish cold replacement, reset, guest STOP, host suspend, resume and stop. Reject invalid transitions explicitly. Report the actual cut time. |
| FR-004 | Restore a complete suspended machine given matching immutable inputs. Reject malformed or incompatible state before activation. Support host-defined persistence without a file format in the hardware libraries. |
| FR-005 | Given the same population, starting state and ordered inputs, preserve bus decisions, interrupt sampling, memory changes and raw outputs across host speeds, execution chunk sizes and observation modes. |
| FR-006 | Account for contention, wait states, pipeline delays and independent clock domains, including transfers spanning a line or field boundary. Distinguish a request, grant, data effect and interrupt. |
| FR-007 | Detect the earliest unexplained divergence. Report what was measured, what was supplied as stimulus and what remains unobserved. Never present a driven experiment as a free run. |
| FR-008 | Support a safe portable hardware build with bounded storage, no operating system and no steady-state allocation. Failure to provide required storage must be explicit. |

## Success criteria

- **SC-01 · US1/US3.** In one process probe the stock and expanded address
  maps before and after a round trip. Exercise failed replacement, dirty media,
  stale inputs and suspend/restore on a scripted board. No event from a
  previous board may affect the replacement. Pass the portable build and
  allocation gates.
- **SC-02 · US2/US3.** Match the exact ordered event sequences of the
  contention, boundary, CPU and interrupt probes. From each legal cut match
  an uninterrupted run through the next transfer and interrupt. Demonstrate
  detection of a one-tick error, a duplicate write and a missing sample.
  A scripted bus alone cannot qualify the CPU adapter. Separate a
  reference's byte-polled keyboard from a wire-level run. Compare
  both on identical code and inputs, including missed acknowledgments.
  Given equal synchronizer entry ticks, require equal interrupt delivery
  for every E phase. Only the wire source can clock external CNT timers.
- **SC-03 · US1–US4.** Boot the A500 populations and A600 independently.
  Pass the public conformance suite and the agreed A500/A600 private
  acceptance runs in the [matrix](verification.md#private-matrix).
  Compare both references individually and publish no aggregate compatibility score.
- **SC-04 · US1–US4.** Switch through all populations and restore back
  across a model change in a single build. Pass the EC020 tests, both disk
  experiments, the complete A1200 matrix and independent holdouts. Require
  the [verdict rules](verification.md#verdicts) for every accuracy claim.

## Scope

PAL first. Preserve the ability to model other clocks. Exclude JIT, 68040,
expansion buses, USB, RTG, Toccata, networking, web, firmware and hardware
plugin loading from this qualification. No compatibility promise for old
snapshots, CLI flags or configuration files. Host tools for testing, input
and state round trips are in scope. No new physical hardware run is required.
