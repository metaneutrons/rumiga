<p align="center">
  <img src="docs/images/rumiga.png" width="144" alt="rumiga's rust-coloured gear with a chequered sphere">
</p>
<h1 align="center">rumiga</h1>
<p align="center"><strong>An Amiga motherboard, simulated in Rust.</strong></p>
<p align="center">
  <a href="https://github.com/metaneutrons/rumiga/actions/workflows/ci.yml"><img src="https://github.com/metaneutrons/rumiga/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI on main"></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/Rust-no__std-b54016" alt="Rust no_std"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-41536b" alt="GPL-3.0-only"></a>
</p>
<p align="center">
  <a href="#run-a-probe">Run a probe</a> ·
  <a href="#inside-the-board">Architecture</a> ·
  <a href="FINDINGS.md">Findings</a> ·
  <a href="#where-i-want-to-use-rumiga">Applications</a> ·
  <a href="CONTRIBUTING.md">Contribute</a>
</p>

> [!WARNING]
> **Research project · work in progress · unsuitable for production.**
> The current interface is a headless test harness. Expect incomplete devices,
> timing differences and changes to the API. Use disposable copies of disks.

The Amiga's CPU has company on the memory bus. A sprite fetch can delay a
Blitter write just long enough for the 68000 to see the busy bit and go
round a loop once more. By the time the screen looks wrong, the event
that caused it may be thousands of instructions in the past.

rumiga aims to reproduce those interactions from power-on, down to the
bus transfer and the instant a signal becomes visible. Given the same
board, media and timed inputs, a run should produce the same events on
a desktop and on a microcontroller. It should also be possible to stop
between two events, restore the machine and get the same continuation.

## What works today

The first target is a **PAL Amiga 500** with a 68000, OCS, 512 KiB of
Chip RAM and no expansion. An additional 512 KiB of slow RAM is a
separate configuration. The EC020 work is an interpreter experiment.
Full A600 and A1200 machines remain research targets.

