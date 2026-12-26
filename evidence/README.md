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
The build verifies its SHA-256, adds the [empty-address](#empty-addresses) and
[Paula rules](#paula-sound) of WinUAE, removes the [clock of the memory expansion](#512-kib-memory-expansion),
instruments both CPU loops, the field boundary and video output,
and builds locally with JIT disabled. Run the build once, using the path to your archive.

```sh
python3 -B scripts/fsuae/build.py /path/to/fs-uae-3.2.35.tar.xz
python3 -B scripts/fsuae/record.py
python3 -B scripts/fsuae/compare.py --check
```

Recording opens a temporary window. Leave it untouched until it closes.
The recorder verifies the effective configuration in `debug.uae`. Keep the
ROM, both binary traces, settings and hashes private. Generated files stay
under `target/uae/`. Rebuild in a fresh directory after changing the probe
or the build script.
Run `python3 -B scripts/fsuae/test_compare.py` to test the comparator without
any private inputs.

[The shared reference probe](../scripts/uae/probe.inc) and the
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

### 512 KiB memory expansion

`--slow-ram` adds 512 KiB at `$C00000` to any A500 profile. The recordings
live under `target/uae/slow-ram/` and have their own pinned digests.

```sh
python3 -B scripts/fsuae/record.py --slow-ram --interactive
python3 -B scripts/fsuae/compare.py --slow-ram --interactive --check
```

| Profile | Dispatches | Fields |
| --- | ---: | ---: |
| empty drive | 13,527,911 | 1,200 |
| `--workbench` | 4,980,097 | 1,200 |
| `--interactive` | 12,573,213 | 4,000 |
| `--game turrican2` | 7,990,737 | 1,200 |
| `--game turrican2 --interactive` | 31,210,157 | 2,500 |
| `--game turrican2 --level` | 53,893,964 | 4,250 |

With `--level --pixels --fetch-control` all 4,250 fields of Turrican II are
identical. With `--level --pixels`, 492 pixels in two fields differ, starting
in field 502.

- At dispatch 11,969,147 of `--interactive`, FS-UAE had DSKBLK in INTREQ and
  Rumiga raised it one instruction later. A `MOVE.W` ended on the edge of the
  last disk slot. FS-UAE `dmal_func` drains the FIFO on that edge. Rumiga did so
  only on the A1200. The [device test](../crates/rumiga-core/src/emulator/scanline/a1200/operands/devices.rs)
  now covers both machines.
- Software writes Copper list addresses such as `$C00276`. FS-UAE keeps all
  bits and masks each fetch, Rumiga stores what Agnus can address. The
  comparator applies the chip RAM mask to the three Copper pointers here.
- The A501 also contains a battery-backed clock, which Rumiga does not emulate.
  FS-UAE enables one on an A500 with extra memory even with `rtc = none`
  (`cfgfile.cpp`, `CP_A500`) and returns the time of the host. The build script
  removes that override, so `SetClock` finds no clock in either emulator.

### NTSC

`--ntsc` runs the A500 profiles on an NTSC machine. The recordings live under
`target/uae/ntsc/` and have their own pinned digests.

```sh
python3 -B scripts/fsuae/record.py --ntsc --game turrican2 --level
python3 -B scripts/fsuae/compare.py --ntsc --game turrican2 --level --check
```

| Profile | Dispatches | Fields |
| --- | ---: | ---: |
| empty drive | 11,445,804 | 1,200 |
| `--workbench` | 4,381,646 | 1,200 |
| `--interactive` | 11,251,532 | 4,000 |
| `--game turrican2` | 7,426,748 | 1,200 |
| `--game turrican2 --level` | 45,964,284 | 4,250 |

With `--level --pixels --fetch-control` all 4,250 fields of Turrican II are
identical. With `--level --pixels`, 548 pixels in 15 fields differ, starting in
field 501. The comparison covers lines 21 to 261, which every field has.
The `--game turrican2 --interactive` replay was recorded under PAL. Under NTSC
it does not leave the intro in either emulator, so it has no pin.

- An NTSC Agnus gives every second line 228 colour clocks (`custom.cpp`,
  `islinetoggle` and `set_hpos`). The order continues across fields.
- Kickstart 1.3 enables bitplane DMA before it writes a display window. FS-UAE
  fetches nothing until then, because `plffirstline` and `plflastline` start at
  zero. Rumiga started with an open window. Under PAL this had no effect.
- A track holds 6,399 words instead of 6,334, so that a revolution still takes
  a fifth of a second (`disk.cpp`, `FLOPPY_WRITE_LEN`).
- At dispatch 3,602,038 of Turrican II, Rumiga had missed a CIA-A TOD pulse. The
  CPU was waiting for a blit from the end of one field to line 23 of the next.
- FS-UAE moves a colour change in the first slots of a line to the right edge of
  the line above, but adds the length of the new line. WinUAE 07491870 drives
  Denise from one continuous clock. Rumiga follows WinUAE, and the build script
  corrects this one term in FS-UAE. PAL lines all have the same length.

On the A1200, Kickstart 3.1 writes `BEAMCON0` and thereby switches Alice to PAL
lines in field 206. The machine keeps its NTSC crystal, its identification in
`VPOSR` and its track length.

| Profile | Dispatches | Fields |
| --- | ---: | ---: |
| `--game stardust` | 39,934,946 | 1,200 |
| `--game stardust --extended` | 81,638,015 | 2,400 |

On this machine disk 1 skips its intro in both emulators and asks for disk 6. The
runs reach that prompt at most, so they need their own checkpoint and do not cover
the game itself.

### Interlace and raster switches

[interlace.py](../scripts/fsuae/interlace.py) assembles a small ROM and runs it in
FS-UAE and Rumiga. The ROM polls the beam and switches `LACE`, `LOF` through
`VPOSW` and, in the two `switch` profiles, the raster through `BEAMCON0`. It needs
`vasmm68k_mot` and both FS-UAE builds, but no private media.

```sh
python3 -B scripts/fsuae/interlace.py --check
python3 -B scripts/fsuae/interlace.py --pixels --check
```

| Profile | Dispatches in 100 fields | Differing pixels |
| --- | ---: | ---: |
| `a500-pal` | 1,036,360 | 0 |
| `a500-ntsc` | 877,758 | 0 |
| `a1200-pal` | 2,869,107 | 0 |
| `a1200-ntsc` | 2,427,453 | 0 |
| `a1200-pal-switch` | 2,711,009 | 0 |
| `a1200-ntsc-switch` | 2,516,721 | 0 |

- `LOF` toggles with the vertical counter, two slots before the end of the field.
  A `VPOSR` read in these slots returned the old value in Rumiga.
- Alice applies the PAL bit of `BEAMCON0` at the next vertical sync. The switch
  restarts line zero as a short line (`init_hz`). `LOLDIS` was only tested
  together with a change of the PAL bit. FS-UAE ignores it otherwise, WinUAE and
  Rumiga apply it from the next line.
- In an interlaced picture only the rows of the current field are compared. The
  probe makes FS-UAE redraw all rows, and it redraws those of the previous field
  with colour changes from two fields earlier.
- `MOVE.W (A2)+,0(A6,D0.W)` to a custom register took about five base clocks
  longer in FS-UAE on the A1200. The ROM avoids this instruction. Its timing in
  Rumiga is still open.

Programmable sync (`VARBEAMEN`, bit 7 of `BEAMCON0`) is not emulated.

### Empty addresses

WinUAE returns zero when code in ROM reads an address that no device answers
(`memory.cpp`, `dummy_get_safe`). Commit `bd181f51` from 2021 added the rule for
the 68000, 68010 and the A1200's 68020. Its changelog says that the author only
checked it quickly on real hardware. On a 68020 the Zorro II configuration window
at `$E80000` reads `$FF` without a board (`expansion.cpp`,
`expamem_init_clear_zero`), whoever executes.

FS-UAE 3.2.35 predates both rules and returns the last bus word. Rumiga follows
WinUAE. Kickstart 3.1 then takes other branches while it probes for hardware, so
no list of exceptions could keep a strict comparison with unmodified FS-UAE.
[The build script](../scripts/fsuae/build.py) therefore patches these two
places in `memory.cpp` and `expansion.cpp`. All pinned FS-UAE captures come from
that build. Against unmodified FS-UAE, `--check` fails at the first such read, dispatch
262,152 on the A500 and 429,175 on the A1200. The pixel captures of both level
replays are byte-identical with and without the patch. The chip RAM comparisons
were made before it and have not been repeated.

For code in RAM the three emulators do not agree. WinUAE returns the prefetched
word, FS-UAE and Rumiga the last bus word. No hardware measurement supports either.

### Reference choices

- FS-UAE 3.2.35 `src/memory.cpp` maps custom banks at `C0–D7` and `DE–DF`
  where slow RAM is absent. Its `dummy_get_safe` and `src/newcpu.cpp`
  `mem_access_delay_*` routines use the last CPU transfer for floating reads
  on this configuration. The first failing register probe was at `$C3F01C`.
  Code in ROM follows the [WinUAE rule](#empty-addresses) instead.
- Source inspection of WinUAE `ab97b12f2be269bda443e1fe1faa374669be711a`,
  `memory.cpp`, confirms the mirrors. For code in RAM its `dummy_get_safe`
  returns the prefetched word, not the last transfer. There the
  [bus regressions](../crates/rumiga-core/tests/a500_bus.rs) follow FS-UAE.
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

## Private PAL game boots with FS-UAE

Follow the [reference build instructions](#a500-differential-run-with-fs-uae)
with a fresh build directory after updating the probe. The 68020
cycle-exact loop in `src/newcpu.cpp` uses IRC for its next instruction.
The 68000 loop uses IR. Select a first disk from the following sets.
The [game profiles](../scripts/fsuae/record.py) pin the uncompressed ADF
and reference trace by SHA-256. Missing or different disks fail on selection.

| Profile | Disk 1 | PAL configuration | PC sequence starts at |
| --- | --- | --- | --- |
| `turrican2` | Turrican II, Defjam | A500, KS 34.005, 512 KiB chip, OCS | `$0407F8` |
| `stardust` | Super Stardust, PSG | A1200, KS 40.068, 2 MiB chip, AGA | `$070646` |

```sh
export RUMIGA_TURRICAN2_ADF=/path/to/turrican2-disk1.adf
export RUMIGA_SUPER_STARDUST_ADF=/path/to/super-stardust-disk1.adf
for game in turrican2 stardust; do
    python3 -B scripts/fsuae/record.py --game "$game" &&
    python3 -B scripts/fsuae/compare.py --game "$game"
done
```

Each run records 1,200 fields with DF0 at 100%, no expansions, disk swaps
or user input. Allow 6 GiB for both pairs of traces under
`target/uae/game-boots/`. The comparison reports the first field containing
the start of a five-instruction PC sequence in loaded code on each machine,
even after the PCs diverge. This measures boot progress only. Add `--check`
to the comparison for strict equality, including the reference hash.

In Turrican II, `MOVE.B D0,(A0)+` at `$03019A` starts two base clocks before
field 217. A separate FS-UAE 3.2.35 probe in `op_10c0_13` measured IPL3
at the prefetch after the write, 18 clocks into line zero. Holding the
sample from the start of the write let Rumiga execute one extra DBF.
The [bus contention regression](../crates/rumiga-core/tests/cia_timing.rs)
covers both sides of that poll with synthetic byte and word stores.

Both machines now dispatch `$FC0D14` at clock 30,655,510. In field 242,
line 150, the CPU writes `$87E0` to DMACON in slot 15. FS-UAE 3.2.35
`custom.cpp` (`compute_spcflag_copper`, `COP_start_delay`) grants the
Copper slot 16 for its pending restart. The CPU prefetch waits until
slot 17. The first list read uses slot 18. Both machines dispatch
`$0402B4` at clock 34,276,130 with the Copper PC at `$042B00`.
The [synthetic test](../crates/rumiga-core/tests/cia_timing.rs)
covers even and odd slots with master and Copper DMA enabled together
or separately.

The next divergence was at dispatch 3,915,953 in field 381, line 41.
Rumiga reached `$04081A` 14 clocks early after `ADD.W (A0)+,D2`. A blit
held the CPU across HSYNC. The [bus arbiter](../crates/rumiga-core/src/emulator/dma.rs)
now latches the vertical display window before advancing VPOS, so planes
4 and 2 reserve slots 41 and 43 on the next line. Both machines reach
the loaded code in field 349 and match for all 7,827,415 dispatches over
1,200 fields. A local framebuffer capture still shows the Defjam scroller
at the end of this run.

### Turrican II title sequence

Keep disk 1 in DF0. The [replay](../scripts/fsuae/turrican2.input) presses
the left mouse button after field 500 and releases it after field 850.
Allow another 7 GiB for the two traces in `target/uae/game-boots/turrican2/mouse/`.

```sh
python3 -B scripts/fsuae/compare.py --game turrican2 --check
python3 -B scripts/fsuae/record.py --game turrican2 --interactive
python3 -B scripts/fsuae/compare.py --game turrican2 --interactive --check
```

The interactive run first differed in field 734. During a full line of
CPU contention the drive had missed an HSYNC. The [scanline tests](../crates/rumiga-core/src/emulator/scanline.rs)
check spindle phase and drive readiness. Later comparisons exposed the
CIA-B TOD carry, disk sync outside read DMA, and Paula audio bus requests.
The [audio regression](../crates/rumiga-core/src/audio/dma.rs) checks the
first two AUD3 interrupts at period 199 and length 148.

Both machines dispatch the sequence beginning at `$020DD4` in field 2,350
and set COP1LC to `$020DE0`. In field 2,436 a priority blit stalls the CPU
from line 264 across VSYNC. Reusing the first line's audio grants and
Copper position put Rumiga 92 base clocks behind. With fresh arbitration
at each HSYNC, INTREQ is `$37A2` at the field boundary and `$37E2` at the
next dispatch, `$03FE00` in field 2,437, line 35, slot 68, clock 346,137,908.

All 31,053,081 dispatches and all 2,500 field lengths match with zero
drift. The existing strict check reports the two cached DMACONR blitter
flags separately and compares every DMA control bit. A local Rumiga
capture shows the Turrican logo at field 2,500. The run ends during the
title animation. It does not measure gameplay, pixel equality or audio
output equality.

### Turrican II first playable level

Keep the same disk 1 in DF0. Allow another 12 GiB for the two traces in
`target/uae/game-boots/turrican2/level/`.

```sh
python3 -B scripts/fsuae/record.py --game turrican2 --level
python3 -B scripts/fsuae/compare.py --game turrican2 --level --check
```

The [level replay](../scripts/fsuae/turrican2-level.input) repeats the mouse
input above. It presses fire on port 2 after field 2,650 and releases it
after 2,675. In the first level it holds right from the end of field 4,150
to the end of 4,210 and fires during fields 4,191 through 4,200.

The first new difference was INTREQ at dispatch 34,302,157, field 2,739,
line 158, PC `$000AF4`. A `BTST` crossed HSYNC. The disk sync match in
slot 7 of the new line was already visible in FS-UAE 3.2.35. The
[scanline tests](../crates/rumiga-core/src/emulator/scanline.rs) cover this
edge, an AUD3 request two slots after acknowledgement (field 2,917),
and a period reload between the AUD0PER write and the following prefetch
(field 2,943).

In field 3,727 a blitter wait spanned a Copper list change and a new
DDFSTRT. The [DMA tests](../crates/rumiga-core/src/emulator/dma.rs) check
the projected fetch window and sprite stop across multiple lines. The
scanline tests also check VERTB across a long wait, a pending level 4
interrupt visible on the second prefetch after INTENA (field 3,893),
and the CIA bus phase after a transfer spanning VSYNC (field 4,177).

Both traces have 53,684,693 matching dispatches over 4,250 fields with
zero drift. In field 4,151 the JOY1DAT read at `$0032FE` returns `$0003`
after JOYTEST. In field 4,191 both machines take the fire path through
`$00331E`, `$003326`, `$003328`, `$00332C` and `$003330`. The strict check
requires this sequence. Local Rumiga captures show horizontal scrolling,
the running timer, enemies and a projectile in flight in field 4,200.

A separate local probe compared all 512 KiB of chip RAM every tenth
field from 4,110 through 4,250. All 15 samples matched at VSYNC. Sample
inside the device advance at the field edge. In field 4,250 a stalled
`RTS` at `$006174` retires after VSYNC, by which time the blitter has
changed a word at `$062856`. Both memories also matched at the next
dispatch, `$006064`. The standard trace checks execution and timing.
See the [pixel comparison](#game-pixels-against-fs-uae) for video output and
[Paula sound](#paula-sound) for audio. Later gameplay remains untested.

### Super Stardust

Use the A1200 PAL profile above with the PSG first disk in DF0. Allow
about 7 GiB for both pairs of traces. The extended run uses a separate
directory and reference hash. It exercises a Paula period change in
field 1,218 without changing the 1,200-field boot test.

```sh
python3 -B scripts/fsuae/record.py --game stardust
python3 -B scripts/fsuae/compare.py --game stardust --check
python3 -B scripts/fsuae/record.py --game stardust --extended
python3 -B scripts/fsuae/compare.py --game stardust --extended --check
```

Both checks pass with zero final drift. They cover execution from
cold reset with disk 1 and no input. They do not compare pixels or
[audio](#paula-sound). The level replay below tests gameplay separately.

| Run | Matching dispatches | Matching field lengths | First disk checkpoint |
| --- | ---: | ---: | ---: |
| Standard | 9,928,717 | 1,200 / 1,200 | Field 237 |
| Extended | 17,427,285 | 2,400 / 2,400 | Field 237 |

Neither run has unavailable opcodes. At every field boundary the
cumulative dispatch count, interrupt registers, raw DMACON, Copper
list pointers and Copper PC agree. For each emulator the first
1,200 fields of the extended trace match its standard trace byte
for byte.

At the first dispatch (`$F800D2`), FS-UAE 3.2.35 had SR `$2700` and Rumiga
had `$2704`. The library's reset sets Z. The [cold reset test](../crates/rumiga-core/src/emulator.rs)
checks the branch taken after loading a ROM with Z cleared as in
`newcpu.cpp` (`m68k_reset2`). The 68020 fetches opcodes directly.
The [observer](../desktop/examples/uae_trace.rs) pairs the pre-step
registers with the fetched IR after the step, without extra bus reads.
Both machines now start with opcode `$4FF8` and SR `$2700`.

Dispatch 1 was two base clocks late. FS-UAE `cfgfile.cpp`
(`set_68020_compa`) selects four CPU cycles per colour clock. A base
clock is half a colour clock. The [scanline test](../crates/rumiga-core/src/emulator/scanline/a1200/)
checks the 2:1 conversion and the [host test](../desktop/src/state/tests.rs)
checks that a leftover CPU cycle survives a save and restore.

Dispatch 8 used to reach `$F800E0` one base clock early after DBF at
`$F800E6`. FS-UAE's `cpuemu_21.cpp` (`op_51c8_21`) consumes the displacement
and refills the queue. With CACR clear, the two longword ROM reads each
cost three CPU clocks. The measured branch takes nine CPU clocks (34 to
43), including the displacement and overlapping internal work. Rumiga's
cached timing gave six. Both now dispatch the target at relative base
clock 17.

A diagnostic build recorded CPU ticks, the holding register and outstanding
memory cycles in `newcpu.cpp`. Its first 12 fields matched the pinned trace
byte for byte. Reset prefetch ends at CPU tick 9. Dispatch 554 at tick
3,640 still belongs to line 3, one CPU tick before HSYNC. The
[68020 bus model](../crates/rumiga-core/src/memory/fetch_020.rs) tracks that
phase separately from whole timestamps. The scanline tests use synthetic
ROMs measured on the same PAL A1200 profile. They cover DBcc outcomes,
short branches, queue alignment, VERTB and HSYNC. The [instruction cache](../crates/rumiga-core/src/memory/instruction_cache.rs)
tracks the holding address, 64 direct-mapped tags and the supervisor
bit. The tests cover CACR enable, freeze and clear, and a [V1 round
trip](../desktop/src/state/tests.rs) checks timing after a warm restart.
The [68020 timing code](../crates/rumiga-core/src/memory/fetch_020.rs)
uses the same instruction paths for ROM and Chip RAM. A cache miss
in Chip RAM requires a bus grant. The interpreter still reads live instruction bytes.
Stale cached code after self-modification is outside this comparison.

`CMPI.W #$1111,(A1)` at `$F80100` reads the empty address `$F00000`.
Unmodified FS-UAE returns the last bus word, `$6604`. The reference build and
Rumiga return zero because the instruction runs from ROM. SR at dispatch
429,175 is `$2709`, as in WinUAE. See [empty addresses](#empty-addresses).

On the stock A1200, `get_word_ce020_prefetch` exposes the upper half of the
following aligned longword. `get_long_ce020_prefetch` keeps the sample
from the first extension word. The [memory bus](../crates/rumiga-core/src/memory.rs)
uses the instruction-stream callbacks and looks ahead only in RAM and
ROM. Synthetic ROMs on unmodified FS-UAE verified both instruction alignments,
byte lanes, odd word reads, repeated words in long reads and both empty PCMCIA
windows. The [bus tests](../crates/rumiga-core/src/emulator/scanline/a1200/bus.rs)
now run these programs from Chip RAM, where the bus word still applies.

Dispatch 429,177 used to be seven base clocks early after the write to
`$DA8000` at `$F8010A`. An instrumented FS-UAE 3.2.35 run in
`custom.cpp` (`wait_cpu_cycle_write_ce020`) matched the pinned first
12 fields byte for byte. The two stores to that register took different
numbers of CPU ticks.

| PC | Start | Bus request | DMA grant | Write strobe | End |
| --- | ---: | ---: | ---: | ---: | ---: |
| `$F8010A` | 2,824,481 | 2,824,493 | 2,824,496 | 2,824,500 | 2,824,502 |
| `$F80152` | 2,824,522 | 2,824,534 | 2,824,536 | 2,824,540 | 2,824,542 |

The [CPU bus](../crates/rumiga-core/src/memory/cpu_bus.rs) aligns each
request to the next colour clock and checks for DMA conflicts. This covers
uncached ROM `MOVE.B/W #imm,abs.L` and `CLR.B/W abs.L` writes to Gayle,
including its rejection of unselected CIA pages. The [synthetic ROM
tests](../crates/rumiga-core/src/emulator/scanline/a1200/) reproduce the 21-
and 20-tick stores and additional refresh waits. The NOP following the
first write consumes no additional ticks. A [host round-trip test](../desktop/src/state/tests.rs)
checks the remaining overlap after a store crosses HSYNC.

Dispatch 429,185 used to be 15 base clocks early after `CLR.B $BFE001`
at `$F80166`. The two CIA-A writes below shared the same E-clock reference
at CPU tick 2,549,673. A diagnostic build recorded these ticks in FS-UAE
3.2.35 `cia.cpp` around `cia_wait_pre` and `cia_wait_post`. The first
12 fields of its execution trace matched the pinned prefix byte for byte.

| PC | CIA-A register | Bus request | Write strobe | End |
| --- | --- | ---: | ---: | ---: |
| `$F80166` | PRA | 2,824,561 | 2,824,581 | 2,824,593 |
| `$F8016C` | DDRA | 2,824,604 | 2,824,621 | 2,824,633 |

On the A1200, the E-clock spans 20 CPU ticks. The same uncached ROM
stores now wait for the next E-clock edge, write eight ticks later and
release the bus after another twelve ticks. The [CIA tests](../crates/rumiga-core/src/emulator/scanline/a1200/)
cover both reset alignments, a request on VSYNC and timer writes that
change the reference. The [host test](../desktop/src/state/tests.rs)
restores a timer write across HSYNC and checks the next dispatch times.

At dispatch 429,188, `MOVE.W D0,$009A(A4)` at `$F8017E` writes
`$7FFF` to INTENA. FS-UAE requested the bus at CPU tick 2,824,649,
received the grant at 2,824,652 and strobed the write at 2,824,656.
Retirement at 2,824,658 took 15 ticks from dispatch. The displacement
fetch and slot arbitration remove the six-base-clock lead at `$F80182`.
The same FS-UAE build traced `MOVEC` to CACR and the subsequent DBcc
loops. The uncached and cached synthetic ROM tests check the separate
costs of data transfers and instruction fetches.

The first PC split used to follow opcode `$F201` at `$F80CA0`. The
stock A1200 profile has no coprocessor. FS-UAE takes vector 11, changes
A7 from `$3F4` to `$3EC` and dispatches `$F80CC0` at index 429,473.
Rumiga previously continued at `$F80CA4`. At index 1,026,939, D1
previously read zero instead of `$FFFFFFFF`. The 68EC020 places the
low 24 address bits on the bus. After `NOT.L (A0)` with A0 equal to
`$08000000`, a read at zero sees the complemented longword. The
[profile](../crates/rumiga-core/src/emulator.rs) sets the bus mask
while leaving the logical address registers intact.

At index 1,631,973, the clock probe at `$FBDF60` read zero from
`$DC001C`. FS-UAE returned the prefetched word `$6632`. With
`rtc=none`, `memory.cpp` and `cia.cpp` route this page to the floating
bus. Two synthetic alignments returned `$7201` and `$6602`. On line
zero the A1200 profile returned `$00F8` from DENISEID and `$2300` from
VPOSR, consistent with FS-UAE `custom.cpp`. The former OCS value at
`$F8FA44` had sign-extended to `$FFFFFFFF` in A0 at index 1,636,686.

At `$F81C6C`, a displaced JSR stops the fetch queue. FS-UAE wrote the
return address to `$03F0`, then fetched `$04DC` and `$04E0` in separate
chip slots. The call took 25 CPU ticks (2,845,921 to 2,845,946). The
synthetic ROM calls a JMP in chip RAM twice and checks both target
alignments. At reset offset `$100` the first call costs 26 ticks. The
second costs 25 with the cache disabled and nine with it enabled.
A separate cached CMP.W / DBEQ loop checks six and eight ticks per
instruction. Charging seven for DBEQ used to accumulate a one-tick
error on each taken branch.

At dispatch 432,701 in field 11, line 16, `ADDQ.B #1,(d16,A6)` at
`$F81E9A` previously left Rumiga five base clocks early. The FS-UAE
probe in `custom.cpp` recorded the read request for `$087F` at CPU tick
2,848,292, a read strobe at 2,848,296 and a write request at 2,848,298.
The second grant came at 2,848,300, the write strobe at 2,848,304 and
the next dispatch at 2,848,306. The [bus tests](../crates/rumiga-core/src/emulator/scanline/a1200/)
check the combined duration of both accesses at
both instruction alignments. They also cover the two ROM operands of
`CMPM.B` at `$F81A12` (11 ticks), the displaced `CMPA.L` at `$F81D54`
(12 ticks) and a cached `RTS` at `$F81D14` (16 ticks including both
stack reads and three internal clocks overlapping the final read).

At `$F80FEC` a register-only `MOVE.B` fetches the longword at
`$F80FF4`. Its successor uses the remaining internal clock. Losing the
held address had delayed the target of the second branch at dispatch
1,024,389. At `$F81B60`, `JMP (d16,A6)` requests `$05AC` and `$05B0`
in separate chip slots at ticks 7,019,271 and 7,019,278. The vector at
`$05AE` runs at 7,019,286. The tests also exercise indexed jumps,
reads from the FAST32 configuration bank (`memory.cpp`, `fill_ce_banks`)
and `MOVEM.L` across a longword boundary. In the synthetic ROM at
offset `$100`, loading five registers from `$1000` takes 46 ticks.
Starting at `$1002` requires ten reads and takes 86 ticks.

The earlier PC split at 1,639,227 followed an INTENA write at
`$F816F4`. In FS-UAE `custom.cpp` the strobe at 11,354,332 changes
readback immediately. IPL follows three colour clocks later.
`m68k_run_2ce` still dispatches `$F816FC` and then `RTS` at `$F816FE`
before entering `$F811F8` at tick 11,354,397. The synthetic interrupt
test checks both INTENA/INTREQ write orders with register and Chip RAM
instructions at both alignments. A [V1 host test](../desktop/src/state/tests.rs)
checks an outstanding write across HSYNC and restoration.

The timer latch writes at `$F8BBEA` and `$F8BBF0` take 45 and 48 CPU
ticks. In the cached loop at `$F8BC06` the five instructions take
34, 2, 6, 32 and 6 ticks. Both byte reads still wait for the CIA bus.
The diagnostic FS-UAE trace matched the pinned first 43 fields byte
for byte. The timer loop reaches `$F8BC10` at dispatch 1,681,297 after
8,193 reads of timer A high.

FS-UAE treats the custom register bank as CHIP16. A diagnostic long
read at `$DFF004` sampled VPOSR and VHPOSR at ticks 132 and 140,
yielding `$23000025`. The external sync bit in BPLCON0 latches the
beam at the write strobe. At `$F8BBA0` this happened at tick 11,358,284,
two ticks before retirement. Reading the held position gave `$1D1D`
instead of the previous `$1D1E` at dispatch 1,639,570.

The timer high-byte write at tick 11,364,637 changes the next register
access phase. In FS-UAE `cia.cpp` the timer divider retains its phase
across this write and VSYNC. The combined timer reads at 12,019,965
and 12,020,045 returned `$8003` and `$7FFF`. The tests check the
three startup edges and preservation of the divider in the host state.

For a format-zero RTE, the interpreter probes the format before
reading the frame. Only one format read occupies the bus in FS-UAE
`op_4e73_21`. The RTE tests check supervisor and user mode returns.
The signed and unsigned DIVL probes match `op_4c40_21`, with 48
internal clocks and a total of 51 or 52 ticks.

At dispatch 1,982,099 the DMACON write at `$F8B9C4` used to load
COP1LC immediately. FS-UAE `custom.cpp` waits for a DMA slot in
`COP_start_delay`. In `do_cycles_ce020` Copper synchronization
uses absolute colour clock boundaries. For synthetic ROM entry offsets
`$100` and `$102`, the first list word is visible at dispatch 6 and
the second at 10 and 11 respectively.

In field 52, line 25, `MOVE.B (A4)+,(A5)+` at `$F96542` took 12 base
clocks in FS-UAE and ten in Rumiga. The A1200 now reserves the two
odd slots per sprite from `custom.cpp` (`do_sprites_1`). The
[DMA tests](../crates/rumiga-core/src/emulator/dma.rs) check the bus
across HSYNC. The [sprite tests](../crates/rumiga-core/src/sprites.rs)
check the control and data strides for all four FMODE settings.
In field 56 the displaced OR.W at `$FC011E` takes five base clocks.
The synthetic ROMs also cover CLR and both directions of MOVE SR,
including the six internal clocks after the fetch for MOVE Dn,SR.

In field 56 the first late BSR.W at `$F80844` followed an interrupted
RTE. The FS-UAE 3.2.35 diagnostic build produced a byte-identical
prefix through field 60. At dispatch 2,110,127, RTE had prefetched
`$F80840` and `$F80844` in user mode before entering another interrupt.
On the second RTE only `$F80840` missed. Rumiga's supervisor tag for
`$F80844` delayed the return by one CPU tick. The stack write at
`$2700` then missed its grant at tick 15,609,000. Both machines now
dispatch `$F819BC` at tick 15,609,013.

The [RTE test](../crates/rumiga-core/src/emulator/scanline/a1200/)
unmasks a pending level 3 interrupt by returning to user mode. The
handler clears INTREQ just before the second RTE. In `op_4e73_21`
IPL is sampled again between the frame reads and the target prefetch.
For reset offset `$100` the two returns, LEA and BSR.W take 79, 40,
four and 15 CPU ticks respectively. The test also checks the user
cache tag. The instruction interpreter and the m68k pin are unchanged.

The same suite checks memory-to-memory MOVE, immediate operations,
shifts, register extension, multiplication and MOVEM.W against
`cpuemu_21.cpp`. At `$F829FC`, BCLR D0,D1 overlapped the preceding
transfer and left four ticks for AND.L. Its unaligned longword read
used two slots and its write used one. At `$F82822`, CMPI.B sent
the request for `$273F` five CPU ticks after dispatch. The word
MOVEM at `$F8CCBC` used three writes and took 29 ticks.

In field 57 a pair of SUB.W postincrements at `$F88664` and
`$F88666` must see the following DBF in the prefetch queue. FS-UAE
recorded separate reads and writes for both instructions, taking 19
and 20 ticks on the first iteration. The indexed TST.L at `$FD9D36`
requested `$BD98` at tick 15,958,483 and retired at 15,958,490.
The DMACONR read at `$F86A34` sampled BZERO at tick 15,960,044.
The synthetic one-word blit checks the sequence `$0240`, `$2240`,
`$0260`, `$2260` across a word read, control write and byte read,
as observed in FS-UAE `custom.cpp`.

In field 57, line 240, the first MOVEM.L read at `$F86D34` reached
slot 56 at tick 16,097,260. Rumiga reserved the slot for the line
blitter, even though the single-dot mode suppressed the destination
write. FS-UAE `blitter.cpp` (`decide_blitter_line`) still reads C
and skips the D transfer. The [blitter](../crates/rumiga-core/src/blitter.rs)
now uses the same dot decision for arbitration and drawing. The
single-register MOVEM test isolates that slot. With BLTCON1 set to
`$0051` the read takes 23 or 18 ticks depending on reset alignment.
With `$0053` it takes 19 or 14, exactly one bus slot less.

In field 58 DIVS.W at `$FE1828` runs from tick 16,327,003 to
16,327,059. In the immediate DIVS.W and DIVU.W tests, fetching two
words and adding 52 internal ticks without overlap takes 56 or 57
ticks depending on alignment (`op_81fc_21`, `op_80fc_21`).

STOP at `$F81472` starts at tick 16,336,930. The first interrupt
frame write requests the bus at 16,447,538. The handler at `$F811F8`
starts at 16,447,589 with the Copper at `$C10`. The core now carries
the two-colour-clock poll across HSYNC and times the three frame
writes, vector read and handler fetches on wake. The synthetic STOP
tests measure handler entry at ticks 189 and 193 for a new COPER
request, and 283,365 and 283,361 for the next field's VERTB
(`op_4e72_21`, `do_specialties`, `Exception_normal`).

The diagnostic build with POTGO logging matched the first 71 fields
byte for byte. At dispatch 2,214,467, MOVE.W at `$FBB00A` reads
`$5500` from POTGOR. After driving both pins high, Kickstart wrote
`$0F00` and left the unused port floating. FS-UAE `inputdevice.cpp`
reported 511 on both capacitors. The synthetic test drives and
releases each pin, checking `$5500`, `$5500`, `$1500` and `$1500`.
Rumiga retains digital levels in POTGOR without modelling analogue
charge curves. At `$FBAFFC` BTST D1,abs.L fetches the address and
IRC before reading CIA-A. The reference takes 28 ticks and the
following BNE takes zero (`op_0139_21`).

In field 61, Scc at `$FBAEB4` leaves one tick for LSR.W. At
`$FBAEEA` the queue contains EOR.W followed by BEQ.W. Recognising
the one-word EOR prevents an extra fetch. The operand read takes
slot 225, with the next dispatch on line 3. At `$FC51DA` the
indexed ADDA.W takes ten ticks, then JSR requests the stack at
17,066,953. At `$FC56AC` ANDI.B prefetches the untaken branch's
fallthrough at `$FC56B4`. BCLR there takes 28 ticks. The synthetic
tests also cover absolute short CLR, CMPI.L, ORI.B, displaced word
division and MOVE with PC-relative and absolute addressing.

The first transfer into the interrupt frame in field 84 exposed
two disk timing errors. FS-UAE `disk.cpp` calls DISK_update on
DSKLEN, a changed DSKSYNC and DSKBYTR. In field 40, line 279,
DSKLEN at `$FC03FA` accounts for 168 slots before the motor starts.
At HSYNC the position is eight bits with 472 ticks left over.
Counting the entire line produced 31 bits and 1,413 ticks.
The synthetic reset alignments give 27 bits and remainders of
537 and 793 for either write, or 793 and 1,049 for the read.

At the start of field 84 both drives now reach bit 23,698 with
6,774 words remaining and DSKPT at `$E566`. FS-UAE `disk_dmal`
returns `$14`. The two FIFO words own slots 9 and 11. The CPU
must arbitrate before the FIFO drains, even when requesting the
second half of a slot. With the Copper using the even slots, the
second frame write waits from slot 9 to 13. The handler starts
at tick 23,552,705 with the Copper at `$C14`. The instrumented
FS-UAE capture matched the first 86 fields byte for byte.

In field 94 the postincrement AND.L pair at `$FC6104` reads two
longwords, each after three effective-address ticks. At `$FC63FC`
ASL.W should overlap a preceding byte write. The next MOVE.L
has an index word `$6008` that resembles a branch. FS-UAE still
prefetches `$FC6404` at tick 26,656,366. At reset offset `$102`
the [synthetic test](../crates/rumiga-core/src/emulator/scanline/a1200/)
measures three ticks for the shift instead of seven.

In field 95 CLR.B at `$FC5B88` uses a brief indexed destination.
The CLR test covers all three widths and the internal tick between
IRC and the store. A JSR from `$F8489A` then enters Chip RAM. At
dispatch 2,258,016 MOVE.L A1,-(A7) at `$00D63C` took two base clocks
in Rumiga and eight in FS-UAE. The instrumented reference matched
the pinned capture byte for byte through field 98. It fetched
`$00D644` in slot 66 and wrote `$002658` in slot 68. Both now reach
`$00D63E` at the same relative time.

The [Chip RAM tests](../crates/rumiga-core/src/emulator/scanline/a1200/)
copy a subroutine using MOVE.L #imm,abs.W. An immediate containing
the RTS opcode is data. With reset offset `$100` the first call takes
26 CPU ticks. The push, LEA, MOVE.L, pop and RTS take 16, 8, 8, 12
and 15 ticks. With CACR.EI enabled the second call takes nine ticks
and the same sequence takes 12, 0, 6, 10 and 11 ticks. Instruction
cache hits avoid fetches while the stack still needs the chip bus.
A second program checks both paths of Bcc. Each branch takes eight
ticks. In the boot trace BEQ.S at `$00D654` falls through and needs
two Chip RAM fetches at slots 210 and 212.


In field 102, line 45, dispatch 2,296,473 at `$FC1798` saw
INTREQ `$1048` one CPU tick early. FS-UAE 3.2.35 `cia.cpp` logged
Timer B underflow at 28,709,420, the dispatch at 28,709,449 with
`$1040`, then ICRA at 28,709,450. The synthetic Timer B test
distinguishes ticks 369 and 370. The [serial test](../crates/rumiga-core/src/cia.rs)
checks the opposite phase. In field 56 the keyboard request starts
at HSYNC at tick 15,646,665. INTREQ changes 30 ticks later and
IPL follows at 15,646,707, after both dispatches at 15,646,706.
The core keeps the remaining CIA interrupt delay in half base clocks.

In field 119, line 12, RTS at `$F82946` requests `$9848` at
tick 33,510,696. FS-UAE `disk_dmal` assigns slots 9 and 11 to
the FIFO. The Copper takes slots 10 and 12. The previous instruction
already drained the first word. Its slot stays reserved until the
end of slot 9. The stack read gets slot 13, and both machines reach
`$FAF47A` after 15 base clocks. The [FIFO test](../crates/rumiga-core/src/floppy/read.rs)
checks reservation through the final transfer and release at HSYNC.
Without the Copper the synthetic RTS takes 15 CPU ticks with the
disk active and 11 with it idle.

In field 157, line 88, AND.W at `$0600FC` uses a brief PC-relative
index. FS-UAE `op_c07b_21` spends six CPU ticks on the effective
address and requests `$060110` at tick 44,379,582. The read uses
slot 41. RTS starts at 44,379,591, returns to `$06005E` and
MOVE.B D0,-(A1) writes in slot 47. The Chip RAM tests cover
byte, word and longword AND and a byte store following RTS.
The diagnostic FS-UAE build matched the pinned prefix through
field 158 byte for byte.

On line 89 at dispatch 2,428,739, MOVE.B -(A3),-(A1) at
`$0600C8` took three base clocks instead of eight. In
`op_1120_21` the source predecrement overlaps up to two CPU ticks.
The source read and destination write each require a grant.
The synthetic copy loop takes 16 CPU ticks per byte plus 16 for
each taken DBF with the instruction cache disabled. With CACR.EI
the taken DBF overlaps completely, while the last DBF still takes
eight ticks. Both reset alignments give the same loop timings.

In field 169, line 133, MOVE.L at `$070CFC` took three base clocks
instead of twelve. Its PC-relative displacement uses the same
effective-address timing as an address-register displacement.
The [Chip RAM tests](../crates/rumiga-core/src/emulator/scanline/a1200/)
exercise both operand widths of MOVEA, all three widths of MOVE,
word ADD and SUB, and immediate long ADD. At reset offset `$100`,
FS-UAE `op_203a_21` fetches `$1008` in slot 41 and reads `$1020`
in slot 43. ADDI.L uses slots 45 and 47. MOVE.L (d16,PC),(A1)+
reads the same operand in slot 49 before writing it. Each of the
three instructions takes 16 CPU ticks.

In field 169, line 148, dispatch 3,003,113 reached `$0706E2`
one base clock early after MULU.W at `$0706DE`. FS-UAE
`op_c0fc_21` and `op_c1fc_21` overlap at most two of 23
internal ticks with the final prefetch. Two consecutive immediate
multiplies in Chip RAM take 29 and 32 ticks at both reset offsets.
With register operands the sequence MULU, MULS, MULU, MULS takes
29, 25, 27 and 25 ticks. Both tests failed with unrestricted overlap.

In field 172, line 206, CLR.B (A0) at `$070EC4` took two base
clocks instead of eight. In `op_4210_21` the indirect destination
allows two ticks of overlap, followed by IRC and one tick before
the write. The Chip RAM test clears byte, word and longword first
indirectly, then with predecrement. The six instructions alternate
between 16 and 12 CPU ticks. At `$070F44` and `$070F48`, MOVE
reads the predecrement source before fetching the destination
displacement. The synthetic longword, word and byte copies take
24 ticks each at either alignment (`op_2160_21`, `op_3160_21`,
`op_1160_21`).

In field 175, line 91, AND.B abs.L,D0 at `$078636` took 18 base
clocks in FS-UAE and two in Rumiga. The diagnostic build matched
the pinned prefix through field 176. It fetched `$078640` in slot
55 and dispatched `$07863C` at CPU tick 49,498,066. In the
[Chip RAM tests](../crates/rumiga-core/src/emulator/scanline/a1200/)
reading CIA-A takes 43 or 39 ticks depending on reset alignment,
with the following BSET taking 82. On line 99, MOVE.L at `$079552`
reads an unaligned operand in slots 85 and 87, prefetches in 89
and writes in 91. MOVE.W at `$079558` reads `$0796C0` in slot 98
before writing DMACON in 103. Both traces now take the same path
at `$0700B4` on line 300.

In field 181, line 4, DBF at `$078E90` returned to `$078E46` two
base clocks late. The diagnostic build matched through field 183.
At tick 51,124,114 MOVE.L requested the first of two words at
`$DFF0A6` and `$DFF0A8`. FS-UAE `mem_access_delay_long_write_ce020`
accounts for both CHIP16 strobes together, leaving 16 ticks of
overlap at 51,124,130. After two ADDA.L instructions DBF still
has 12 ticks available. All three dispatch at the same time.
A cached loop writing two colour registers reproduces this case.

The following synthetic sequences were measured with FS-UAE
3.2.35 CPUEMU_21 at both reset offsets. Durations are in CPU ticks.

| First affected field and PC | Sequence | Durations |
| --- | --- | --- |
| 176, `$070B02` | NOT.B/W/L (A1) | 24, 16, 16 |
| 180, `$078D58` | MOVE.B/W/L (d16,A4),(A1) | 24, 24, 24 |
| 180, `$078DE8` | ST, SF and SEQ to (d16,A1) | 16, 16, 16 |
| 180, `$078DDA` | NOT.B/W/L (A1)+ | 28, 20, 36 |
| 181, `$078E4E` | AND.W/B/L (A1),D0 | 17, 12, 12 |
| 181, `$078E58` | ADDA.W, TST.L, ADDA.L, NOP | 16, 0, 16, 2 |
| 215, `$0790F0` | AND.W, LSR.W, AND.B, LSR.B | 8, 2, 6, 2 |
| 235, `$07029E` | MOVE.L #imm,abs.L | 28 |
| 235, `$070306` | DIVU.W, DIVS.W with register divisors | 48, 54 |
| 235, `$07031C` | MULS.W, MULU.W with brief indexes | 37, 40 |
| 237, `$070868` | MOVE.W/L/B (A1)+,abs.L | 40, 40, 32 |
| 237, `$070898` | SUBQ.B/W and ADDQ.W/L to abs.L | 32, 28, 32, 28 |
| 238, `$07036A` | CMPI.B/W/L to abs.L | 24, 28, 28 |

In field 215, line 5, AND.W retains only two ticks of overlap
after fetching `$0790F8` in slot 176. The shifts start at 60,788,598
and 60,788,600. In field 235, line 242, MOVE.L uses slots 120 and
122 for the extension stream and 125 for the write. DIVU.W starts
with six ticks of overlap. MULS.W fetches `$070324` in slot 195 and
reads `$011E58` in 197. The diagnostic trace matched through field
237. The five-PC disk checkpoint beginning at `$070646` matches
at dispatch 3,725,474 in field 237, line 303.

In field 238, line 254, SUBI.B at `$070398` shares its extension
timing with ADDI.B and their word forms. The diagnostic build with
queue logging matched through field 240. At `$0703B2` LEA fetches
`$0703BC` in slot 112. The following MOVE.W (d16,PC),D1 has
displacement `$6F9E`. Treating the extension as Bcc lost that
fetch. The two displacement tests check that LEA takes eight
ticks and MOVE.W takes 16.

In field 534 the first interrupt dispatch at `$079572` used to be
784 base clocks early. The instrumented FS-UAE build matched the
pinned trace through field 535. MOVE.W at `$070660` writes BLTSIZE
in slot 129 of line 16. The first two stack writes receive slots
131 and 134. The blitter delays the third until line 18, slot 73.
The CPU and interrupt entry share one interpreter step. The core
must apply the size write before arbitrating the frame transfers.
The synthetic COPER test starts a 16-word blit with priority on
the last instruction before level 3 entry. With either BLTSIZE
or BLTSIZH the handler starts at CPU tick 417 or 429 depending
on reset alignment (FS-UAE `Exception_normal`, `dma_cycle`).

In the extended run the first timing difference appeared at dispatch
10,037,134 in field 1,218, line 184. MOVEM.W at `$070650` took 1,338
base clocks in FS-UAE and 1,334 in Rumiga. The first PC split followed
in field 1,220, line 300 at dispatch 10,055,357.

A separate FS-UAE build tracing `audio.cpp` (`AUDxPER`, `audio_dmal`)
and `custom.cpp` (`alloc_cycle`) reproduced the first 1,222 fields of
the extended reference byte for byte. In field 1,218, line zero,
MOVE.W at `$079110` writes 335 to AUD0PER just before HSYNC. On line
one at `$079114` both emulators had 335 in the period register. The
running counter had reloaded 335 in FS-UAE and 339 in Rumiga.
FS-UAE grants AUD0 slot 13 on line 184, delaying the blitter.
The [bus](../crates/rumiga-core/src/memory/cpu_bus.rs) now applies the
period at the write strobe. The [DMA scheduler](../crates/rumiga-core/src/emulator/dma.rs)
advances Paula at the end of each AGA slot. The synthetic period test
checks reloads one slot before, at and one slot after the boundary.
A diagnostic restart from field 1,180 also reproduced the corrected
counter, sample pointer `$07A2B4` and remaining length of 57 words
at `$070654` on line 184.

### Super Stardust first playable level

Use FS-UAE 3.2.35 CPUEMU_21 and the same stock A1200 PAL profile.
Rebuild the private probe after updating `probe.inc`. The [level replay](../scripts/fsuae/stardust-level.input)
needs PSG disks 1, 6 and 2. Provide `disk6.adf` and `disk2.adf` beside
disk 1 or set `RUMIGA_SUPER_STARDUST_DISK6_ADF` and
`RUMIGA_SUPER_STARDUST_DISK2_ADF`. Both hosts check all three SHA-256
digests in [record.py](../scripts/fsuae/record.py). Allow 62 GiB for
the two uncompressed traces.

```sh
python3 -B scripts/fsuae/record.py --game stardust --level
python3 -B scripts/fsuae/compare.py --game stardust --level --check
```

The 8,100-field cold start matched FS-UAE at all 283,978,323
dispatches and all field boundaries with zero final drift. This
includes opcode words, PC, SR, address and data registers, VPOS,
interrupt registers, DMA control, Copper pointers and relative
clocks at dispatch. The raw cached blitter bits also matched.
A local streaming verifier checked the two binary traces with the
same field and dispatch criteria as [compare.py](../scripts/fsuae/compare.py).

Before the [68020 division fix](https://github.com/metaneutrons/m68k-rs/commit/1e91550a84bc58c73012744163e71a9606d77e25),
the previous CPU pin `58948fa` first differed at dispatch 78,559,195 in
field 2,436, line 128, after `DIVU.W` at `$05F798`. The 68020 leaves N and Z
undefined on unsigned word division overflow. FS-UAE sets N and clears
Z, yielding SR `$200A` instead of `$2002`. The comparison checks the full SR.

The first divergence with input was dispatch 5,431,088 in field 501,
line 259. After `OR.B D0,$BFE001` at `$0786D2`, Rumiga reached `$0786D8`
in four base clocks. FS-UAE took 31. The 020 fetches the absolute
address and IRC before the read and waits for both CIA strobes.
[Operand regressions](../crates/rumiga-core/src/emulator/scanline/a1200/operands.rs)
use synthetic ROMs at both reset alignments, including the decimal
predecrement and long postincrement operations on the firing path.

The hosts eject DF0 after fields 1,300, 2,130 and 5,200 and insert
disks 6, 1 and 2 after fields 1,364, 2,192 and 5,260 respectively.
The stopped drive retains its fractional bit clock. FS-UAE `drive_insert`
gave starting positions 64,709, 75,744 and 32,439 on the DD track.
The [drive tests](../crates/rumiga-core/src/floppy/read.rs) also check
the first splice after `inputdevice_vsync` consumes a random draw.

In field 6,168, eight low-resolution AGA planes in FMODE 3 use eight
slots per 32-slot group. Each fetch reads four words. The remaining
24 slots are available to other bus clients. The [fetch tests](../crates/rumiga-core/src/playfield/dma.rs)
check the plane order, vacant slots and pointer advances. In field
6,206, line 300, the Copper requested level 3 at base clock 881,860,972.
The CPU sampled the new level at 881,860,978. The [DMA tests](../crates/rumiga-core/src/emulator/dma.rs)
exercise both halves of the final clock and the separate blitter delay.

After the fire press at the end of field 7,950, dispatch 279,902,484
reads CIA-A port A bit 7 at `$0435F6`. In field 7,951 the branch at
`$0435FE` falls through to `$043600`, then `$043608` and `$043C32`.
After release at the end of field 7,970 the same branch skips
`$043600` in field 7,973 (test at dispatch 280,482,512). This checks
a response to live input in the first level. Later play, rendered pixels
and [audio samples](#paula-sound) are outside this comparison.

A separate diagnostic run sampled the full 2 MiB of Chip RAM at
50-field intervals from field 7,450 through 8,100. All 14 Rumiga
samples matched the FS-UAE memory dumps byte for byte. The standard
replay compares CPU and chipset traces without dumping memory.

### Game pixels against FS-UAE

Use the private ROMs, ADFs and pinned FS-UAE build described above. Rebuild
with the current [probe](../scripts/fsuae/probe.inc) if the local build
predates pixel capture. The two references need about 10 GiB combined.
They live under `target/uae/game-boots/<game>/level/pixels/`, separate
from the execution traces.

```sh
for game in turrican2 stardust; do
    python3 -B scripts/fsuae/record.py --game "$game" --level --pixels &&
    python3 -B scripts/fsuae/compare.py --game "$game" --level --pixels
done
```

Add `--check` to the comparison to require the pinned reference SHA-256
and zero differing pixels. Both strict pixel checks currently fail.
The [comparator](../desktop/examples/uae_trace/pixels.rs) writes
`pixel-differences.csv` with a count for every field and the first
difference in raster order, including both RGB565 values. The separate
execution checks still use `--level --check` without `--pixels`.

| Replay from reset | Identical fields | Differing pixels | First difference (FS-UAE / Rumiga) |
| --- | ---: | ---: | --- |
| Turrican II | 4,248 / 4,250 | 392 / 1,828,112,000 | Field 502, (138, 94), VPOS 73, `$0000` / `$9BB1` |
| Super Stardust | 8,098 / 8,100 | 60 / 3,484,166,400 | Field 6,655, (216, 382), VPOS 217, `$FFFF` / `$FFFE` |

#### Bitplane fetch control

The default FS-UAE build can read a block of bitplane data after the CPU
or blitter has overwritten words that the beam has already fetched. To
isolate this effect, build a second copy from the same verified archive.
The [control](../scripts/fsuae/build.py) changes one condition in
`custom.cpp`. At every `decide_fetch_ce` call within the vertical limit,
it advances `decide_fetch(hpos)` even if both `line_cyclebased` and
`blitter_dangerous_bpl` are clear. This applies from reset to the end of
each replay. There are no game, field or scanline filters.

```sh
python3 -B scripts/fsuae/build.py /path/to/fs-uae-3.2.35.tar.xz --fetch-control
for game in turrican2 stardust; do
    python3 -B scripts/fsuae/record.py --game "$game" --level --pixels --fetch-control &&
    python3 -B scripts/fsuae/compare.py --game "$game" --level --pixels --fetch-control --check
done
```

The separate build lives in `target/uae/fetch-control/`. Its captures
use `level/pixels-fetch-control/` and require another 10 GiB. Each has
its own [pinned hash](../scripts/fsuae/record.py). Both comparisons use
the same Rumiga binary, input, disk changes and strict pixel comparator.
The control leaves the default captures and checks unchanged. Two independent
control builds produced byte-identical captures. Rumiga matched all
1,828,112,000 Turrican II pixels and all 3,484,166,400 Super Stardust
pixels with `--fetch-control --check`.

Comparing the two FS-UAE captures directly gives these differences
across the entire 12,350 fields. VPOS counts Amiga scanlines. The pixel
count includes both output rows of each line.

| Replay | Field | VPOS with differences | Changed RGB565 pixels |
| --- | ---: | --- | ---: |
| Turrican II | 502 | 73–76 | 372 |
| Turrican II | 3,852 | 247–248 | 20 |
| Super Stardust | 6,655 | 217 and 225 | 56 |
| Super Stardust | 6,656 | 135 | 4 |

#### DMA reservations and memory reads

In FS-UAE 3.2.35 `custom.cpp`, `is_bitplane_dma` determines who owns
a bus slot from the cycle diagram. The renderer can defer the memory
read. When both guards in `decide_fetch_ce` are clear, `finish_decisions`
can advance the outstanding fetches to the end of the line through
`decide_fetch_safe`. This also affects individual reads in `fetch`
before the unrolled loop in `update_fetch`. Disabling the loop alone
would leave the delay in place. In Rumiga, [DMA arbitration](../crates/rumiga-core/src/emulator/dma.rs)
and [bitplane reads](../crates/rumiga-core/src/playfield/dma.rs) use
the same plane schedule. The shifter keeps the word read at that slot.

A separate diagnostic build logged the cycle diagram at each CE callback,
the words at the point of the scalar or block read, and intervening CPU and
blitter writes. Both default capture hashes were unchanged. On the nine
lines above, the plane, slot and sequence of word addresses agreed
with Rumiga. Each AGA transfer here contains four 16-bit words.

| Replay | Reserved slots | Words compared | Words with different values | Later writer |
| --- | ---: | ---: | ---: | --- |
| Turrican II | 612 | 612 | 17 | CPU |
| Super Stardust | 120 | 480 | 15 | Blitter |

For all 32 differing words the FS-UAE update ran at horizontal position
227 with both guards clear. Applying only writes between the reservation
and that update to the value latched by Rumiga reproduced the FS-UAE
word in every case. These measurements explain the renderer difference.
Establishing physical bus timing would require a hardware trace.

#### Raster timing evidence

Run the 14 synthetic PAL audit cases without private inputs with
`cargo test --locked -p rumiga-core --lib audit_`. The
[raster tests](../crates/rumiga-core/src/emulator/scanline/raster_tests.rs)
exercise the A500 and A1200 bus paths. A Copper WAIT followed by a PF2PRI
change must leave the earlier pixel red and turn the later one green.
Sprite DMA in slots 21 and 23 must see words 3 and 4 even if a CPU stall
has already advanced the blitter beyond those slots. The
[shifter tests](../crates/rumiga-core/src/playfield/shifter_tests.rs)
check half-bright output, fine positioning, palette selection and wide
transfers. The full core suite also checks unaligned pointers, the Copper
read path, sprite bank changes and right-edge color sources.

The register definitions come from the [Amiga Hardware Reference Manual,
third edition](https://www.ikod.se/wp-content/uploads/2020/08/Amiga_Hardware_Reference_Manual_3rd_Edition.pdf)
(chapters 3, 6 and 7 and appendix A) and the [Lisa 391227-01 specification,
section 2.1](https://www.devili.iki.fi/mirrors/haynie/chips/aa/lisaspec.pdf#page=6).
Source inspection of WinUAE `07491870` informed the AGA
[fetch word selection](https://github.com/tonioni/WinUAE/blob/07491870b61a20a4b6febf977dacbc2bec25437e/custom.cpp#L9134-L9151),
[palette reads](https://github.com/tonioni/WinUAE/blob/07491870b61a20a4b6febf977dacbc2bec25437e/custom.cpp#L4208-L4230)
and [distinct sprite bank and XOR phases](https://github.com/tonioni/WinUAE/blob/07491870b61a20a4b6febf977dacbc2bec25437e/drawing.cpp#L3997-L4094).
In particular, the repeated word for aligned FMODE 2 is a WinUAE
expectation. These tests do not establish physical chip timing. The game
replays below use the FS-UAE 3.2.35 captures.

In Turrican II field 722, VPOS 295, `CLR.W COLOR00` at `$005C54` reads
the destination before clearing it. FS-UAE's `custom_wget_1` strobes
the write-only OCS color register with the preceding bus word `$2F09`.
The trace records `$F09` in slot 190 and zero in slot 194. The
[palette tests](../crates/rumiga-core/src/emulator/scanline/palette.rs)
reproduce the 16-pixel span at x=576–591 and the byte-read behavior.
In field 3,852, VPOS 247, BPL1 reads `$786E` from `$01D9A8` in slot 127.
The CPU writes `$26` to `$01D9A9` in slot 178. The deferred read sees
`$7826`. BPL2 reads `$0400` from `$01DD38` in slot 123, before a CPU
write of `$40` to `$01DD39` in slot 186. The deferred read sees `$0440`.
The byte-store test moves the CPU grants to either side of slot 127
to check exactly which byte reaches the shifter.

In Super Stardust field 6,655, the first mismatch before the fix was
at x=234, VPOS 222. Both blitters wrote `$3DD2` to `$188EA2` in
slot 75 of line 219 and `$7FD2` in slot 53 of line 224. A CPU wait
left the blitter 1,812 base clocks ahead of the start of line 222.
Rumiga showed the later word two lines early. The
[scanline test](../crates/rumiga-core/src/emulator/scanline.rs)
checks writes on both sides of a 64-bit fetch. The core retains
overwritten words until the raster catches up, including across
suspend and restore.

With the fix, the first difference is on line 217. The control reads
`$989E` from `$188860` in slot 95 before the blitter writes `$9976`
in slot 129. In field 6,656, line 135, the control reads `$CDFE`
from `$1821F4` in slot 159 before the write of `$CDB3` in slot 203.

In Super Stardust field 5,098, a diagnostic trace of FS-UAE 3.2.35
shows the CPU writing `$0100` to BPLCON2 on line 0, slot 32. In AGA
palette read mode (`RDRAM`), `custom.cpp` (`COLOR_WRITE`) ignores
the Copper's writes of `$0FFF` to COLOR01 on line 0, slot 168 and
`$0008` to COLOR00 on line 168, slot 8. Both entries stay black.
Previously Rumiga displayed seven lines of 640 pixels in color,
accounting for 8,960 differences after line doubling. On line 0 of
field 5,099 the Copper clears RDRAM in slot 24 and writes the colors
again. Both fields now match. The [palette tests](../crates/rumiga-core/src/emulator/scanline/palette.rs)
cover CPU and Copper transfers, queued writes, AGA bank and nibble
selection, and the OCS behavior with bit 8 set.

The [blitter tests](../crates/rumiga-core/src/emulator.rs) cover the
first incorrect memory transfer behind Turrican II fields 2,540–2,695.
In field 2,539 the game starts a four-word, 196-row copy with BLTSIZE
`$3104` and BLTDMOD `$0021`. FS-UAE 3.2.35 `custom.cpp` masks bit 0
of BLTAMOD, BLTBMOD, BLTCMOD and BLTDMOD before sign extension. A row
advances the destination by 40 bytes. Rumiga advanced by 41, leaving
1,937 different bytes in Chip RAM. The first was at `$064A59`.
A separate probe now matches all 512 KiB at fields 2,538–2,542 and
2,600. All 156 affected fields match the pinned pixel reference.

Field 502 has different causes on the two machines.

- On the A500, BPL4 fetches `$FEF0` from `$061CE8` in slot 73 of
  VPOS 73. The CPU clears the word in slot 80. In a diagnostic build,
  FS-UAE's `long_fetch_16` read the cleared word in a batch at slot 227.
  Its output through field 502 matched the pinned capture byte for byte.
  Advancing `decide_fetch(hpos)` before CPU Chip RAM stores on lines
  70–90 in a separate control run restored the original word and
  eliminated all 372 pixel differences in that field. The standard
  comparison retains the original reference. Rumiga keeps the word
  fetched at its DMA slot. This is a timing comparison between emulators.
- On the A1200, the CPU writes BPLCON0 `$0200` over `$4600` in slot 189
  of VPOS 49. Dual playfield mapping ends at x=572. The last reads
  of BPL3 and BPL1 occur in slots 189 and 191. The block at 192
  disables the shifter at x=586 despite a three-pixel scroll delay.
  See `custom.cpp` (`BPLCON0_Denise`, `bpldmainitdelay`,
  `beginning_of_plane_block`, `update_denise`) and `drawing.cpp`
  (`pfield_expand_dp_bplconx`). The [scanline tests](../crates/rumiga-core/src/emulator/scanline/palette.rs)
  check both boundaries and the A500 read before the clear.

The first discrepancies used to occur during Kickstart. Both machines
now match FS-UAE across those entire fields. The A500 write of `$0444`
to COLOR00 at `$FC0130` takes effect at x=20 on line 205 of field 17.
The A1200 write of `$0111` at `$F8019C` takes effect at x=660 on line
302 of field 10. Previously the new color covered the whole line.

The [palette tests](../crates/rumiga-core/src/emulator/scanline/palette.rs)
execute synthetic stores at the measured clocks. FS-UAE 3.2.35
`custom.cpp` (`COLOR_WRITE`, `record_color_change2`) records the register
bank and beam position when the bus transfers the word. Rumiga now
orders CPU stores and Copper moves on that timeline. Sprite pixels use
the palette at their horizontal position, and writes to higher AGA
banks leave the first 32 colors intact.

The [shifter tests](../crates/rumiga-core/src/playfield/shifter_tests.rs)
use synthetic bit patterns at the source positions of two measured edges.
In Turrican II field 242, VPOS 150, the Copper changes DDFSTRT from
`$38` to `$28` at slot 124 and BPLCON1 from zero to one at slot 136.
Applying the final registers to the entire line moved an earlier edge
from x=180 to x=164. In Super Stardust field 178, VPOS 124, DIW opens at
129 but the first bitplane block starts at 145. The edge now appears at
x=154 instead of x=122. Both complete fields match the reference.

FS-UAE 3.2.35 `custom.cpp` (`beginning_of_plane_block`, `update_denise`,
`compute_toscr_delay`, `do_delays`) provides the timing model. Rumiga
records a load for each BPL1DAT fetch, using the fetch width, resolution
and independent odd and even scroll phases at that point. DIW clips the
result. A scroll change while an already fetched block waits for its
load phase is outside this model. In `drawing.cpp`, `pfield_init_linetoscr`
and `draw_sprites_1` both apply DIW_DDF_OFFSET. The [sprite tests](../crates/rumiga-core/src/sprites.rs)
check the resulting edges at x=654 and x=178.

Super Stardust also uses dual playfields during startup and eight planes
with 64-bit fetches in the first level. See `drawing.cpp` (`gen_pfield_tables`),
`genlinetoscr.cpp` (`CMODE_DUALPF`) and `custom.cpp` (`custom_wput_1`,
`BPLxPTH`, `BPLxPTL`). The tests cover playfield priority, transparent
pixels, the AGA second playfield palette offset and the two upper index
bits from the separate BPL7 and BPL8 pointers at `$DFF0F8–$DFF0FE`.

The [palette](../crates/rumiga-core/src/emulator/scanline/palette.rs),
[sprite](../crates/rumiga-core/src/emulator/scanline/sprite_tests.rs)
and shifter tests reproduce the following PAL observations against FS-UAE 3.2.35.

- In Turrican II field 243, the first COLOR00 writes on VPOS 147 at slots
  2 and 6 affect the preceding row at x=732 and x=748. The reference
  changes from `$F900` to `$F880` at x=732. In `custom.cpp`,
  `record_color_change` also records early writes at the end of the
  previous line. Rumiga retains the final 30 color sources across
  scanline boundaries, including suspend and restore. This preserves
  half-bright selection, the input to bitplane XOR and the sprite bank
  selector for early BPLCON4 changes. The desktop v1 adapter stores
  30 words and omits the extension when the horizontal window latch is
  clear and every source is zero.
- In Super Stardust field 353, VPOS 130, x=198, sprite 4 obscured PF1
  with white. With BPLCON2=`$0041`, PF2 is transparent at this pixel
  and PF1 wins over sprite pair 2. The output is now `$8B2C`.
  See `drawing.cpp` (`gen_pfield_tables`, `render_sprites`) for priority
  and `custom.cpp` (`expand_sprres`, `SPRxCTLPOS`, `record_sprite`,
  `isbrdblank`, `issprbrd`) for resolution, attachment and borders.
  In field 7,951 at VPOS 52, BPLCON3=`$00A0` selects hires sprites
  and a blank border. The two attached pairs start at hardware
  positions 138 and 416.
- In Super Stardust field 2,729, VPOS 104, sprite 3 at horizontal
  position 9 also reaches x=744 at the right edge. See `custom.cpp`
  (`decide_sprites`) for the wrap range and the FMODE restrictions.
  The SHRES sprite conversion follows `record_sprite_1`. For the pinned
  hires buffer it keeps samples 0, 1, 4, 5 and so on within each word.
  This describes the FS-UAE renderer, not a hardware measurement.
- In Turrican II field 440, VPOS 40, a stop at 465 exceeds the PAL counter
  limit of 455. The display window remains open across lines, revealing
  prefetched data at x=68. In Super Stardust field 2,789, VPOS 100,
  BPLCON0=`$1040` selects superhires. This forces a stop at line end
  even with the same DIWSTOP setting. The next line clips sprite 2 at
  x=20. See `custom.cpp` (`decide_diw`, `finish_decisions`,
  `HARD_DDF_LIMITS_DISABLED`).

The summary also isolates the interval starting with the first level input.

| Input through end of replay | Fields (inclusive) | Differing pixels | Share |
| --- | --- | ---: | ---: |
| Turrican II, move right | 4,151–4,250 | 0 / 43,014,400 | 0.00% |
| Super Stardust, fire | 7,951–8,100 | 0 / 64,521,600 | 0.00% |

Both modes use the same field-indexed input and disk changes. In FS-UAE
3.2.35, `vsync_handler_pre` handles input before redraw. The probe reads
the draw buffer after redraw and before `framewait`. It requests a full
redraw of the next field with `notice_screen_contents_lost`. Without it,
two Turrican II reference runs differed in fields 709–711 as FS-UAE reused
host buffers. With full redraws the repeated references for each game
matched byte for byte.

Each record contains a little-endian 32-bit field number starting at one
and 752 × 572 little-endian RGB565 pixels. FS-UAE's eight-bit channels
are truncated to Rumiga's precision. Coordinates start at (0, 0) in the
top left at low-resolution position 92 and PAL line 26. Each FS-UAE row
`y` is compared independently with Rumiga row `y // 2` at stride 754.
This covers the entire FS-UAE raster, including the border. Rumiga's
two extra columns and two extra rows have no counterpart. The test
cannot detect differences below RGB565 precision or in host scaling.

## Game replays with WinUAE

The [builder](../scripts/winuae/build_reference.py) exports
[WinUAE 07491870](https://github.com/tonioni/WinUAE/tree/07491870b61a20a4b6febf977dacbc2bec25437e)
into `target/winuae/src` and instruments the Unix port. The native executable
runs headless with SDL dummy drivers. This exercises the WinUAE CPU, chipset
and Denise renderer on macOS. The Windows frontend is outside this test.

Use Python 3.12+, Git, CMake, Ninja, a 64-bit little-endian host and Rust.
Tested with Xcode and Homebrew SDL3, pkg-config, libpng and libmpeg2 on Apple
Silicon. The default build fetches the commit. Pass `--repo /path/to/WinUAE`
to export it from an existing Git repository without changing its checkout.
Move the generated `src` and `build` directories aside before rebuilding.
The runner checks the hash of the builder, both probe files and the executable.

Use the [private game disks](#private-pal-game-boots-with-fs-uae) and the
[ROM variables](#private-tests) above. ROM and disk SHA-256 values are
checked before use. Super Stardust needs [additional disks](#super-stardust-first-playable-level)
as each swap enters the selected prefix.

```sh
python3 -B scripts/winuae/build_reference.py
python3 -B scripts/winuae/test_reference.py
RUMIGA_TEST_WINUAE=1 python3 -B scripts/winuae/test_reference.py
python3 -B scripts/winuae/run.py --game turrican2 --fields 32
python3 -B scripts/winuae/run.py --game stardust --fields 32
python3 -B scripts/winuae/run.py --game turrican2 --fields 900 --pixels
python3 -B scripts/winuae/run.py --game stardust --fields 1460 --pixels
```

The optional private test pins WinUAE hashes for 32 CPU fields and 65 pixel
fields on both machines. The [runner](../scripts/winuae/run.py) always
captures afresh. Omitting `--fields` replays the full 4,250 or 8,100 fields.
CPU traces use 116 bytes per dispatch and field marker on each side.
Reserve tens of GiB for full runs. Pixel mode uses 860,292 bytes per field
plus a CSV. Files remain under `target/winuae/<game>/{cpu,pixels}`. Reruns
replace the previous pair for that game and mode. Add `--check` to require
exact execution or RGB565 equality. Diagnostic mode reports differences
and fails on invalid captures.

The [WinUAE adapter](../scripts/winuae/probe.inc) samples IR in
`m68k_run_1_ce` and IRC in `m68k_run_2ce` before dispatch. It validates
the live PAL machine settings at hardware field rollover in `vsync_do`.
The [shared probe](../scripts/uae/probe.inc) records the boundary before
applying disk and input events for the next field. WinUAE's `newcpu.cpp`
adds a random wait at hard boot. With `rndseed=34952`, the first xorshift
value in `main.cpp` has its low 15 bits clear, giving a zero wait.
The comparator preserves the resulting beam position and interrupt state.

The raster hook runs after redraw in `vsync_handler_render`, before
`framewait` and host scaling. Broadcast overscan with hires, line doubling
and centering disabled gives a 756- or 760-column buffer. The shared
752 × 572 window starts at (2, 2), PAL line 26. The probe checks the
geometry and accepts only the first presentation for each completed
hardware field. A missing field fails the run. No time shift is applied.

WinUAE fills chip RAM with a power-on pattern by default. FS-UAE 3.2.35 and
Rumiga clear it. The runner sets `memory_pattern=false` so that all three
start from the same contents. With the pattern, Kickstart reads `$FFFFFFFF`
at address 4 instead of zero and takes another path on both machines.

| 32 fields from reset | A500, Turrican II | A1200, Super Stardust |
| --- | ---: | ---: |
| Matching instruction addresses | 459,457 | 1,248,693 |
| First PC split | None | None |
| First pixel difference | Field 17 | Field 10 |

WinUAE starts at VPOS 1 and Rumiga at VPOS 0 on both machines. The A1200 ROM
checksum loop at `$F800E0` takes about 45% more clocks in WinUAE. The A500 delay
loop costs the same in both. Reads from [empty addresses](#empty-addresses) agree.
Over 200 fields the A1200 executes the same 1,639,234 instructions until an
interrupt arrives at a different point in field 41. The A500 follows the same
path for 1,271,408 instructions, up to field 85.

FS-UAE 3.2.35 carries the 68020 code of WinUAE 3.3.0. WinUAE 3.4.1 Beta 1
(`6cac97f4`, 2017) replaced its prefetch accounting. Its source marks the
two extra clocks for consecutive prefetches as "maybe". WinUAE's
`rom_is_slow` is off for this machine and does not cause the difference.
The [MC68020 User's Manual](https://www.nxp.com/docs/en/data-sheet/MC68020UM.pdf),
section 8.2, gives a third reference. Its worst case has no cache hits,
no overlap and three-clock bus cycles, as in both UAE versions.

| CPU clocks per pass | Manual, worst case | FS-UAE and Rumiga | WinUAE |
| --- | ---: | ---: | ---: |
| Carry clear, `BCC.B` taken | 25 | 20 to 22 | 32 to 36 |
| Carry set, `ADDQ.L` executed | 24 | 22 to 24 | 24 |

WinUAE exceeds the bound only when the branch is taken. Both paths make six
bus accesses, so ROM wait states cannot explain that gap. Rumiga therefore
keeps the FS-UAE timing. A [regression test](../crates/rumiga-core/src/emulator/scanline/a1200/branches.rs)
checks the bound. The manual does not give the wait states of the A1200 ROM.
Absolute speed still needs a measurement on hardware.

The first 900 fields of Turrican II match in 636 fields and the first 1,460
of Super Stardust in 1,041. Neither clearing RAM nor the rules for empty
addresses changed these counts.
These measurements cover boot prefixes only.

### Sprite and playfield collisions

A synthetic ROM checks `CLXDAT` without private media. It needs
[vasm](http://sun.hasenbraten.de/vasm/) as `vasmm68k_mot` and the WinUAE build
from above:

```sh
python3 -B scripts/winuae/collisions.py
```

The [ROM](../scripts/winuae/collisions.s) draws random sprites and bitplanes,
sets random masks and reads `CLXDAT` 160 times in a row for each scenario. The
Copper changes `CLXCON` within the line. A second run also writes it from the
CPU, and on the A1200 adds `CLXCON2` and sprite resolutions up to superhires.
The [runner](../scripts/winuae/collisions.py) compares values only where both
emulators read at the same beam position.

| 100 fields from reset | Reads at the same clock | Different |
| --- | ---: | ---: |
| A500, Copper | 14,777 of 15,040 | 1 |
| A500, CPU and Copper | 14,400 of 14,720 | 0 |
| A1200, Copper | 4,249 of 13,280 | 2 |
| A1200, CPU and Copper | 4,543 of 13,440 | 0 |

The three differences are all in bit 0, playfield against playfield, at the
first read of a scenario. That read covers the setup code, which rewrites the
display registers while the previous picture is still on screen. The cause has
not been isolated. `--check` fails on these differences.

Most A1200 reads fall on other clocks than in WinUAE, so they cannot be
compared. Collisions on real hardware have not been measured.

WinUAE runs with superhires output on the A1200. At lower resolutions it skips
superhires sprite samples before it compares them. FS-UAE 3.2.35 evaluates
collisions once per line and by default omits playfield against playfield,
which makes it unsuitable as a reference here.
[Regression tests](../crates/rumiga-core/src/emulator/scanline/collision_tests.rs)
cover each bit, the masks, both chipsets and the position within the line.

### Paula sound

The [probe](../scripts/uae/audio.inc) in both reference builds writes a row
whenever the sample or volume of a Paula channel changes. Rumiga writes the
same rows. The [runner](../scripts/winuae/paula.py) compares them:

```sh
python3 -B scripts/winuae/paula.py --check
python3 -B scripts/winuae/paula.py --game turrican2 --level --check
python3 -B scripts/winuae/paula.py --game stardust --level --check
```

| Level replay against FS-UAE | Fields | Sample changes | `AUDxVOL` changes | Different |
| --- | ---: | ---: | ---: | ---: |
| Turrican II, A500 | 4,250 | 1,074,099 | 1,529 | 0 |
| Super Stardust, A1200 | 8,100 | 2,054,300 | 894 | 0 |

The values and their order match. The clocks differ by a constant 8 or 10 base
clocks on the A500 and 5 or 6 on the A1200, because the emulators count from
different points in the first field. Workbench 1.3 makes no sound, so
the runner rejects it.

The first command needs `vasmm68k_mot` and both reference builds, but no private
media. Its [ROM](../scripts/uae/audio.s) writes random values to random audio
registers on an A500 for 300 fields. This covers DMA, manual playback,
interrupts and modulation, each with three seeds.

| Random program against FS-UAE | Changes | Different |
| --- | ---: | ---: |
| Volume modulation, seed 1234 | 94,098 | 0 |
| Volume modulation, seed 4321 | 165,777 | 0 |
| Volume modulation, seed BEEF | 124,650 | 0 |
| Volume and period modulation, seed 1234 | 50,027 | 0 |
| Volume and period modulation, seed 4321 | 96,296 | 0 |
| Volume and period modulation, seed BEEF | 79,795 | 0 |

FS-UAE 3.2.35 differs from WinUAE `07491870` in two rules, where Rumiga follows
WinUAE. [The build script](../scripts/fsuae/build.py) patches both into
`audio.cpp`:

- `AUDxPER = 0` counts 65,536 colour clocks. FS-UAE uses `UINT_MAX - 1` cycles,
  about 8.4 million colour clocks.
- With period modulation the end of a sample block raises one interrupt. FS-UAE
  raises it in the middle of the last word and again at its end.

Against FS-UAE without this patch, the strict Super Stardust level comparison
fails in field 503. Rumiga then has the `AUD2` request bit set earlier, because
the program plays a word with period 0. CPU execution and sound were identical.
The pinned hash of that trace changed with the patch, the other pinned CPU and
fetch-control captures did not.

`AUDxVOL` takes effect when the period counter reloads, as in WinUAE. FS-UAE
applies it at once. Channel 0 receives no modulation, and there all 2,599
register changes and all 2,065 changes of the volume in effect match WinUAE.
WinUAE schedules audio DMA a few colour clocks differently. The random program
reacts to that, so the other channels cannot be compared with it.

On processors faster than the 68000 both references restart a channel when DMA
is switched off and on within one word. WinUAE requires 60 instructions in
between, Rumiga like FS-UAE does not.

These comparisons end at the converter. Filters and resampling follow the
coefficients in WinUAE and have only been checked with synthetic levels.
Real hardware has not been measured.

### A1200 hard disk boot

`hdf.py` boots a private image on the A1200's IDE port in both emulators.
Each gets a copy, the original stays unchanged. Use the ROM revision that
the installed Workbench expects.

```sh
python3 -B scripts/winuae/hdf.py --hdf /path/to/disk.hdf --rom /path/to/kick.rom --check
```

WinUAE serves IDE requests from a host thread, so the instruction streams cannot
be compared. `--check` requires the same screen in the last field and
the same set of written sectors. Written contents may differ in timestamps.

A drive reports its own geometry. The RDB on the disk describes logical
cylinders and may exceed what the ATA registers can address. Rumiga uses
RDB values of up to 16 heads and 255 sectors per track and otherwise
reports 16 heads and 63 sectors. WinUAE derives the geometry from the image size.
With 256 sectors per track in IDENTIFY, the `scsi.device` of Kickstart 40.068
resets the drive in an endless loop. INITIALIZE DRIVE PARAMETERS takes
a sector count of zero as 256.

Commands that reach past the last sector end with IDNF and transfer nothing.
WinUAE shortens a transfer that starts inside the disk. The
[IDE tests](../crates/rumiga-core/src/ide.rs) cover these rules.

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
