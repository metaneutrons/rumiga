# Motherboard architecture

**Design proposal · [requirements](spec.md) · [implementation order](tasks.md)**

Build one portable machine with a replaceable population of components.
The board decides which pins connect. Chips decide what those pins mean.
The first experiment must show that a CPU access and a DMA transfer can be
ordered correctly across a line boundary. A successful boot is too weak a
test of that decision.

## Ownership

The following is a dependency graph. Each arrow points at a dependency.
Names under `crates/` have the prefix `rumiga-`. Create each package together
with its first tested behavior. The final graph is a constraint on imports.

```text
hosts/*, tools/conformance  -> core
tools/conformance          -> individual devices and signals for bench tests
core                       -> signals, cpu, memory, gary, gayle, agnus,
                              denise, paula, cia, floppy
cpu                        -> signals, pinned m68k
every other device         -> signals
signals                    -> no workspace dependencies
```

| Package | Owns | Boundary |
| --- | --- | --- |
| `rumiga-signals` | Tick, phase, line levels, strobes, widths, byte lanes, bus identities and transaction tokens | Value types only. Keep register maps, policies, profiles and logging elsewhere. |
| `rumiga-core` | Board catalog, validated wiring, sole timeline, CPU bus bridge, reset distribution, input queue, keyboard wire and optional polled sources, game port wiring, controller and MachineState | Connects components and resolves shared wires. No opcode timing, private device transitions or second slot table. |
| `rumiga-cpu` | Adapter, CPU pin protocol and complete CPU state transfer | Interpreter owns registers, exceptions, decoding and instruction microtiming. Keep cache and prefetch on the CPU side. See the [M2 port](contracts/bus.md#cpu-interface). Keep interpreter types out of the public board API. |
| `rumiga-memory` | ROM and RAM storage, bank geometry, masked byte-lane reads and writes | Responds to selects. No model selection or arbitration. |
| `rumiga-gary` | Gary selects, overlays, address aliases, bus termination and delays for its wiring | Consumes board straps and input lines. No memory backing. |
| `rumiga-gayle` | Gayle variant decoding, IDE and card register behavior, IRQ routing and waits | Model only evidenced functions. Unimplemented populated devices make a profile unavailable. |
| `rumiga-agnus` | Agnus/Alice raster, refresh, chip bus grants, DMA address generation, Copper and Blitter engines | Sole chip slot authority. Fetch results leave on wires. No framebuffer or direct RAM access. |
| `rumiga-denise` | Denise/Lisa quadrature counters, display latches, bitplane shift, sprite priority, collisions, palette and timed pixel output | No scheduling of memory fetches, scaling or CRT filter. |
| `rumiga-paula` | Disk shift, sync and FIFO, POT lines and counters, audio channels, serial, interrupt enables, requests and priority output | Requests DMA and consumes handshakes. No media rotation or direct memory writes. |
| `rumiga-cia` | One 8520, instantiated twice, with parallel ports, serial shift register, E-clock sampling, counters, ICR and TOD synchronizer | Board supplies actual input transitions for each instance. No implicit field callback. |
| `rumiga-floppy` | Drive motor, head, index, rotational phase, track bits and mutable medium | Emits and receives bits. Host decodes containers and owns backing files. |
| `hosts/*` | Config parsing, ROM lookup, image codecs, snapshot codecs, durable writes, pacing, rendering and audio delivery | Drives the controller through typed values. No hardware decision depends on host time. |

Put distinct chip **families** in crates. Keep variant quirks as typed
capabilities or small private implementations next to the affected latch.
Copper and Blitter share Agnus's slots, pipeline and register inputs. Keeping
them as modules makes an extra arbitration API unnecessary. Two CIAs use
identical code and different wires. Start small glue functions inside the
board when there is no independent device to test. Extract the corresponding
package with its first stand-alone truth table. No crate per board.

## Wiring and data flow

A board holds concrete devices by value, with large storage supplied at
construction. Give each device typed input and output structures. Inspect
outputs through immutable borrows, resolve wires, then commit a bounded
transition through an exclusive borrow. The core owns the wiring function.
Inputs that do not change need no queue entry. Keep per-cycle calls statically
dispatched. No shared mutable machine handles or one thread per chip.

- **Register writes.** The active decoder selects a custom bus cycle. Address,
  data, lanes, origin and strobe reach each connected listener. A Copper
  COLOR00 write and a CPU write use the same path after bus selection.
  Denise/Lisa owns palette visibility. A BPLCON0 strobe can feed separate
  display and DMA latches with different delays. Eliminate a writable global
  register mirror. Map shared register names once in the custom bus protocol.
- **Disk read.** A drive supplies bits to Paula. DSKLEN strobes reach the
  participating control logic. Paula owns the serial word and FIFO state.
  Agnus owns chip address, slot eligibility and transfer progression. Encode
  length reload, channel gating and completion in an explicit handshake
  tested against traces. A grant reserves a word. The actual RAM strobe
  commits the transfer. Any distinct pointer or count edge must have a named
  owner and test. DSKBLK reaches Paula's interrupt logic separately.
- **Interrupt.** The keyboard drives SP and CNT. The CIA resolves the
  pins, clocks its timers and shift register, and synchronizes completed
  transfers. Gary and the CIA use the same E landmarks in `rumiga-signals`.
  A CIA asserts its pin, wiring routes it to the relevant
  Paula input, and CPU sampling observes the resolved IPL at the CPU's poll
  point. Acknowledge, clearing a source and clearing INTREQ are distinct
  events. A host observer cannot request a destructive register read.

## Composition and timing

Use the [configuration contract](contracts/machine.md) for admission, board
changes and continuation. Use the [bus contract](contracts/bus.md) for time,
transaction lifetime and CPU integration. These contracts own the details.
Keep traces, reference adapters and comparison logic in the
[verification harness](verification.md). The reference execution path is a
simple tick stepper. Optimize only after proving skip intervals equivalent
on the same traces. The embedded build must run that same state machine.

## Public surface

Keep host-facing names in `rumiga-core`. Expose the catalog, controller,
typed configuration, state views, timestamped external inputs and raw output
sinks. Re-export required value types. The host can discover available sockets
and revisions without importing individual chip packages. A standalone
device bench may depend directly on the package it exercises.

Use a closed enum for each populated socket that has multiple implementations.
Choose its variant when building the board. A profile is a set of choices
for typed sockets with validated wiring. Keep fixed connections as ordinary
fields. A future expansion slot needs its own bus contract only when its
first supported device supplies a concrete use case. Avoid a universal
`Device::tick(&mut Machine)` interface.

The minimal headless host resolves inputs, builds one controller, queues
timestamped actions, runs to successive fences, drains bounded output and
can hand the frozen state to a codec. Place tracing at pin and transaction
boundaries with a no-op sink in the portable path. A full diagnostic buffer
must surface a capture error without changing the simulated outcome.

## Decisions from prior work

| Input | Reuse | Guardrail |
| --- | --- | --- |
| [Copperline](https://github.com/CopperlineHQ/Copperline/tree/ff91d34025d9e2109c5ca849d23015ebbca4efa7) | Explicit bus decisions and device-level probes | Preserve distinct grant and data times. Hold deferred video rendering to pixel and collision tests. |
| [WinUAE](https://github.com/tonioni/WinUAE/tree/877cde8bb3df2c141b5c0847f40da7ca04b30189) and [FS-UAE](https://github.com/FrodeSolheim/fs-uae/releases/tag/v3.2.35) | Independent reference runs, ordering hypotheses and adverse cases | Both share UAE ancestry. Disagreements require investigation. No reference dependency in production. |

These are design and test references. Reimplement documented behavior and
preserve provenance for any reused code or fixture. Review licensing before
import. The [hardware manual](https://amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0004.html)
provides the functional partition. Register manuals alone do not establish
subcycle delays or every later chipset revision.

## Milestones

| ID | Bounded outcome | Coverage | Depends on |
| --- | --- | --- | --- |
| M1 | Two scripted board populations and reversible suspension | FR-001–004, FR-008, SC-01 | — |
| M2 | Contended transfers and the CPU feasibility decision | FR-004–007, SC-02 | M1 |
| M3 | Qualified A500 and A600 | FR-001–008, SC-03 | M2 |
| M4 | Qualified A1200 and cross-board restore | FR-001–008, SC-04 | M3 |

### M1 Board bench

Build the smallest board with real decoding, memory, time and a scripted
requester confined to tests. Validate both A500 populations without ROMs.
Never list a scripted bench as an emulated CPU.

### M2 CPU decision

Prove 68000 accesses under contention and an early EC020 fetch/cache probe
before growing the chipset. If the interpreter cannot expose a required edge
or resume state, fix the narrow CPU contract on a fork topic and repeat.
Block qualification at the missing edge. Never compensate with a speed factor.

### M3 Classic boards

Implement only evidenced peripheral behavior, first OCS, then ECS and Gayle.
Exercise both glue paths, cold selection and full state transfer. Preserve a
stand-alone regression for each first difference before proceeding to AGA.

### M4 AGA board

Complete Alice, Lisa and EC020 coverage. Isolate disk blocks 16–19 before
changing instruction costs. Require an unforced reproduction, a causal test,
an unaffected neighbor and a full rerun. Rerun M3 after every shared change.

## Transition to v1

Keep the existing project available for differential testing. Before any
separately approved publication, review licensing, contribution policy,
distribution gates and outstanding branches. Record the old tip, preserve it
and import the reviewed tree on a normal topic branch of the existing
repository. Compare Git tree IDs against the approved snapshot before and
after merge. Keep review history intact. No publication or history rewrite
is part of this design.
