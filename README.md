# Rumiga

Rumiga is an experimental Amiga emulator written in Rust. Its two PAL test
machines are an **Amiga 500** with a 68000, OCS and 512 KiB of chip RAM
and an **Amiga 1200** with a 68020, AGA and 2 MiB of chip RAM. Neither
machine has expansion RAM. An A500 with 512 KiB of additional slow RAM
is a separate configuration, as is an A500 with NTSC timing.

## Game tests against FS-UAE

Both games reach the first playable level from a cold start. Rumiga and
FS-UAE 3.2.35 follow the same instruction sequence and finish every field
at the same relative clock in these recorded runs.

| Game and test configuration | Input in the first level | PAL fields | Matching instruction starts |
| --- | --- | ---: | ---: |
| [Turrican II](evidence/README.md#turrican-ii-first-playable-level) · A500, Kickstart 1.3 | Move right and fire | 4,250 | 53,684,693 |
| [Super Stardust](evidence/README.md#super-stardust-first-playable-level) · A1200, Kickstart 3.1 | Press and release fire | 8,100 | 283,978,323 |

The [Turrican II replay](scripts/fsuae/turrican2-level.input) keeps disk 1
in DF0. The [Super Stardust replay](scripts/fsuae/stardust-level.input)
uses disks 1 → 6 → 1 → 2. In field 7,951 both CPUs enter the firing
routine. After release both skip it in field 7,973.

The comparison checks the PC, opcode, CPU registers, timing, interrupts,
DMA control and Copper pointers. Separate checks found identical chip RAM
at 15 points in Turrican II and 14 in Super Stardust. They predate the rules
for empty addresses described below.

The [RGB565 comparison](evidence/README.md#game-pixels-against-fs-uae)
matches all 100 fields of the recorded Turrican II level input and all 150
fields of Super Stardust from the first shot to the end of the replay.
From reset, two fields per game still differ from the pinned FS-UAE
capture. Turrican II differs by 392 pixels and Super Stardust by 60.
A separate [fetch control](evidence/README.md#bitplane-fetch-control)
advances FS-UAE's bitplane reads at every cycle-exact callback throughout
both replays. This changes exactly those 452 pixels. Rumiga matches every
RGB565 pixel in that control run. Later gameplay remains untested.

The core emulates all four [Paula channels](evidence/README.md#paula-sound)
including modulation through `ADKCON`, and renders them as 44.1 kHz stereo.
In both level replays every sample and volume change matches FS-UAE.
The desktop frontend plays the sound on the default output device. Building
it on Linux needs the ALSA development files (`libasound2-dev` on Debian).

To repeat the runs, see the [private media and reference setup](evidence/README.md#private-pal-game-boots-with-fs-uae).
The repository includes the input recordings and expected hashes. Supply
your own ROMs and disk images.

The [WinUAE comparison](evidence/README.md#game-replays-with-winuae) runs
the same recordings against a separate native build. Both machines already
differ from WinUAE at reset. The FS-UAE results above apply to FS-UAE 3.2.35
with [WinUAE's rules for empty addresses](evidence/README.md#empty-addresses).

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
- [Bus timing tests](crates/rumiga-core/tests/cia_timing.rs) cover CIA waits,
  interrupts, STOP, refresh and contention between DMA and the CPU.
- [A1200 tests](crates/rumiga-core/src/emulator/scanline/a1200/) check
  68020 instruction timing with synthetic ROMs at both reset alignments.
- [OCS regressions](crates/rumiga-core/tests/ocs_regressions.rs) cover Copper
  writes, sprite DMA, Paula volume and the preservation of guest memory
  during vertical blanking.
- [Display tests](crates/rumiga-core/tests/minimal_display.rs) use a synthetic
  ROM to set up a bitplane and inspect the resulting pixels.

## Run with Kickstart 1.3

The [empty-drive comparison](evidence/README.md#a500-differential-run-with-fs-uae)
matches 13,482,178 instruction starts over 1,200 fields. A separate
[Workbench 1.3D replay](evidence/README.md#opening-the-workbench-disk)
moves the pointer, double-clicks the disk icon and opens its window.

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
