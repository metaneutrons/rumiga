# Reproducing emulator behavior

Run `cargo test --locked` for the default packages. Synthetic tests include
[OCS register and VBlank regressions](../crates/rumiga-core/tests/ocs_regressions.rs)
and [CPU comparisons](../crates/rumiga-core/tests/cpu_differential.rs).
The CPU tests compare instruction effects, without asserting cycle equivalence.

## Private tests

The default run ignores tests requiring private media. Use absolute environment
overrides or the local defaults below. Selecting these tests explicitly makes
a missing input an error.

| Environment variable | Default under `assets/` |
| --- | --- |
| `RUMIGA_A500_KICK13_ROM` | `kick.a500.34.005.rom` |
| `RUMIGA_WORKBENCH13_ADF` | `workbench13.adf` |
| `RUMIGA_A1200_ROM` | `kick.a1200.40.068.rom` |
| `RUMIGA_A1200_KICK314_ROM` | `kick.a1200.46.143.rom` |
| `RUMIGA_A1200_HDF` | `workbench-314.hdf` |

```sh
cargo test --locked --release -p rumiga-core --test boot_test --test trace_test -- --ignored --test-threads=1
```

## A500 differential run with FS-UAE

Use a private Kickstart 1.3 revision 34.005 ROM as above. The comparison
runs the same ROM on two separate processes with a 68000, PAL OCS, 512 KiB
chip RAM, one drive (empty by default) and no expansions. FS-UAE runs with cycle-exact
CPU and blitter timing. No emulator code is linked into Rumiga.

