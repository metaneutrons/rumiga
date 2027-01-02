# WinUAE and FS-UAE comparisons

The [Rust runner](../examples/uae) builds pinned external emulators, verifies
inputs and evaluates recordings. Public probes use the same Rust program
generators for both emulators and Rumiga. The runner reads long CPU and DMA
streams in order and seeks to individual video checkpoints. FS-UAE cannot
establish the number of STOP polls or individual disk grants. Those signals
remain unobserved.

## Quick start

Run from the workspace root. The first two commands need no UAE installation,
private media or reference checkout.

```sh
cargo test --locked --example uae
cargo test --locked -p rumiga-xtask
```

For live comparisons install the native build prerequisites for WinUAE Unix
(CMake and Ninja) and FS-UAE (configure and Make). On macOS the builder
looks up SDL2 and gettext with Homebrew. Set `ARCHIVE` to the local
[FS-UAE 3.2.35 release tarball](https://github.com/FrodeSolheim/fs-uae/releases/tag/v3.2.35).
The builder checks its [SHA-256](../../../specs/001-machine/verification.md).
Use `--repo PATH` on the WinUAE build to export a local Git snapshot at the
recorded revision instead of fetching it.

```sh
cargo xtask reference build winuae
cargo xtask reference build fsuae --archive "$ARCHIVE"
cargo xtask compare interrupts
cargo xtask compare interrupts --fs-only
cargo xtask compare disk --all
```

Keep the local build trees under `target/winuae` and `target/fsuae`.
Move an old build aside before rebuilding. Suite-specific hooks are compiled
in temporary directories. By default comparisons use WinUAE. For dual suites,
`--all` adds the local FS-UAE build and `--archive "$ARCHIVE"` builds a fresh
temporary FS-UAE reference instead. Use `cargo xtask --help` for suite names.
The separate FS-UAE behavioral controls (`--fetch-control` or
`--blitter-control` on the build command) live under `target/fsuae-control`
and never enter a baseline comparison.

Exit 0 means the selected checks passed, 1 means a measured difference,
and 2 means invalid evidence or a setup error. The FS-UAE suite reports [known differences](../cases/interrupts/README.md)
and exits with 1. Check the first differing event before interpreting
totals. An invalid recording or a failed build is an error, never a match.
See the [case catalogue](../cases/README.md) for private workloads.

## M2 interpreter and bus probes

[Windows](windows.txt) contains ordered `tick:kind:hex-address` tuples.
The observations come from [WinUAE Unix 877cde8b](https://github.com/tonioni/WinUAE/tree/877cde8bb3df2c141b5c0847f40da7ca04b30189).
Each tick is 1/8 CCK. Preserve record order when two dispatches share a tick.
The experiments test the synchronous interpreter interface. They do not
establish cycle accuracy for a complete computer.

## Reproduce

Run the candidate against the frozen measurements after provisioning Cargo.

```sh
cargo test --locked --test reference --test edges --test fences --test bus --test slots --test compare
```

With the pinned WinUAE build above, run the following command.

```sh
cargo xtask compare windows
```

The command verifies the builder fingerprint and revision, recompiles
two instrumented translation units into a temporary directory, then runs
each ROM twice. The complete one-field CPU trace from the normal reference
must remain byte-identical with the extra probes. The command fails on a
difference against the frozen windows. It never rewrites them. Only the
specified windows are compared with Rumiga. The verified binary reproduced
all recorded windows.

Both PAL references use real CPU speed, 24-bit addressing, cycle-exact CPU,
memory and blitter, seed 34952, zeroed RAM, synchronous Denise, no JIT,
no expansion, a blank write-protected disk and no host input. A500 uses
OCS, 68000 and 512 KiB. A1200 uses AGA, 68020 in 24-bit mode and 2 MiB.
[Guest words](../roms/) are original big-endian hex. The runner supplies
SSP $4000, the reset PC eight bytes into ROM and a final BRA.S loop.
No commercial ROM, game or real computer is needed.

## Observation boundaries

- `pc` comes from the cycle-exact dispatch hook in `newcpu.cpp`. `miss`
  follows `start_020_cycle_prefetch`. `hit` records a matching instruction
  cache line. Add `ce020_cycle_remainder / 64` to the coarse time. Reject
  fractions smaller than one tick. See also `include/cpu_prefetch.h`.
- `strobe` is the point immediately after `dma_cycle` in the chip access
  paths of `custom.cpp`. In the tested RAM port, grant and data strobe
  coincide. Read/write direction and data are checked separately in Rust.
  This observer does not establish propagation delays on other ports.
- `rmw92` through `rmw96` move ADDQ.W #1,(A0) across the horizontal
  strobe and refresh slots, one NOP at a time. The first trial with a
  two-CCK slot origin already delayed the write in `rmw92` by one CCK.
  Slot zero follows both reset prefetches at tick 32. The reference
  executes CIA overlay setup and loads A0. Rumiga supplies the overlay
  pin, A0 and the initial time, then executes the operand read, prefetch
  and write itself. `movem` adds register setup, four ordered writes
  and two byte accesses. The first dispatch after setup is tick 312.
- `copper` and `idle` differ only in Copper DMA enable. Both machines
  install a list in Chip RAM from reset. The first RMW takes 56 versus
  48 ticks. The [full list probes](../cases/copper/README.md) also
  compare the preceding setup and subsequent bus activity.
  The separate exclusive-port rollover at tick 800 is synthetic.
- `cold` starts with reset vector values already available, a cold queue
  and cache disabled. Compare six external fetches and nine dispatches.
  Vector reads are visible at the origin. Power-on reset duration is
  outside the comparison. `warm` enables CACR and loops on WinUAE.
  Compare four NOPs from the third entry relative to that dispatch.
  Rumiga fills the cache and directly re-enters at the same alignment.
  The local instruction addresses are relative to ROM. No branch or
  MOVEC timing is inferred. Disabling the cache must restore traffic.
- `aligned` and `split` compare consecutive MOVE.L (A0),D0 reads from
  $40000 and $40002. Rumiga supplies the port, A0, overlay release
  and a queue fill starting at 174 for the first dispatch at 200.
  Only dispatch and chip data edges are compared here. The test socket
  uses the shared low RAM range and a synthetic 32-bit port. No A1200
  population is admitted by the board catalog.

The [CPU topic](https://github.com/metaneutrons/m68k-rs/commit/d4223030aa0391c8f8634649d0307c886bf4b2bf)
separates 68000 program reads from operand reads and reports the 020
queue advance after a sequential NOP or MOVE.L (An),Dn. The old port
reported both initial instruction words as data and omitted the 020 edge.
The CPU adapter retains the experimental supervisor queue, holding register,
cache and overlap credit between calls. Missing progress invalidates the run.
No timing inference from a nominal 020 total is permitted.

[Interrupt tests](../../../crates/rumiga-core/tests/fences.rs) drive IPL
directly. They check the pinned interpreter's `service_interrupt`,
`enter_stop_68000` and `finish_m68000_div` contracts, including the
already charged four-clock acknowledge. These are synthetic callback and
stack checks. The WinUAE windows do not measure interrupt pins. The M2
slot rule uses FS-UAE source inspection. The separate list probes execute
both references. No physical hardware measurement is claimed.
