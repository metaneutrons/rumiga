# PAL A500 cold start and sync pins

Use a 68000, OCS, 512 KiB Chip RAM, no slow RAM and no genlock.
The private case powers on with the ROM overlay asserted, empty DF0,
no disk swaps and no injected input. The public probes use separate
synthetic ROMs and the blank disk fixture from the port tests.

## Reproduction

Set `REF` to the [pinned Unix builder](../../references/README.md)
and `ARCHIVE` to the original FS-UAE 3.2.35 tarball. The scripts verify
the WinUAE 877cde8b build and FS-UAE archive before use.

```sh
cargo test --locked --test sync --test slots --test peripherals --test fences
python3 -IB tools/conformance/references/test_cases.py
python3 -IB tools/conformance/references/ports.py "$REF" --sync --archive "$ARCHIVE"
```

Set `RUMIGA_MEDIA_A500` privately to a 256 KiB Kickstart 34.005 ROM.
The [media manifest](../matrix.toml) pins its SHA-256. Discovery skips
missing media. A selected run fails if the ROM is absent or mismatched.

```sh
python3 -IB tools/conformance/references/boot.py
python3 -IB tools/conformance/references/boot.py --ref "$REF" --fields 86
python3 -IB tools/conformance/references/boot.py --ref "$REF" --polled-keyboard --fields 87
python3 -IB tools/conformance/references/boot.py --ref "$REF" --polled-keyboard --video
python3 -IB tools/conformance/references/boot.py --ref "$REF" --archive "$ARCHIVE" --video
```

The WinUAE recorder checks that DF0 remains empty. Its CIA hooks only
log incoming sync edges, keyboard bytes and interrupt state. FS-UAE
uses an empty drive path. With `--video`, the FS-UAE CPU recording with
the redraw hook must reproduce the recording without it. Temporary ROM
fixtures, CPU streams and RGB buffers stay under `target/`.

## Public observations

The [13 programs](../../roms/sync.txt) run twice per reference. The
recorder requires identical repeated traces, then compares the CPU
window through entry to the terminal branch and the corresponding
register reads. The [compact windows](windows.txt) preserve WinUAE's
observations, including the differing reads. The live comparison exits
nonzero on a difference.

- `beam`, `long` and `pause` cover VPOSR/VHPOSR, byte lanes, LOF, and
  BPLCON0 external sync without a signal. After release the first
  VHPOSR read is $0207. Immediate release incorrectly gives $0209.
- `beamwrite` covers direct writes and ANDI.W read-modify-writes to
  the read-only raster ports. The CPU completes both cycles. VPOSR
  stays zero and VHPOSR progresses from $0126 to $014E. The nine CPU
  starts and four MOVE reads match WinUAE. FS-UAE first differs at
  $FC0010 (VERTB) and returns $0025 for the first VHPOSR read.
- `empty` and `mirror` exercise unpopulated expansion space and custom
  mirrors. The empty extension read in `empty` follows a ROM fetch.
  WinUAE `memory.cpp dummy_get_safe` distinguishes ROM from RAM execution.
  See also `memory_reset` and `fill_ce_banks`.
- The [68000 bus tests](../../../../crates/rumiga-core/tests/fences.rs)
  also execute a short program in Chip RAM at $0400. Reads of the
  absent clock and nearby vacant ports ($D8, $DB, $DC and $DD banks)
  expose the next instruction word. D0 is $72AA after the word read
  and $72BB after the odd byte read. WinUAE and Rumiga observe these
  values at ticks 936 and 1,016. FS-UAE observes them at 928 and 1,008.
  This does not qualify every floating bus or DMA interaction.
  The ROM write probe checks that the 68000 completes the cycle and
  reads the original word back (WinUAE `memory.cpp kickmem_wput`).
- `uart`, `period` and `volume` cover idle SERDATR and register latches.
  They do not test serial transmission or audio DMA. `writeonly` covers
  the idle OCS read path and its write side effect in `custom_wget_1`.
  Readback next to an active DMA transfer needs separate qualification.
- `vertical` and `wrap` check the CIA-A and CIA-B counters through
  the CPU port. `horiz` samples CIA-B across the transfer delay.

In WinUAE `custom.cpp check_hsyncs_hardwired`, CIA-B receives the
HSYNC trailing edge at HP 35. The measured first two edges are ticks
280 and 2,096. CIA-A receives VSYNC end at line 5, HP 18 in short
fields. The first two edges are 7,408 and 574,000. The board test
checks CIA-B commits at 600 and 2,520 and CIA-A at 7,800 and 574,360.
It also checks an in-flight transfer across suspend and external sync.
The counter delay follows the existing [todtim hypothesis](../interrupts/README.md).
No physical hardware was measured here.

