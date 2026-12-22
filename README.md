# Rumiga

Rumiga is an experimental Amiga emulator written in Rust. Its first target is
a **PAL Amiga 500 with a Motorola 68000, the Original Chip Set (OCS) and
512 KiB of chip RAM**. The baseline has no expansion RAM. An extra 512 KiB of
slow RAM is a separate test configuration.

The goal is to reproduce the same observable hardware behavior as a matching
WinUAE or FS-UAE configuration. The [private FS-UAE comparison](evidence/README.md#a500-differential-run-with-fs-uae)
checks all 13,482,178 instruction starts in a 1,200-field Kickstart 1.3
boot with one empty drive. It compares timing, CPU registers, interrupts,
DMA control and Copper pointers against FS-UAE 3.2.35.
The CPU runs on a scanline budget. [Timing tests](crates/rumiga-core/tests/cia_timing.rs)
cover CIA waits, the keyboard startup handshake, timer interrupts, STOP,
chip RAM refresh, beam reads and contention between OCS bitplane DMA,
the CPU, Copper and blitter. Mid-line register changes and transfers
spanning scanlines still limit cycle accuracy.

## Run a first experiment

Install Rust with [rustup](https://rustup.rs/). From the repository root,
run a small 68000 program that sets up the Copper, the Amiga's display
coprocessor. The test builds its own ROM in memory.

```sh
cargo test --locked -p rumiga-core --test ocs_regressions \
  color_change_inside_a_visible_line_keeps_both_colors -- --exact
```

The [Copper list](crates/rumiga-core/tests/ocs_regressions.rs) starts with
a red background, waits until partway through raster line 64, then switches
to blue. The test checks the pixels in the framebuffer.

| Raster line | Expected result |
| --- | --- |
| 63 | Red is visible |
| 64 | A run of red pixels followed by blue pixels |
| 65 | Blue is visible |

This verifies the order of the colors. The exact pixel where the change
takes effect still needs a timing reference.

## Test the core

```sh
cargo test --locked
```

The default packages build with the [pinned Rust toolchain](rust-toolchain.toml).
They need no Kickstart image, Node.js installation or embedded SDK.

- [CPU comparisons](crates/rumiga-core/tests/cpu_differential.rs) run selected
  instruction sequences on `m68k` and the independent `m68000` interpreter.
  They compare registers, condition codes and memory after each instruction.
- [OCS regressions](crates/rumiga-core/tests/ocs_regressions.rs) cover Copper
  writes, sprite DMA, Paula volume and the preservation of guest memory
  during vertical blanking.
- [Display tests](crates/rumiga-core/tests/minimal_display.rs) use a synthetic
  ROM to set up a bitplane and inspect the resulting pixels.

## Run with Kickstart 1.3

Supply your own 256 KiB A500 ROM. Set `RUMIGA_A500_KICK13_ROM` to its absolute
path or place it at `assets/kick.a500.34.005.rom`. This command selects only
the A500 tests, leaving A1200 and hard disk tests out of the run.

```sh
cargo test --locked --release -p rumiga-core --test boot_test \
  kickstart_13_ -- --ignored --test-threads=1
```

The [boot tests](crates/rumiga-core/tests/boot_test.rs) check reset vectors,
CPU progress and display activity. To inspect the output, follow the
[desktop capture instructions](evidence/README.md#local-a500-capture).
A `measured` result means that the capture and its metadata passed validation.
Verifying a boot milestone requires a separate comparison with a reference.
Keep ROMs, disk images, traces and captures local.

## Where to work

| Component | Role |
| --- | --- |
| [`rumiga-core`](crates/rumiga-core/src/) | Machine state, memory bus, chipset and scanline scheduling |
| [`m68k`](docs/m68k.md) | Runtime CPU pinned to a tested commit of the [fork](https://github.com/metaneutrons/m68k-rs/tree/next) |
| [`m68000`](crates/m68000/) | Reference interpreter for differential tests |
| [`rumiga-platform`](crates/rumiga-platform/) | Boundary between the machine and host services |
| [`rumiga-desktop`](desktop/) | Optional local diagnostics, input replay and frame capture |

The core supports `std` and `no_std` with an allocator. Firmware, web/REST
and networking development is frozen. See the [architecture](ARCHITECTURE.md),
[toolchain](TOOLCHAIN.md) and [CI checks](CI.md) for build details.
[Earlier plans and results](docs/archive/pre-phase0/README.md) are historical.

For an emulation fix, start with a reproducible guest program. Record the
machine configuration and the first register, memory or timing difference
against a named reference. Add a regression test before changing the device
model. See the [emulation rules](AGENTS.md) and [contribution guide](CONTRIBUTING.md).

## License

Rumiga is distributed under [GPL-3.0-only](LICENSE). Imported components
retain their [third-party notices](THIRD_PARTY.md). See the
[provenance policy](docs/provenance/VELLUM_REUSE.md) for source reuse.

External contributions accepted under [Contribution Licence v1](CONTRIBUTION-LICENSE.md)
([Deutsch](CONTRIBUTION-LICENSE.de.md)) are also available under
[Apache-2.0](LICENSES/Apache-2.0.txt). See the
[acceptance instructions](CONTRIBUTING.md#contribution-licence).