Use Python 3.12+, Rust, a 64-bit little-endian build host, a graphical session
and the native dependencies for building FS-UAE. Tested on Apple Silicon with
Xcode and Homebrew (including SDL2, gettext, GLib, libmpeg2 and pkg-config).
Download the [FS-UAE 3.2.35 source release](https://github.com/FrodeSolheim/fs-uae/releases/download/v3.2.35/fs-uae-3.2.35.tar.xz).
The build verifies its SHA-256, adds two observation points and builds locally
with JIT disabled. Run the build once, using the path to your archive.

```sh
python3 -B scripts/fsuae/build.py /path/to/fs-uae-3.2.35.tar.xz
python3 -B scripts/fsuae/record.py
python3 -B scripts/fsuae/compare.py --check
```

Recording opens a temporary window. Leave it untouched until it closes.
The recorder verifies the effective configuration in `debug.uae`. Keep the
ROM, both binary traces, settings and hashes private. Generated files stay
under `target/uae/`. Rebuild in a fresh directory after changing the probe.
Run `python3 -B scripts/fsuae/test_compare.py` to test the comparator without
any private inputs.

[The reference probe](../scripts/fsuae/probe.inc) and the
[Rust observer](../desktop/examples/uae_trace.rs) sample every CPU dispatch
before execution and all 1,200 field boundaries. Allow about 3 GiB for
the two traces. Each record contains 29 little-endian 32-bit words in the
order listed by [the comparator](../scripts/fsuae/compare.py). Dispatch
indices start at zero. Clocks are relative to the first dispatch. The tool
reports the first difference for each value and stops aligning instructions
if the PCs diverge.

`--check` pins the FS-UAE 3.2.35 reference by SHA-256. It requires the
same PC, opcode, SR, D0–D7, A0–A7, relative clock, VPOS, interrupt enables
and requests, DMA control bits, Copper list addresses and active Copper
PC at every dispatch, including reset (13,482,178 with DF0 empty). It checks field lengths,
cumulative dispatch counts, interrupt registers, DMA control and Copper
pointers at each field boundary. Omit `--check` for exploratory comparisons.
Both modes require complete traces from the same ROM.

Field samples compare duration, DMA control, interrupt registers, Copper
list addresses and active Copper PC. FS-UAE samples its frame callback,
which may interrupt an instruction. Rumiga samples the bus at the field
edge before restarting the Copper. A CPU write that crosses the boundary
can change INTENA after that sample and before the next dispatch.
These observations can expose drift but cannot establish cycle accuracy
or identify an IRQ fault alone.

FS-UAE 3.2.35 `src/custom.cpp` stores the last `DMACONR` read's blitter
status in `dmacon`. Rumiga stores status separately. The comparator keeps
the raw sample and also compares the writable control bits ($07FF).
With DF0 empty the first raw difference occurs at dispatch 2,131,821 ($22D0 vs $02D0).
Only bits 13 and 14 may differ. Separate private probes of `DMACONR`
and `CpuBus::sample_register` matched all 53,130 read clocks and values.
Additional probes matched 8,342,320 bitplane words and 286 sprite words
by beam position, address and data. These bus probes are separate from
the instruction check. Agreement covers this boot input and time window.

### Workbench 1.3 in DF0

Use a private 901,120-byte ADF and the same build and ROM as above.
The recorder mounts a temporary writable copy at 100% speed. The Rust
observer mounts the image in memory before the first instruction.
Both traces live under `target/uae/workbench13/`. The comparison checks
the disk and ROM hashes against the recording.

```sh
export RUMIGA_WORKBENCH13_ADF=/path/to/workbench13.adf
python3 -B scripts/fsuae/record.py --workbench
python3 -B scripts/fsuae/compare.py --workbench --check
```

The pinned run uses German Workbench 1.3D (ADF SHA-256
`16c8bc19850aa023d89ae4701637a2171a702e53b1c16821a82926ac971c13c7`).
It covers 4,749,699 dispatches and 1,200 fields. For another edition
or a modified disk, omit `--check` for diagnosis.

- The original divergence was dispatch 2,102,351 in field 146, line 152.
  After the CIA-A port read, D2 ended in $EC in FS-UAE and $E8 in Rumiga.
  FS-UAE 3.2.35 `drive_reset` clears /CHNG for preloaded media. The
  [drive tests](../crates/rumiga-core/tests/controller.rs) distinguish a
  cold mount from a disk swap and check the CIA-B interrupt mask.
- Separate local probes of `dmal_emu` and the Rumiga disk FIFO matched all
  316,394 reads in 43 blocks by scanline, horizontal position, destination
  and word. The first pair landed at $6B14 and $6B16 on line 63 in slots
  9 and 11. The [DD tests](../crates/rumiga-core/src/floppy/read.rs) cover
  rotational phase, word sync, bus grants and interrupt propagation.
- The first raw DMACON difference was at dispatch 2,123,505 ($22D0 vs
  $02D0). Separate probes matched all 12,105 guest DMACONR read times
  and values. The binary dispatch comparison checks the same control
  bits as the empty-drive run. It does not record individual DMA reads.
- The [interrupt tests](../crates/rumiga-core/tests/cia_timing.rs) exercise
  the final transfers of CLR.L, TST.L, MOVE.L and expired DBF across
  VERTB. The vertical DIW comparator and the Copper retry at horizontal
  position 225 follow `decide_line` and `copper_cant_read2` in
  FS-UAE 3.2.35 `src/custom.cpp`.

### Opening the Workbench disk

Use the same German Workbench 1.3D image and rebuild the reference if
it predates mouse replay. The two traces use about 2.7 GiB under
`target/uae/workbench13-mouse/`.

```sh
python3 -B scripts/fsuae/record.py --interactive
python3 -B scripts/fsuae/compare.py --interactive --check
```

Both emulators replay the [same input](../scripts/fsuae/workbench13.input)
at field boundaries. Eight relative movements position the pointer on the
disk icon. The left button goes down at boundaries 3,550 and 3,557 and
up at 3,553 and 3,560. The window opens before the end of the run.
The reference digest pins 12,435,708 dispatches and 4,000 PAL fields.
The comparator also checks the input digest before starting Rumiga.

- Before the timing fixes, the first execution difference was at dispatch
  5,513,237 in field 1,471. Rumiga reached $FC0D14 two CPU clocks late
  after `LSR.W #2,D1`. The first PC split was at dispatch 6,911,108 in
  field 1,979. FS-UAE took level 3 before executing the first level 2
  handler instruction. The [CPU notes](../docs/m68k.md) cover both cases
  and the final SUBQ.W and MOVE.L bus polls.
- In field 2,418 the CIA-A line was still asserted six CPU clocks after
  the INTREQ clear strobe. The [interrupt regression](../crates/rumiga-core/src/emulator/scanline.rs)
  checks both sides of the delay in FS-UAE 3.2.35 `send_intreq_do`.
- In fields 3,753 and 3,788 a MOVEM crossed into line 44 while the
  Copper selected a two-plane hires display. The [DMA regression](../crates/rumiga-core/src/emulator/dma.rs)
  checks the prediction at slots 60–67 against the actual fetches.

The comparisons cover these input sequences at normal drive speed.
They do not measure write timing, accelerated drives or pixel equality.

### Reference choices

- FS-UAE 3.2.35 `src/memory.cpp` maps custom banks at `C0–D7` and `DE–DF`
  where slow RAM is absent. Its `dummy_get_safe` and `src/newcpu.cpp`
  `mem_access_delay_*` routines use the last CPU transfer for floating reads
  on this configuration. The first failing register probe was at `$C3F01C`.
  An unclaimed read at `$F00000` returned `$6604` instead of Rumiga's `$FFFF`.
- Source inspection of WinUAE `ab97b12f2be269bda443e1fe1faa374669be711a`,
  `memory.cpp`, confirms the mirrors. Its `dummy_get_safe` differs for ROM
  execution and instruction prefetch. The [bus regressions](../crates/rumiga-core/tests/a500_bus.rs)
  follow the executable FS-UAE reference. No WinUAE run is implied.
- [CIA and bus timing tests](../crates/rumiga-core/tests/cia_timing.rs)
  use synthetic reset vectors and small 68000 programs. The reference is
  FS-UAE 3.2.35 `src/cia.cpp` (`cia_wait_pre/post`, `CIA_calctimers`,
  `CIA_vsync_prehandler`, `CIA_update_check`, `RethinkICRA/B`) and
  `src/custom.cpp` (`dma_cycle`, `INT_PROCESSING_DELAY`, `VPOSR`, `VHPOSR`).
  In the PAL TOD probe, two NOPs before the crossing read give D0 = 1 at
  clock 2276. Three give D0 = 2 at 2286. Both reads start on line 4.
  The NTSC edge and ERSY gate follow source inspection of
  `hsync_handler_post` and `src/include/custom.h`.
  The first two Kickstart byte writes to CIA-A now take 30 CPU clocks each.
  In the STOP fixture the first handler instruction starts 418 clocks after
  the first dispatch. The fixture supplies the level-2 vector number at
  `$FFFFF5` for FS-UAE's interrupt acknowledge cycle.
- FS-UAE 3.2.35 `op_4e72_13` and `src/newcpu.cpp` (`do_specialties`,
  `Exception_ce000`) poll eight clocks after STOP starts, then every
  four clocks. In the PAL probes STOP at 170 or 180 reaches the handler
  at 141,702 or 141,700. With the Copper list, STOP at 294 or 304 gives
  141,704 or 141,700. A pending VERTB unmasked by STOP at 176 reaches
  the handler at 228. In Kickstart field 188 the first dispatch differed
  at index 2,618,034. The CPU wakes at 26,534,494, waits for Copper slot
  8 on its first stack write and starts the handler at 26,534,540.
- The PAL field-wrap probe starts `MOVE.L D1,(A0)+` at clock 141,646.
  FS-UAE 3.2.35 takes level 3 before the next instruction and dispatches
  the handler at 141,704. The generated `cpuemu_13.cpp` (`op_20c0_13`)
  polls after both stores. WinUAE `ab97b12f` (`op_20c0_14_ff`, source
  inspection only) samples before the first store. The timed Rumiga bus
  follows the executable FS-UAE reference for this addressing mode.
- In the predecrement probe `MOVE.L A2,-(A7)` starts at PAL line zero,
  clock 141,648. FS-UAE 3.2.35 samples IPL3 at 141,656 between writes
  (`op_2108_13`, also `op_2100_13` for D2). The handler starts at
  141,704 with D2 still zero. Starting four clocks earlier or writing
  a single word lets the next MOVEQ set D2 to one before entry.
  WinUAE `ab97b12f` (`op_2108_14_ff`, source inspection only) samples
  at the prefetch. The test checks the interrupt decision separately
  from the order of the two destination words.
- FS-UAE `src/blitter.cpp` (`decide_blitter`, `blit_cycle_diagram`,
  `blitter_interrupt`) and `src/custom.cpp` (`dma_cycle`) distinguish
  arming BLTSIZE from enabling DMA. The first boot BLIT request appears
  at dispatch 1,268,796. In the synthetic ROM the first three requests
  appear at clocks 96, 200 and 288. A separate DMACONR probe returns
  at clock 142 after waiting three slots for an A-to-D transfer.
  In the C-to-D probe, the CPU long read at clock 158 completes at 170.
  The word read at 198 contends with the last D slot and ends at 208
  (`blit_cycle_diagram_finald`). In line mode the reads at 456 and 482
  finish at 470 and 490 (`decide_blitter_line`, `dma_cycle`).
  In the BCD area probe a JSR starts at 440. The strobe at slot 226
  blocks an idle phase without incrementing `blitter_nasty`. The two
  stack writes take slots 0 and 6 on the next line, so the target starts
  at 474. Delaying BLTSIZE by one NOP with the JSR still at 440 gives
  466 instead (`decide_blitter`, `dma_cycle`).
- FS-UAE `src/custom.cpp` (`update_copper`, `COP_start_delay`,
  `COP_strobe_delay1/2`) fetches one word per four CPU clocks.
  The fourth MOVE of the synthetic list raises COPER at clock 268.
  A contending CPU read takes 18 clocks. In the PAL HSYNC probe the long
  read at clock 448 ends at 476 when WAIT releases on slot 0 of line 1.
  A Copper MOVE that disables its own DMA frees slot 6 (end at 474).
  A later WAIT leaves slot 2 free (end at 466). A satisfied WAIT still
  passes through `COP_wait_in2` before the first comparison. Omitting
  that delay advanced the Copper from `$23B8` to `$23BA` one slot early
  at dispatch 1,281,060.
- FS-UAE `src/custom.cpp` (`test_copper_dangerous`) stops the list on a
  protected OCS MOVE. Continuing the list incorrectly enabled LACE and
  shortened 29 fields by one PAL line each in the boot trace.
- FS-UAE `src/custom.cpp` (`create_cycle_diagram_table`, `dma_cycle`,
  `decide_line`) and `src/blitter.cpp` (`decide_blitter`) inform the
  [chip bus probes](../crates/rumiga-core/tests/cia_timing.rs).
  Four hires planes at DDF $38–$D0 occupy colour clocks 56–215.
  The synthetic blit raises BLIT at CPU clock 13,168. In a separate
  run a Copper WAIT for position 128 delays COPER until clock 13,156.
  With DIW starting at line 5, 40 bytes per line and a modulo of 2,
  the [pointer test](../crates/rumiga-core/tests/ocs_regressions.rs)
  reaches byte 882 at the first visible PAL line (26).
- The 68000 `JSR` test puts the stack in chip
  RAM. Moving the first target fetch ahead of the stack writes avoids a
  false refresh stall. Both UAE sources agree on this order.
- With no genlock source, FS-UAE `BPLCON0` and `issyncstopped` hold
  the beam readback while ERSY is set. The Kickstart trace captures
  line 5 at horizontal position 79. Both machines read `$0553` from
  `VHPOSR` at dispatch 1,272,482 while the internal raster continues.
- FS-UAE `src/cia.cpp` (`check_keyboard`, `keyreq`, `WriteCIAA`)
  sends resync, power-up start and end as serial bytes 0, 4 and 2.
  Unmasking SP with a pending byte sets PORTS at dispatch 1,282,809.
  Both machines take level 2 at 1,282,831. On the next byte both
  have PORTS pending at 1,283,153. The untaken `BEQ.S` (`$6714`) retains
  the previous IPL sample and both enter the handler at 1,283,155.
- In field 175, the untaken `BEQ.W` at `$FC74EE` previously took VERTB
  one instruction early. FS-UAE 3.2.35 executes `SWAP D2` at 24,687,174
  and enters level 3 at 24,687,222. Generated `cpuemu_13.cpp` omits
  `ipl_fetch` on fallthrough in `op_6700_13` and `op_6701_13`. Taken
  branches and `op_67ff_13` still poll. The synthetic branch probe
  starts at 141,652 and reaches the handler at 141,712 (word), 141,708
  (short), 141,720 (both), 141,706 (taken) or 141,704 ($FF). WinUAE
  `ab97b12f` (`op_6700_14_ff` and `op_6701_14_ff`, source inspection
  only) polls on fallthrough. Rumiga follows the running FS-UAE
  reference on its timed 68000 bus.
- The first timing difference at dispatch 1,283,535 followed the
  predecrement long write in field 87. FS-UAE `do_sprites_1` and
  `dma_cycle` put SPR3CTL in slot 35 on PAL line 25, delaying the first
  write to slot 36. Sprite 6 also occupied slot 45 in field 91.
- In field 89, `CIA_vsync_prehandler` rephases the CIA bus at clock
  12,466,386, as a CIA-A TOD read starts. The synthetic read starting
  at 141,640 reaches the next opcode at 141,662.
- Dispatch 1,268,863 previously differed in Z after a read-modify-write
  on CIA-B CRB (`$BFDF00`). FS-UAE `CIA_reset` sets both timer control
  registers on each CIA to `$04`. The WinUAE revision above clears them.
  Rumiga follows FS-UAE here. The first dispatch has SR `$2700` and two
  prefetched words. Writing zero to CIA-A TOD low at clock 12,215,414
  matches the reset alarm. The masked event survives in ICR until read.
- FS-UAE `inputdevice.cpp` (`POTGOR`) returns `$0500` for the released
  mouse in this setup. `disk.cpp` (`DISK_status_ciaa`) reports `$20` at
  cylinder zero and `$30` at cylinder one for the empty internal drive.
  The drive asserts write protection and leaves ready deasserted.
- FS-UAE `src/custom.cpp` models 227 colour clocks per PAL line, the LOF
  latch in `VPOSW` and field alternation under `BPLCON0.LACE`. The
  [synthetic PAL tests](../crates/rumiga-core/tests/ocs_regressions.rs)
  cover instruction overrun, field length and resuming on the extra line.

## Local A500 capture

The optional desktop embeds `web/out`. With [the toolchain](../TOOLCHAIN.md)
and libslirp installed, generate that directory once if absent.

```sh
pnpm --dir web install --frozen-lockfile --ignore-scripts
pnpm --dir web run build
```

Run from the repository root with a local Kickstart 1.3 ROM.

```sh
out=target/evidence/a500-kick13-insert-screen
mkdir -p "$out"
cargo run --locked --release -p rumiga-desktop --bin rumiga-desktop -- \
  --model a500 --cpu 68000 --capture "$out/rumiga.png" \
  --capture-manifest "$out/rumiga.json" --capture-frames 1200 \
  "${RUMIGA_A500_KICK13_ROM:-assets/kick.a500.34.005.rom}"
python3 -B scripts/generate-compatibility-report.py --strict --current-git-only
```

The report requires a validated capture including frame and cycle counts,
digests, media metadata and the matching PNG. Strict mode also rejects mixed
reports containing failed observations or catalog errors. `measured` means
the data passed these checks. A milestone requires separate verification.
A static API check is `partial`. Missing private inputs are skipped.

Keep media and generated evidence local. The [scenario catalog](scenarios.json)
lists test targets, including frozen ones. Public CI reports inventory and
static checks separately from private measurements.