WinUAE agrees on 12 complete windows. In `horiz` the first difference
is the dispatch at tick 464 after the read at $FC002C. WinUAE returns
one while Rumiga still returns zero. Three reads differ in total.
Both WinUAE builds start with the CIA accuracy flag clear. See the
[reset control](#reset-control) before interpreting these early reads.
FS-UAE differs on all 13 CPU windows and agrees on all reads in
`mirror` and `writeonly` only.

## Private cold start

Time is in eighths of a CCK. The recorder compares tick, PC, SR,
INTENA, INTREQ, D0, D1 and A7 from reset without realignment.
Field zero precedes the first marker. Each reference supplies its
own exclusive end tick. A CPU record at the final marker tick counts
towards the recorder's marker but lies outside the comparison. With
one field WinUAE records 15,688 rows, of which 15,687 precede tick
564,784 and match. The candidate runs to the later bound even after a
mismatch. CPU comparison reports the first difference per reference.

The 86-marker WinUAE run matches all 1,283,310 dispatches. In the
256-marker run the common prefix reaches 1,283,667. The last matching
start is $FC1FA8 at tick 48,784,800 in field 86. WinUAE delivers
keyboard byte $04 at 48,784,736 and observes CIA-A ICR1 $E8 at
48,784,824. It enters $FC0CE2 at 48,785,040 with INTREQ $1048.
Rumiga continues at $FC1FAE at 48,784,864 with $1040. A separate
observation of `Trace::changes` and `Trace::events` finds the CIA-A
interrupt at 48,793,984. The handler starts at 48,794,216 and reads
$88 from ICR at 48,795,624 and $04 from SDR at 48,796,784. Thus the
same byte arrives with different timing. The next WinUAE byte ($02)
appears at 48,813,792, exactly 16 PAL lines after $04. In the default
keyboard mode `cia.cpp CIA_hsync_posthandler` polls every 16 lines,
and `cia_keyreq` loads SDR directly. Rumiga's [keyboard wire
model](../ports/README.md) clocks serial edges independently of HSYNC.
The last rising CNT edge transfers $04 into SDR at 48,793,917.
The 9,181-tick gap relative to the poll already exists at the byte
boundary. The corresponding IRQ gap is 9,160 ticks and the handler
gap is 9,176. The [phase sweep](../ports/README.md#cia-serial-and-interrupt-boundaries)
holds that byte boundary fixed to isolate delivery. Both observed
wire completions ($04 and $02) fall outside the affected E residues.
The observed interval does not establish a hardware IRQ delay.
FS-UAE already has VERTB set at $FC00D8 at tick 80, the second dispatch.

### Byte polling control

WinUAE 877cde8b `cia.cpp CIA_hsync_posthandler`, `cia_keyreq` and
`CIA_sync_interrupt` define the alternate experiment. At cold start the
first zero arrives at 27,248. Without an acknowledgment the 64th wrap
repeats it at 36,260,080. In the Workbench run, CIA-A asserts IRQ at
48,784,824 and 48,813,864 for the next two bytes in both implementations.
In Rumiga, PORTS follows eight ticks later in each case.

With `--polled-keyboard`, the empty-drive run matches all 1,293,525
dispatches before marker 87. Both empty DF0 and Workbench match 1,293,697
dispatches before the first difference in field 87. At $FE8F92 the
guest compares the low CIA-A TOD byte at $BFE801. At tick 49,343,504
WinUAE reads one and Rumiga reads zero. At $FE8F96, tick 49,343,544,
SR is $19 versus $14. The field 256 disk prompt remains pixel-identical
to WinUAE.

An extra Workbench tap after `CIA_tod_check` in `ReadCIAReg` left the
[188-field CPU digest](../README.md#first-read) unchanged. The CIA-A
sync input arrived at 49,343,296. On the read, WinUAE reports HP 158
and offset 63. Its horizontal comparison has already advanced TOD.
Rumiga's existing transfer model schedules the increment at 49,343,640.
Its next read at 49,343,744 observes one. Keep this disagreement
separate from keyboard delivery and from physical timing claims.

The last complete progressive PAL window at marker 256 shows the
disk prompt. The host anchors each window to the observed Agnus wrap
and uses the [Denise crop](../../src/denise.rs) starting on VPOS 26.
At 752 by 286 Hires samples the RGB565 values match both references,
including both copies of each row in the 752 by 572 reference output.
No offset search, image filter or scaling is used to align the content.
This checks one complete active picture. Earlier pictures, blanking,
audio and [booting from a disk](../README.md#workbench-13d) are outside
this comparison.

## TOD polling and alarm audit

The four [vAmigaTS todtim programs and A500 ECS photographs](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/CIA/TOD/todtim)
provide a cross-check on the PAL transfer hypothesis. Set `TOD` to that
revision's `CIA/TOD/todtim` directory and use the same private ROM as
above. Each program boots from reset with DF0 inserted, the wire keyboard
and no injected events.

```sh
python3 -IB tools/conformance/references/tod.py --disks "$TOD"
python3 -IB tools/conformance/references/tod.py --disks "$TOD" --ref "$REF" --archive "$ARCHIVE"
```

`todcntA1` polls for the first increment after reset at VERTB.
`todcntB1` polls for five. The IRQ cases read VHPOSR in the handler.
The bars encode the sampled line and a running average of the low byte.
Read both bytes MSB first, at x 360 and every fourth line starting at
VPOS 50 and 98. RGB565 $3186 and $CE79 correspond to zero and one.
The first command checks the line throughout fields 200–460, requires
the photographed word to occur and checks the final word separately.
The second compares the decoded words at field 460 and exits nonzero
on any difference. FS-UAE must repeat its CPU stream with the video tap.

| Probe | Photo | Rumiga range | Rumiga 460 | WinUAE 877cde8b | WinUAE 98487502 | FS-UAE 3.2.35 |
| --- | --- | --- | --- | --- | --- | --- |
| todcntA1 | 05CF | 05CE–05D0 | 05CF | 0598 | 0644 | 0525 |
| todcntB1 | 0571 | 056F–0572 | 0570 | 0560 | 0483 | 053B |
| todirqA1 | 0658 | 0658–065A | 0659 | 0658 | 0658 | 0576 |
| todirqB1 | 0669 | 0669–066B | 0669 | 0669 | 0669 | 0576 |

The photos have no known sample count. Rumiga and both references
use OCS. The observed agreement with ECS is consistent with the model
but cannot resolve an individual 8520 transition. No new physical run
was made. The fixed field check protects repeatability only.

### Reset control

To isolate `horiz` and `vertical`, log `acc_mode()`, the counter and
the pending deadline at `CIA_tod_handler`, `CIA_tod_inc` and after
`CIA_tod_check` in the TODLO read. Log the assignment in
[`CIA_vsync_prehandler`](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/cia.cpp#L1420-L1455).
Both two-field CPU traces remained byte-identical with those taps on
each build.

- Both builds first set `cia_cycle_accurate` at tick 5,456. In the
  newer build, the CIA-B deadlines are 760 and 2,680. Reads at 424 and
  2,424 increment early through the `!acc_mode()` path. Initializing
  just this flag to true in a control build moves both increments to
  their deadlines. Rumiga's corresponding ticks are 600 and 2,520.
- The CIA-A pulse at 7,408 arrives with the flag set. WinUAE 877cde8b
  increments at 7,816, Rumiga at 7,800 and 98487502 at 7,960. The
  read at 7,904 separates the newer build from the other two. Thus
  the newer build differs in two of the 13 windows. The reset flag
  does not explain the field 87 disagreement.

### WinUAE controls

In a separate checkout of the same builder, change only `REVISION` in
`scripts/winuae/build_reference.py` to
[984875027c38d332261809b58fafce53306f1a61](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/cia.cpp#L1114-L1210)
and rebuild. This keeps the original baseline available.
Applying [1275c43d](https://github.com/tonioni/WinUAE/commit/1275c43da170ebd99334a7f7b9990b791caed117)
alone to the baseline also reproduces all four newer words. It changes
the pending TOD checks to use a deadline on the continuous CCK clock
and handles scheduled updates on repeated accesses. The fixed part
of `tod_inc_delay` stays at 12 E periods.

With the polled keyboard, both empty DF0 and Workbench now share
1,293,701 starts with the newer build. At the same CIA-A input tick
49,343,296 the deadline is CCK 6,167,975 (63 CCK later). Reads at
ticks 49,343,504 and 49,343,744 return zero, then 49,343,984 returns
one. Rumiga already sees one on the second read. The first different
dispatch at $FE8F96 is now tick 49,343,784, SR $14 in WinUAE and $19
in Rumiga. The empty-drive picture at marker 256 still matches. With
buffered disk DMA the [first Workbench block](../README.md#isolating-keyboard-timing)
still differs at word 52 with 549 of 7,358 write times different.

In a separate sensitivity run, reducing only `TOD_INC_DELAY` in the
newer WinUAE build from 12 to 8 E periods produced 05CF and 0570 for
the polls but 069A and 0655 for the handlers. This modified build is
excluded from the reference table. Keep the [counter and alarm](../../../../crates/rumiga-cia/src/tod.rs)
deadlines separate. The experiment gives no basis for a global delay
change.