The A500 boots Kickstart 1.3, loads Workbench 1.3D from DF0 and opens
the disk window after a replayed double-click. The
[4,000-field replay](tools/conformance/cases/README.md#workbench-13d)
illustrates how I judge that result.

| Observation | Result with the default spindle and keyboard |
| --- | --- |
| Five selected pictures | All five match WinUAE pixel for pixel. |
| Desktop against FS-UAE | The free-memory digits differ at four checkpoints. |
| All 152 disk reads | The DMA stream still diverges. A matching picture can hide a timing error. |

## Run a probe

Install [rustup](https://rustup.rs/) and run these synthetic device tests
from the repository root.
No Kickstart ROM, disk image or UAE installation is needed.

```sh
cargo test --locked --test intreq
cargo test --locked --test rtl
```

The first test moves an interrupt across a CPU read.
[PAULA-001](tools/conformance/findings/PAULA-001.toml) explains why four ticks
matter. The second checks CIA and Paula against 275 recorded Minimig command
boundaries and tests that a transient difference survives later agreement.

### Compare every clock edge

The [Minimig runner](tools/conformance/cases/rtl/README.md) runs in Rust.
Install Icarus Verilog and curl for a live simulation. The first command
fetches three pinned Verilog modules, verifies their hashes and saves the run.
The second uses the cached sources and checks command boundaries only.

```sh
cargo xtask compare minimig --fetch --keep
cargo xtask compare minimig --checkpoints-only
```

**The strict comparison currently exits with 1.** Across 16 cases, 2,996
of 7,180 edges differ. All 275 command boundaries agree, so the second
command reports the same differences and exits with 0. Exit 2 indicates
a setup or evidence error. Use `--replay` with a saved `minimig.txt` to
repeat the comparison without Icarus.

### Compare WinUAE and FS-UAE recordings

The [Rust evaluator](tools/conformance/examples/uae) compares CPU starts,
interrupts, DMA, input events and raw RGB565 pixels. It reports the first
difference even if the two machines later agree. For example, FS-UAE exposes
the endpoints of a STOP interval. The report marks the intervening polls
as unobserved.

The synthetic tests need no emulator or private media. For
[live measurements](tools/conformance/references/README.md), set `ARCHIVE`
to the FS-UAE 3.2.35 source tarball. Build the pinned references once
and reuse them across suites.

```sh
cargo test --locked --example uae
cargo xtask reference build winuae
cargo xtask reference build fsuae --archive "$ARCHIVE"
cargo xtask compare windows
cargo xtask compare disk --all
```

The last command checks both emulators. It currently returns 1 for known
differences. Exit 2 indicates a setup or evidence error. The Rust runner
checks that added probes leave CPU recordings unchanged. It uses synthetic
ROMs and blank disks for the public cases.

### Check the workspace

rumiga's tests, reference adapters, findings register and CI checks run
without Python. Use `cargo xtask --help` to list the Rust commands.
The hardware crates have no dependency on these host tools. The optional
Spec Kit scripts have their own prerequisites.

```sh
cargo xtask policy
cargo xtask findings check
cargo test --locked --workspace
cargo check --locked -p rumiga-core --lib --no-default-features --target riscv32imafc-unknown-none-elf
```

See the [probe catalogue](docs/probes.md), [reference builds](tools/conformance/references/README.md)
and [private workload instructions](tools/conformance/cases/README.md).
Supply your own ROMs and disks for boot tests.

## Inside the board

![The host calls the machine controller. A common timeline connects the interpreter, memory and Amiga devices through the board.](docs/images/board.svg)

The board connects the chips. Each chip owns its latches. An operation
has distinct times for the request, bus grant, data transfer and the
moment another device can see its result. One PAL colour clock spans
eight simulation ticks.

| Boundary | Responsibility |
| --- | --- |
| [Core](crates/rumiga-core) and [signals](crates/rumiga-signals) | Select a supported configuration at runtime, route pins, order events and own the complete machine state. |
| [CPU adapter](crates/rumiga-cpu), [Gary](crates/rumiga-gary) and [memory](crates/rumiga-memory) | Connect the [m68k interpreter](https://github.com/metaneutrons/m68k-rs) to bus cycles, address decoding, RAM and ROM. |
| [Agnus](crates/rumiga-agnus) and [Denise](crates/rumiga-denise) | Arbitrate Chip RAM, run the Copper and Blitter, fetch graphics data, shift pixels and evaluate collisions. |
| [Paula](crates/rumiga-paula), [two 8520 CIAs](crates/rumiga-cia) and [DF0](crates/rumiga-floppy) | Model interrupt requests, timers, serial pins, disk transfer and drive mechanics. Audio emulation is incomplete. |
| [Host and test harness](tools/conformance) | Own files, persistent formats, input recordings, presentation and wall-clock pacing. |

Hardware crates use safe Rust and support `no_std`. Changing the hardware
configuration builds a fresh board inside the running host. See the
[design](specs/001-machine/plan.md), [time and bus contract](specs/001-machine/contracts/bus.md)
and [machine state contract](specs/001-machine/contracts/machine.md).

## How I investigate differences

1. **Fix the experiment.** Pin the reference revision and configuration.
   Start cold with identical inputs. Check that the observer leaves the
   reference execution unchanged.
2. **Find the first unequal event.** Compare instruction starts, memory
   grants, data, interrupt pins and raw pixels. Trace the first mismatch
   back through the devices that could have caused it.
3. **Isolate the cause.** Reduce the workload to a small program and
   change one variable at a time. Include a nearby case that should
   stay unchanged. Look for an independent measurement.
4. **Test the explanation.** Add a failing regression, correct the
   responsible component, then repeat the original workload and
   [independent holdouts](specs/001-machine/verification.md).

| Reference | What I use it for |
| --- | --- |
| [WinUAE](https://github.com/tonioni/WinUAE) and [FS-UAE](https://github.com/FrodeSolheim/fs-uae) | Instrumented runs of the same programs. They share UAE ancestry, so agreement alone cannot establish hardware behaviour. |
| [Minimig-AGA for MiSTer](https://github.com/MiSTer-devel/Minimig-AGA_MiSTer) | Drive CIA and Paula with identical inputs in Rust and an RTL simulator. Compare [clock edges and command boundaries](tools/conformance/cases/rtl/README.md#reference-observations) separately. |
| [Copperline](https://github.com/CopperlineHQ/Copperline/tree/ff91d34025d9e2109c5ca849d23015ebbca4efa7) | Review how another Rust emulator structures bus decisions, device tests and rendering. I use its source for architectural comparison. |
| [Hardware evidence](specs/001-machine/verification.md#evidence-model) | Compare with documented Amiga behaviour and identified measurements. A photograph can establish a visible outcome while leaving the exact interrupt edge unresolved. |

### Findings and upstream reports

Each independently testable finding has a stable ID and a
[small TOML record](tools/conformance/findings/PAULA-001.toml).
It preserves the first difference, the result for each reference, the
current interpretation and what would settle it. The generated
[findings register](FINDINGS.md) retains verified fixes. Recording a
disagreement never makes a strict comparison pass.

When a reduced case points to another project, I share the reproducer,
configuration and counterexamples with its maintainers. Examples include
[WinUAE #780 on A600 bus cycles](https://github.com/tonioni/WinUAE/issues/780),
[#781 on masked TOD alarms](https://github.com/tonioni/WinUAE/issues/781)
and [#801 on CIA interrupt acknowledgement](https://github.com/tonioni/WinUAE/issues/801).
CPU changes go to [m68k-rs](https://github.com/benletchford/m68k-rs/pull/320)
so other machines can use them too.

## Where I want to use rumiga

### [Next Stop: Everywhere](https://nextstop.metaneutrons.cc/en)

<p align="center">
  <a href="https://nextstop.metaneutrons.cc/en"><img src="https://nextstop.metaneutrons.cc/og-en.png" width="600" alt="Next Stop: Everywhere adventure game preview"></a>
</p>

I want to explore using rumiga in my point-and-click adventure. This is a
planned integration.

### [Guition JC1060P470C_I_W_Y](https://www.guition.com/esp32p4-display-module/7-inch-esp32p4-display-module)

<p align="center">
  <a href="https://www.guition.com/esp32p4-display-module/7-inch-esp32p4-display-module"><img src="docs/images/guition.svg" width="600" alt="Concept of a seven-inch Guition display showing a real Workbench 3.1 session"></a>
</p>

A self-contained Amiga emulator on a seven-inch ESP32-P4 touchscreen. The
mockup maps a real WinUAE capture of Workbench 3.1 to the 1024 × 600 panel.
The hardware port is planned.

## License and contributions

rumiga is licensed under [GPL-3.0-only](LICENSE). The [Spec Kit tooling](LICENSES/spec-kit-MIT.txt)
has its own MIT notice. The Workbench screen and linked game artwork belong
to their respective rights holders. No ROMs or disk images are distributed.

Reproducible bug reports, hardware observations and focused patches are
welcome. Start with the [contribution guide](CONTRIBUTING.md) and
[findings workflow](tools/conformance/findings/README.md). External contributors
must sign off their commits and accept [Contribution Licence v1](CONTRIBUTION-LICENSE.md)
on each PR. That grant covers their contributions under [Apache-2.0](LICENSES/Apache-2.0.txt).
rumiga as a whole remains GPL-3.0-only.
