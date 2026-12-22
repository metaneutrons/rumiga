# Rumiga's m68k interpreter

Rumiga vendors the interpreter from Ben Letchford's
[m68k-rs 0.19.0](https://github.com/benletchford/m68k-rs/tree/ff2b67496f2b58185633ce32e6f45386f2519edc)
under the [MIT licence](LICENSE). The local crate is unpublished. The
upstream version identifies the source baseline. This package exposes a
subset of its API.

## Local integration

- CPU accesses go through `AddressBus`. The interpreter retains prefetch,
  bus ordering, model-specific timing and exception handling. The JIT,
  translated memory windows, optimized batch executor and trace caches
  are omitted. Safe indexing keeps `unsafe_code = "forbid"` in force.
- `std` enables the host runtime. The desktop also enables `fpu` for
  floating-point instructions. The stock `no_std` build uses `core` and
  `alloc`, retains the register representation and routes unsupported
  F-line instructions to the guest exception path. The crate has no
  external dependencies. Both profiles use the [workspace MSRV](../../TOOLCHAIN.md).
- `step` and `step_with_hle_handler` use the bus's `sampled_ipl` at
  instruction retirement. The default retains the caller's interrupt level.
  A timing-aware host can implement the existing poll and hold markers.
  Entry cycles count towards the step. For 68000 STOP, `enter_stop_68000`
  defaults to four clocks. Rumiga's timed bus advances eight clocks to
  the first IPL sample as in FS-UAE 3.2.35 `op_4e72_13`. When STOP is
  already active, waking it consumes just the entry cycles. A masked
  interrupt leaves STOP in place. HALT requires a reset. [Regression tests](tests/interrupt_entry.rs) compare the stack
  frame and timing with the cycle executor.
- The 68000 reports an untaken conditional branch before fetching the
  fallthrough stream. The default bus samples normally. Rumiga's timed
  bus retains the prior IPL sample for byte and word displacements
  except the separate `$FF` encoding, matching FS-UAE 3.2.35.
  DBcc also retains the prior sample on fallthrough, including counter
  expiry. A memory TST samples on the final prefetch and CLR.L samples
  on the last write. The default bus keeps the upstream poll points.
- For 68000 `MOVE.L Dn,(An)+` and `MOVE.L <ea>,-(An)`, the default
  `ipl_hold_move_long` retains the 0.19 poll points. Rumiga's timed
  bus follows FS-UAE 3.2.35 and samples the final prefetch for the
  former (`op_20c0_13`) and the second write for the latter (`op_2108_13`).
  Long register and immediate stores to indirect, displacement and
  indexed destinations likewise poll on the final prefetch.
  WinUAE `ab97b12f` samples earlier. Predecrement still writes the low
  word first as in WinUAE, whereas FS-UAE writes the high word first.
- On the 68000, `JSR` fetches the first target word before the stack write
  and the second afterwards. This local change to 0.19 matches FS-UAE
  3.2.35 and WinUAE `ab97b12f` (cycle-exact `op_4eb9_13`). It affects chip
  RAM contention even with unchanged nominal instruction timing.
- `CpuCore` is cloneable at instruction boundaries. Its persistent latches,
  translation entries and timing state are available to the
  [desktop codec](../../desktop/src/state/v1/cpu.rs). File formats and
  serialization dependencies belong to the host.

## Verification

Run from the workspace root.

```sh
cargo test --locked -p m68k
cargo test --locked -p m68k --no-default-features --features no_std
cargo test --locked -p rumiga-core --test cpu_differential --test suspend
cargo build --locked --release -p rumiga-core --no-default-features --features no_std --target riscv32imafc-unknown-none-elf
```

The differential test uses the independent `m68000` interpreter and
synthetic code. Private ROM runs are described in the
[evidence guide](../../evidence/README.md). Identical register sequences
can have different cycle costs across interpreter versions.
