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

The [25 programs](../../roms/sync.txt) run twice per reference. The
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

WinUAE 877cde8b agrees on 21 complete windows. In `horiz` the first difference
is the dispatch at tick 464 after the read at $FC002C. WinUAE returns
one while Rumiga still returns zero. Three reads differ in total.
Both WinUAE builds start with the CIA accuracy flag clear. See the
[reset control](#reset-control) before interpreting these early reads.
FS-UAE differs on all 25 CPU windows and agrees on all reads in
`mirror` and `writeonly` only.

### TOD phase controls

These four public 68000 programs isolate the three CIA-A reads from the
[private field 87 comparison](#byte-polling-control). They run without
Kickstart or a guest disk driver. VPOSW selects LOF. A brief external
sync hold places both VSYNC end edges at residue 96 modulo 160. The
first edge in the long case is at tick 8,416 (HP 132), the short one at
7,456 (HP 18). The three TODLO strobes follow at +208, +448 and +688
ticks. Each MOVE.B result is visible in D0 on the next dispatch, 40 ticks
after its strobe. The private long-field pulse is at 49,343,296 with
the same residue and strobe offsets.

The alarm variants change only the immediate alarm value from 2 to 1.
The next increment reaches 1. ICR masks stay clear in all four cases.

| Program | Rumiga | WinUAE 877cde8b | WinUAE 98487502 | FS-UAE 3.2.35 |
| --- | --- | --- | --- | --- |
| `todlong` | 0 1 1 | 1 1 1 | 0 0 1 | 0 0 0 |
| `todshort` | 0 1 1 | 0 1 1 | 0 0 1 | 0 0 0 |
| `todlongalarm` | 0 1 1 | 0 0 1 | 0 0 1 | 0 0 0 |
| `todshortalarm` | 0 1 1 | 0 0 1 | 0 0 1 | 0 0 0 |

- [877cde8b](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/cia.cpp#L1149-L1208)
  compares horizontal position with a relative delay of 63 CCK. The first
  long-field read is at HP 158, so the read increments immediately. At
  HP 44 in the short field it schedules HP 63 instead. Predicting an
  alarm bypasses that lazy path. The scheduled increments occur at 8,920
  and 7,960, both +504 ticks from the input.
- [98487502](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/cia.cpp#L1150-L1216)
  uses continuous CCK deadlines 1,115 and 995. It increments at +504
  in every case. Run `ports.py "$REF" --sync` against the separate
  [builder](#winuae-controls). The runner verifies the complete ordered
  compact trace against a revision-specific SHA-256. Nineteen of 25 CPU
  windows agree. Both live comparisons exit 1.
- FS-UAE executes these reads eight ticks later. Its `CIAA_tod_inc`
  call occurs at tick 9,112 for both field lengths, coincident with
  the final long-field read and after the final short-field read.
  The handler runs after all three reads. These CPU timelines already
  differ at reset.
- In the [board test](../../../../crates/rumiga-core/tests/peripherals.rs)
  the same input phase produces the first count at +344. It checks the
  tick before and at transfer, with and without earlier polling. Only
  the matching alarm sets ICR bit 2. The IRQ pin remains inactive.

For the diagnostic taps, log the input handler, counter increment and
TODLO read in `cia.cpp` with `get_cycles() * 8 / CYCLE_UNIT`. For
WinUAE log `current_hpos()` and `tod_offset` or `tod_cck` after
`CIA_tod_check`. Each of the four two-field CPU recordings matched
the corresponding uninstrumented recording on all three builds.
The [offline CPU test](../../tests/sync.rs) checks the prefix against
877cde8b and the entire three-read sequence against the board contract.
The live runner compares every dispatch directly against its reference.

### TOD read windows

Run `cargo test --locked -p rumiga-conformance --lib tod_read_window`.
The [CPU test](../../src/ports.rs) observes CIA-A strobes and D0 on the
following dispatch. Each of the four phase controls starts from reset
for every sample. This separates the time of the read from the effect of
an earlier read. Neither the keyboard protocol nor a disk is involved.

To repeat on UAE, take the expanded prefix from `ports.programs("sync")`
before the first `1039` in each `tod*` case. Append zero or one
`1039 00bf e801`, then N NOPs and a final `1039 00bf e801`. Use N =
0, 3, 5, 8, 10, 13, 15, 18, 20 for a single read and stop at 13 for a
pair. Run `ports.capture` twice per ROM with no events and `fields=2`.
Require identical CPU recordings and read D0 at the terminal branch
with `disk.dispatches`. All 60 pairs of captures repeated on each build.

The digits are the final byte in successive E slots. Single reads span
+208 through +528 ticks from the Rumiga sync edge. Paired reads start at
+208 and sample again at +328 through +528. FS-UAE columns refer to the
same programs. Its final dispatch is eight ticks later in every case.

| Build | Programs | Single | After one read |
| --- | --- | --- | --- |
| Rumiga | All four | 000011111 | 011111 |
| WinUAE 877cde8b | Long, alarm 2 | 111111111 | 111111 |
| WinUAE 877cde8b | Short, alarm 2 | 000011111 | 011111 |
| WinUAE 877cde8b | Both lengths, alarm 1 | 000000001 | 000001 |
| WinUAE 98487502 | All four | 000000001 | 000001 |
| FS-UAE 3.2.35 | All four | 000000000 | 000000 |

In the old short-field alarm-2 case the +368 read returns one in
isolation and zero after the +208 read. The continuous-clock build
removes this dependency. Rumiga and that build disagree at +368,
+408, +448 and +488 with either history. The samples bracket the
transfers at (328, 368] and (488, 528] respectively. Exact deadlines
come from the board test and the reference hook. Neither set of
programs measures a physical 8520.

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
The second verifies every reference marker from 200 through 460 and
compares all 261 decoded words by field. It reports the first mismatch,
the number of differences and the number of photo hits. A matching last
word cannot hide an earlier mismatch. Any difference yields a nonzero
exit status. FS-UAE must repeat its CPU stream with the video tap.

| Probe | Photo | Rumiga range | Rumiga 460 | WinUAE 877cde8b | WinUAE 98487502 | FS-UAE 3.2.35 |
| --- | --- | --- | --- | --- | --- | --- |
| todcntA1 | 05CF | 05CE–05D0 | 05CF | 0598 | 0644 | 0525 |
| todcntB1 | 0571 | 056F–0572 | 0570 | 0560 | 0483 | 053B |
| todirqA1 | 0658 | 0658–065A | 0659 | 0658 | 0658 | 0576 |
| todirqB1 | 0669 | 0669–066B | 0669 | 0669 | 0669 | 0576 |

The emulators in this table use OCS. The ECS photos have no known
sample count. Each program computes a running average for the low byte.
Consecutive words therefore share samples. A photo hit is a consistency
check, not an independent trial or a measurement of one 8520 transition.
The fixed field check protects repeatability. No new physical run was made.

### Chipset control

To check whether the OCS/ECS distinction accounts for the two missed
counter words, run the four disks again on WinUAE 98487502 with
`chipset=ecs`. Keep the A500 profile, CPU, timing, memory and disk
settings. Recompile `newcpu` with `winuae.instrument` after changing
the A500 recording guard in the local copy of `rumiga.inc` to require
both ECS bits instead of OCS. The guard checks the chipset on every
field. No emulation code changes.

Both WinUAE configurations give the same ranges, photo hit counts and
field-460 words. In the table below a hit means the displayed word equals
the photo. A difference compares the OCS emulator with Rumiga in the
same field. Each column covers 261 fields starting at 200.

| Probe | Rumiga hits | WinUAE hits | FS-UAE hits | WinUAE differences | FS-UAE differences |
| --- | ---: | ---: | ---: | ---: | ---: |
| todcntA1 | 221 | 0 | 0 | 261 | 261 |
| todcntB1 | 14 | 0 | 0 | 261 | 261 |
| todirqA1 | 2 | 202 | 0 | 247 | 261 |
| todirqB1 | 250 | 248 | 0 | 4 | 261 |

The first different word occurs at field 200 in each comparison
except WinUAE todirqB1, which first differs at 201. That pair agrees
at field 460 despite the four earlier differences.

The two counter observations favor retaining the earlier transfer.
The CIA-A IRQ word occurs in only two Rumiga fields. Reaching all four
words somewhere in the window gives weak evidence for the alarm delay.

### Isolating the alarm from acknowledgement

In `todirqA1`, the level-2 handler clears PORTS before reading CIA-A
ICR. This is the [held-line case](../interrupts/README.md#tod-acknowledgement).
On WinUAE 98487502 log `ICRIRQ`, the two delayed INTREQ callbacks
and the event slot in `MISC_handler`. Through marker 220 both the
unmodified CPU recording and the one with order probes have SHA-256
`18ceba70e360afcca010b235504ee427180b148facd58110dcdf1734e163727b`.

All 32 natural CIA-A IRQ assertions in the guest test window match
Rumiga. The first is at tick 106,753,144. PORTS follows at 106,753,152
and both handlers read VHPOSR $0610 at 106,753,384. After the clear,
at 106,754,120 WinUAE applies external set in slot 0, then software
clear in slot 1. Its readable INTREQ is $000C and the delayed value
is $0004. The ICR read follows at 106,754,184. The first different
dispatch in the handler sequence follows RTE. WinUAE resumes at
$0703E2 at 106,754,368. Rumiga re-enters $07022E at 106,754,544.

Relink only `events.cpp` with the [allocator control](../../references/tod_ack.py).
This reverses the two callbacks. All 531,652 recorded starts from
106,725,544 to marker 220 (124,931,432 exclusive) match Rumiga on
the CPU columns listed above. This is a local comparison after boot.
Repeating the 460-field video captures with that control removes all
247 CIA-A and four CIA-B differences in fields 200–460 without changing
CIA timing. The control does not supersede the stock results or
establish the physical alarm delay.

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
  the newer build differs in both reset probes. The reset flag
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

A scheduling control used [WinUAE PR 798 at cd7c914d](https://github.com/tonioni/WinUAE/pull/798/commits/cd7c914d7ce0cabd7d3990082db194dbbfca725b).
Relink only its `cia.cpp` against the 98487502 build with
`winuae.instrument`. The [60 read windows](#tod-read-windows) give the
same final bytes and dispatch ticks as 98487502. On Workbench with
polling, synchronous Denise, writable DF0 and no input through marker 89,
both builds record 1,316,021 CPU rows. The SHA-256 of both recordings
with and without schedule and TODLO taps is
`28dc3fd02f191ebea5fc0c73510f908323e56bd98da3a68b178fcc0e200a7834`.
Both schedule 63 CCK and read 0, 0, 1 with the latch clear. This rules
out the scheduler change as a remedy for this cycle-exact A500 case.
FS-UAE already differs at tick 80 in INTREQ and at tick 9,437,664 in
dispatch time. Its Workbench stream cannot adjudicate field 87.

In a separate sensitivity run, reducing only `TOD_INC_DELAY` in the
newer WinUAE build from 12 to 8 E periods produced 05CF and 0570 for
the polls but 069A and 0655 for the handlers. This modified build is
excluded from the reference table. Keep the [counter and alarm](../../../../crates/rumiga-cia/src/tod.rs)
deadlines separate. The experiment gives no basis for a global delay
change.

### Counter deadline sensitivity

Use isolated builds of the same Rumiga tree. In `Tod::pulse` change the
fixed `2 * GROUP` term to one or three groups. Compensate `ALARM_DELAY`
by the opposite amount to hold the enabled alarm deadline fixed. Each
group spans four E periods (160 board ticks). Use `tod.py --disks "$TOD"`
as above. The table shows field 460. A match with a photo requires the
word to occur somewhere in fields 200 through 460.

| Count shift | todcntA1 | todcntB1 | todirqA1 | todirqB1 | Photo words observed |
| --- | --- | --- | --- | --- | --- |
| −4 E | 05BB | 055C | 0659 | 0669 | 2/4 |
| Stock | 05CF | 0570 | 0659 | 0669 | 4/4 |
| +4 E | 0644 | 0483 | 0659 | 0669 | 2/4 |

Repeat the empty-drive comparison with `--polled-keyboard --fields 89`.
The −4 E build moves the first difference from field 87 to 88 against
877cde8b, after 1,303,167 common starts. The +4 E build matches all
1,316,021 starts against 98487502 before tick 50,469,984. Both shifted
builds miss both photographed counter words throughout the sampling
interval. The narrower private comparison cannot justify a global
timing change. These controls are excluded from stock results.

For a downstream control, boot the [Workbench case](../README.md#workbench-13d)
with buffered DMA, polling and no input through marker 188. Record
98487502 twice, once with the hooks in `blocks.py` and once without.
Both CPU streams have SHA-256
`2d45cc72335387005dd005b7d14faaa9395ac1f28ed363727f32e20193b4a9f3`.
This short control has a separate digest from the 4,000-field gate.
Use `boot.first_words` and `boot.compare_read` on the first read.

- Stock counter timing first differs in field 87. The first DMA write
  time difference occurs at word 52. Of 7,358 writes, 549 differ in
  time and the data stream leads by one bit.
- At +4 E, all 7,358 write times, addresses and values match. The
  [STOP observer](../interrupts/README.md#stop-observation) resolves the
  apparent field 90 difference. Both dispatch STOP at $FC0F90 at tick
  51,583,224. Both sample 1,474 waits with INTREQ $1040 and two with
  $1060 starting at 51,606,824. Both enter $FC0D14 at 51,607,040.

Through marker 188 (tick 106,742,376 exclusive), the +4 E control
matches 2,162,312 instruction starts and 1,332,636 waits on all recorded
columns after the TODLO write correction. Stock timing still differs
in field 87. This probe cannot establish agreement for later blocks.

### TOD low-byte write

Before comparing on TODLO writes, the +4 E control had ten differences
in SR.Z at $FC46A6. All ticks and PCs agreed. The first appeared in
field 150 at tick 85,295,688 after 2,106,753 starts and 158,315 waits.
At tick 85,295,344 the CIA-A ICR read at $FC4688 returned $86 in
WinUAE and $82 in Rumiga. Bit 2 survived in the guest byte used by the
exclusive OR at $FC46A2 in WinUAE only. The guest had written zero to
TODLO at 48,897,984 with ALARM zero and the interrupt masked.

Omitting only the [WinUAE TODLO comparison](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/cia.cpp#L1831-L1839)
in an isolated reference reproduced the old +4 E control on all compared
columns. Conversely, latching the masked equality in the candidate
eliminated the ten differences against the unchanged reference.
Neither modified reference nor shifted timing counts as a stock pass.

A before/after comparison of the stock 4,000-field Workbench replay
changes only SR.Z in 2,790 recorded starts. Of these, 2,786 are at
$FC46A6 and four are in an interrupt handler. All dispatch times, PCs,
STOP samples, the 152-read DMA trace and the five RGB565 checkpoints
are unchanged between Rumiga builds. The first divergence against
WinUAE on the wire path remains in field 86.

The eight public `alarm*` cases use 600 NOPs before accessing CIA-A.
This places the writes after WinUAE enables CIA accuracy. Each program
reads ICR twice. The second read is always zero. Both WinUAE revisions
match the full Rumiga dispatch windows. FS-UAE sets the same alarm and
request bits but also reports a serial event on the first read.

| Program | Stimulus | Rumiga and WinUAE | FS-UAE |
| --- | --- | --- | --- |
| alarmzero | Write counter low zero at reset values | 04 | 0C |
| alarmmiss | Write counter low one | 00 | 08 |
| alarmbank | Write alarm low zero | 00 | 08 |
| alarmmatch | Set alarm seven, then counter low seven | 04 | 0C |
| alarmmid | Write counter middle zero | 00 | 08 |
| alarmhi | Write counter high zero | 00 | 08 |
| alarmenabled | Enable cause before equality | 84 | 8C |
| alarmlate | Enable cause after equality | 84 | 8C |

The first failing dispatch for `alarmzero` was tick 9,864 at $FC04C6.
For `alarmenabled` the 98487502 CIA strobe is at 9,824, IRQ at 9,904
and INTREQ at 9,912. For `alarmlate`, enabling the pending cause at
9,824 asserts IRQ immediately and INTREQ at 9,832. See
[`CIA_sync_interrupt`](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/cia.cpp#L802-L821).
The synchronizer retains simultaneous serial and TOD causes. Natural
counter increments keep their separate transfer and ripple model.

These are emulator measurements. Source inspection of
[vAmiga 329c1e9b](https://github.com/dirkwhoffmann/vAmiga/blob/329c1e9b20aef030cddd35dcfeca43e7135d6176/Core/Components/CIA/TOD.cpp#L116-L223)
shows a distinct model that checks transitions into equality on writes
to either bank. The todtim photographs do not distinguish these write
semantics. No physical 8520 was tested.
