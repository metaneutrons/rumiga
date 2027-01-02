# WinUAE and FS-UAE comparisons

The Python launchers prepare the experiments, verify input identities and
capture data from the external emulators. [uae.py](uae.py) builds the
[host evaluator](../examples/uae) with Cargo's locked dependency graph.
The evaluator checks observer effects and ordered windows, projects the
signals from each format and reports differences. All of this runs outside
the hardware crates.

Use these checks from the workspace root with no private media or UAE build.

```sh
cargo test --locked --example uae
python3 -IB tools/conformance/references/test_cases.py
```

The second command also tests the Python 3.11+ adapters against the real Rust
executable. The internal request contains JSON metadata and paths to binary
streams. Long boot comparisons read dispatches in order and seek directly
to the requested video checkpoints. Keep the candidate and reference at
their recorded origins. FS-UAE cannot establish the count of STOP polls
or individual disk grants. An unobserved signal cannot certify agreement.

For live comparisons, use the WinUAE build below and a local copy of the
[FS-UAE 3.2.35 release archive](https://github.com/FrodeSolheim/fs-uae/releases/tag/v3.2.35).
Set `REF` to the trusted builder checkout and `ARCHIVE` to the release
`.tar.xz`. The two interrupt suites use the same synthetic programs.

```sh
python3 -IB tools/conformance/references/interrupts.py "$REF"
python3 -IB tools/conformance/references/fsuae.py "$REF" "$ARCHIVE"
```

The FS-UAE suite reports [known differences](../cases/interrupts/README.md)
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

For fresh observations use a separate, trusted checkout of the
[reference builder](../../../scripts/winuae).
Build its pinned Unix target with Ninja and keep the build tree. From this
repository run the following with `REF` set to that checkout's absolute path.

```sh
python3 -IB "$REF/scripts/winuae/build_reference.py"
python3 -IB tools/conformance/references/winuae.py "$REF"
```

The second command verifies the builder fingerprint and revision, recompiles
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
