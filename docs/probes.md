# Board and CPU probes

With Rustup installed, run the following from the repository root.
Cargo selects the pinned compiler. The tests use synthetic ROM contents.

```sh
cargo xtask --help
cargo test --locked -p rumiga-xtask
cargo test --locked -p rumiga-core --test session --test fences
cargo test --locked --test reference --test edges
cargo test --locked --test interrupts --test intreq --test cia --test paula --test peripherals --test rtl
cargo test --locked --test drive --test dmal --test serial --test disk --test df0
cargo test --locked --test sequencer --test copper_bus --test copper
cargo test --locked --test blits --test blitter_bus --test blitter
cargo test --locked --test playfield --test bitplane_bus --test bitplanes
cargo test --locked --test shifters --test video --test denise
cargo test --locked --test sprite_slots --test sprite_mixer --test sprites
cargo test --locked -p rumiga-paula -p rumiga-conformance --test audio
cargo test --locked --test joy --test pot --test ports --test inputs
cargo test --locked --example uae
cargo test --locked --workspace
cargo check --locked -p rumiga-core --lib --no-default-features --target riscv32imafc-unknown-none-elf
```

The [board tests](../crates/rumiga-core/tests/bench.rs) drive memory selects
and the overlay line at explicit ticks. The [session tests](../crates/rumiga-core/tests/session.rs)
switch between 512 KiB Chip RAM alone and the same board with 512 KiB
slow RAM. Restore repeats a pending read across an E-clock edge.
The [storage tests](../tools/conformance/tests/storage.rs) rotate two caller-owned
buffers and measure allocations. The host owns the allocation counter.

The [CPU probes](../tools/conformance/references/README.md) run the
[portable m68k interpreter](https://github.com/metaneutrons/m68k-rs/tree/13d4491703081ffd125fe2232beb52b979e776d8)
and compare twelve short windows with WinUAE. They cover 68000 bus
contention and an experimental EC020 instruction port for sequential NOP
and MOVE.L (An),Dn. The scripted requester remains available independently.

The [A500 interrupt probes](../tools/conformance/cases/interrupts/README.md)
run from reset through STOP and the interrupt handler. Two CIA timers drive
Paula through the board. Four windows match WinUAE. FS-UAE 3.2.35 first
differs at tick 48 on VERTB. Separate tests drive TOD inputs and Paula's
receive FIFO. The [INTREQR probes](../tools/conformance/cases/interrupts/README.md#external-request-readback)
separate readable PORTS and EXTER bits from the interrupt level on the CPU pins.

The [Minimig RTL probes](../tools/conformance/cases/rtl/README.md) drive CIA
and Paula directly. All 275 register and interrupt checkpoints agree.
The strict comparison finds timing differences on 2,996 of 7,180 edges.

The [DF0 probes](../tools/conformance/cases/disk/README.md) exercise PAL DD
rotation, sync, bidirectional DMA, CPU contention and ejection. The default
spindle reader matches WinUAE in 12 of 23 programs. Five WORDSYNC probes
and six receive phase probes expose different sampling times or data.
The optional buffered DD reader matches all 23 programs on the measured
streams. FS-UAE raises VERTB earlier
and handles the final DMA word differently. Both references agree with
Rumiga on disk change.

The [Copper probes](../tools/conformance/cases/copper/README.md) execute
22 lists from cold reset on the PAL A500. CPU dispatches, Chip RAM grants,
reads and register writes match WinUAE. FS-UAE 3.2.35 diverges during
the initial CIA setup.

The [Blitter probes](../tools/conformance/cases/blitter/README.md) cover
area copies, masking, shifts, fills, line drawing, CPU priority and
Copper waits. All 37 cold programs match WinUAE on the measured streams.
FS-UAE agrees on destination addresses and data in 30 of the 33 programs
that write RAM.

The [bitplane probes](../tools/conformance/cases/bitplanes/README.md) cover
OCS low and high resolution, signed modulos and bus contention with the
CPU, Copper and Blitter. All 46 programs match WinUAE on the measured
streams. FS-UAE starts the first fetch one PAL line later in the basic
case.

The [Denise probes](../tools/conformance/cases/denise/README.md) compare
every pixel of the first PAL field, including the borders. All 44 fields
match WinUAE and 38 match FS-UAE. The board emits a 12-bit RGB value
every two ticks. The host chooses how to store or display it.

The [sprite probes](../tools/conformance/cases/sprites/README.md) cover all
eight OCS channels, attached pairs, playfield priority and collisions.
All 50 programs match WinUAE on CPU dispatches, sprite bus stages,
CLXDAT reads and pixels. FS-UAE agrees on 48 fields and on both
collision reads in 20 programs. Its first sprite fetch in the basic
case occurs one PAL line later.

The [audio probes](../tools/conformance/cases/audio/README.md) cover the
four Paula channels with CPU and DMA output, modulation and bus
contention. All 19 programs match WinUAE on audio DMA, DMA output and CPU
dispatch times. Interrupts are one colour clock earlier, as photographs
of an A500 require. The board emits the sample and volume of a channel at
each change. The host mixes, filters and resamples them.

The [input probes](../tools/conformance/cases/ports/README.md) cover mouse
motion, stick contacts, buttons, digital POT lines and serial keyboard
input. Queue `Input::Port` or `Input::Key` at a future board tick with
`MachineController::schedule`. WinUAE agrees on 26 of 28 CPU windows.
Two differ during keyboard synchronization. The optional polled keyboard
matches all 28 windows with WinUAE. FS-UAE differs on all CPU windows.
Both references agree with Rumiga on all 11 reads in the acknowledged
key press and release test.

The [cold-start and sync probes](../tools/conformance/cases/sync/README.md)
exercise automatic CIA-A and CIA-B time-of-day inputs. With DF0 empty,
the active picture at field 256 matches both references. The CPU trace
diverges from WinUAE during keyboard startup and from FS-UAE on the
first VERTB observation. With `--polled-keyboard` the first WinUAE
difference moves to a CIA-A TOD read in field 87.

The [Workbench replay](../tools/conformance/cases/README.md#workbench-13d)
runs 4,000 PAL fields and checks all 152 disk reads. With the default
spindle and keyboard all five sampled pictures match WinUAE pixel for
pixel. The free-memory digits differ from FS-UAE at the four desktop
checkpoints. With the buffered reader those digits also differ from
WinUAE. Neither reader reproduces the complete DMA trace. The CPU
traces diverge at the same events as with empty DF0.
Full workload qualification and the independent holdouts remain open.

## Architecture

Start with [the design](../specs/001-machine/plan.md). The first qualification
target is a PAL A500 with a 68000, OCS, 512 KiB Chip RAM and no expansion.

| Question | Authority |
| --- | --- |
| What must a user be able to do? | [Requirements and acceptance](../specs/001-machine/spec.md) |
| Which crate owns each decision? | [Motherboard and chip boundaries](../specs/001-machine/plan.md#ownership) |
| How can the running host replace a board? | [Configuration and state](../specs/001-machine/contracts/machine.md) |
| When is a transfer visible? | [Time and bus protocol](../specs/001-machine/contracts/bus.md) |
| How will we demonstrate correctness? | [Test strategy](../specs/001-machine/verification.md) |
| Where does implementation begin? | [Tasks](../specs/001-machine/tasks.md) and [milestone mapping](../specs/001-machine/tracking.md) |

Read [AGENTS.md](../AGENTS.md) before making changes.

## Design tooling

The shared [Spec Kit v1.5.1](https://github.com/github/spec-kit/releases/tag/v1.5.1)
scaffold comes from [commit 76b80b5f](https://github.com/github/spec-kit/commit/76b80b5f439b7413978c2b28c752a09f92918b3e).
It uses shell scripts and the `none` integration for a mixed Codex/Claude workflow.
The only template overrides add milestone coordination and require behavioral
tests. The [MIT notice](../LICENSES/spec-kit-MIT.txt) applies to that tooling.
Reading and editing the design requires only Markdown. To check that the
active design resolves without changing the local feature selection, run

```sh
SPECIFY_FEATURE_DIRECTORY=specs/001-machine SPECIFY_FEATURE_NO_PERSIST=1 \
  bash .specify/scripts/bash/check-prerequisites.sh --require-spec --require-tasks --include-tasks --json
```
