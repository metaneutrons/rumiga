# Cold cases

[matrix.toml](matrix.toml) freezes the five development runs, required streams
and the SHA-256 of every input. [holdouts.toml](holdouts.toml) adds two
unseen boot workloads without scripted input. They use distinct boot disks
from AmigaOS 3.1.4. The goal is to compare execution, including a possible
ROM version refusal. Reaching a desktop is not assumed. Only verify the
input identities during development. Open the full reserve runs at the
qualification gate. Retire a used holdout before debugging it.

Use the [reference policy](../../../specs/001-machine/verification.md) for
the board profiles and verdicts. Checkpoints are completed PAL fields.
Start each reference cold with the first disk in DF0. Record the marker
before applying any DF0 edge, then the input at that field. Disk 0 means
eject. Input recordings in [inputs](inputs/) come from our GPL-3.0-only
input fixtures. The first field following an action
at N is N+1. The last checkpoint is the inclusive recording limit.

Set `RUMIGA_MEDIA_<KEY>` to each private file, using the uppercase keys
in the two manifests. Set `REF` as in the [builder guide](../references/README.md).
The FS-UAE command builds from the verified release archive. Discovery
prints SKIP for missing inputs. Selecting a case requires all of its media.

```sh
python3 -IB tools/conformance/references/cold.py
python3 -IB tools/conformance/references/cold.py expanded --engine win --ref "$REF" --prefix 2
python3 -IB tools/conformance/references/cold.py stardust --engine fs --ref "$REF" --archive "$ARCHIVE" --prefix 2
```

Omit `--prefix` for the full recording. Reserve runs require `--qualification`
and reject prefixes. The expanded WinUAE profile recompiles the observer
with a 512 KiB slow RAM assertion. All other checks remain active.
The recorder verifies native field markers and reports SHA-256 and dispatch
counts. Add `--keep` to preserve a private CPU recording under `target/private`.
A full recording can exceed 30 GiB. CPU recordings are MEASURED only.
Bus, IRQ, memory, pixel and active audio comparisons remain mandatory at
qualification. A prefix cannot establish a full workload verdict.

## Workbench 1.3D

Use the stock PAL A500 (68000, OCS, 512 KiB Chip RAM, no expansion or
clock). Set `RUMIGA_MEDIA_A500` to Kickstart 34.005, `RUMIGA_MEDIA_WB13`
to the German Workbench DD image and `ARCHIVE` to the FS-UAE 3.2.35
source tarball. The runner checks identities before mounting anything.

```sh
cargo test --locked --test df0 --test inputs --test ports --test fences --test denise
cargo test --locked --example boot
python3 -IB tools/conformance/references/test_cases.py
python3 -IB tools/conformance/references/boot.py --workbench
python3 -IB tools/conformance/references/boot.py --workbench --ref "$REF" --archive "$ARCHIVE"
```

The first invocation of `boot.py` discovers media. The second runs the
entire 4,000-field case. Omit `--archive` for WinUAE only. Append
`--buffered` to select the optional DD reader. The independent
`--polled-keyboard` switch selects the [byte polling control](sync/README.md#byte-polling-control).
A difference in CPU, any DMA start, block length, RAM address, data word,
write time or video returns nonzero. The comparison pairs reads in order.
Each `DISK_start` opens a block. DSKLEN alone cannot delimit the records
because the last word can be dropped on an empty FIFO. Allow 64 GiB free under `target/`
for the conservative recording budget. The FS-UAE video hook must leave
its complete CPU recording byte-identical. The WinUAE disk observer must
match the uninstrumented CPU digest for its own revision (877cde8b or
98487502). See [the pinned dispatches](../references/blocks.py).

CPU and DMA share the exclusive field-marker tick. Completing the last
instruction or video crop can extend the simulation beyond that tick.
At marker 850 (483,028,472), recording the tail added two spurious
comparisons at 483,028,568 and 483,028,584 during the thirtieth read.
Keep the partial block and compare every write before the cutoff.

The host encodes 160 tracks of eleven 512-byte sectors into a disposable
writable surface, following WinUAE 877cde8b `disk.cpp decode_amigados`.
It uses the [DF0 insertion phase](../src/df0.rs) for seed 34952.
The original file is never written. Before replay, verify the selected
drive pins with the [public status probe](../roms/df0-status.hex) on each
reference. An effective /WPRO high was observed even with
`floppy0wp=true` in the old settings. The runner now explicitly requests
writable DF0 in WinUAE and uses FS-UAE's default temporary copy.

Each action in the [mouse recording](inputs/workbench13.input)
takes effect at the corresponding Agnus wrap. Eight movements begin at
3,500. Button transitions at 3,550, 3,553, 3,557 and 3,560 double-click DF0.
Compare every RGB565 sample in the five 752 × 572 checkpoints, including
both copies of each progressive line. The first active crop extends
40 Hires samples beyond the marker. Finish it without extending the
CPU interval or shifting the next crop.

### Observations

Rumiga issues 133 disk reads by field 3,500 and 152 by field 4,000.
The desktop responds to the double-click with an open Workbench1.3D
window containing seven icons. The stock run records 12,371,156
Rumiga CPU starts and 103,135,272 [STOP polls](interrupts/README.md#stop-observation)
before tick 2,273,513,672. The wire run first diverges at field 86,
after 1,283,667 matching starts, before either CPU reaches STOP.

| Completed field | Different RGB565 samples vs WinUAE | vs FS-UAE |
| --- | ---: | ---: |
| 1 | 0 | 0 |
| 3,500 | 0 | 86 |
| 3,550 | 0 | 86 |
| 3,560 | 0 | 86 |
| 4,000 | 0 | 106 |

All differences are in the free-memory digits (x 296–317, y 19–25
before line doubling). At field 4,000 WinUAE and Rumiga report 350,720
bytes free and FS-UAE reports 350,696. With the optional buffered DD
reader the read counts stay the same. With both keyboard settings,
the buffered captures differ from WinUAE by 134 samples at each of
the first three desktop checkpoints and 50 at the last one. They differ
from FS-UAE by 80 and 84 respectively. The changed samples are confined
to the same digits. The buffered CPU with wire keyboard issues 12,359,827
starts. Changing the write protection setting on the reference copies
left their respective CPU and video
recordings byte-identical. No pixels are masked in the verdict.

### Execution limits

Both CPU comparisons diverge at the [empty-drive observations](sync/README.md#private-cold-start).
WinUAE agrees for 1,283,667 dispatches before the keyboard interrupt
in field 86. FS-UAE already reports VERTB at tick 80. No offset is applied.

### First read

WinUAE 877cde8b `disk.cpp reset_drive` clears the disk-change latch.
Before the guest drives the select lines, the two boards differ.
WinUAE initializes selection from the cleared PRB latch in
`cia.cpp CIA_reset`. Rumiga resolves input lines high until DDRB enables
outputs. A PRA read at 47,609,384 returns $EE in WinUAE and $FE in
Rumiga. This separate /TK0 discrepancy remains open.

At tick 82,575,424 the selected drive returns $EC on CIA-A PRA. Both
/CHNG and /WPRO are high. With a pending change, the guest instead
pulses STEP ($F4 then $F5 on CIA-B PRB) and runs a timer before retrying.
The keyboard interrupt precedes this decision, but the select and read
ticks are identical in both runs.

| Rumiga at reset | CIA-A PRA | First DMA start tick |
| --- | --- | ---: |
| Pending change, protected | $E0 | 97,735,600 |
| Pending change, writable | $E8 (inferred from pins) | 97,735,600 |
| No change, protected | $E4 | 97,758,040 |
| No change, writable | $EC | 97,757,880 |

WinUAE and Rumiga write $9CBE at ticks 97,757,832 and 97,757,880.
The stock check compares the start of this 7,358-word read from track
zero at $6B14 in field 172. For the reference, log `DSKLEN` and
`DISK_start` in `disk.cpp`, then the accepted `dmal_emu_disk` transfers
in `custom.cpp`. The extra hooks left the 188-field CPU trace unchanged
(SHA-256 `0010520ef716fc4140e1d9578e5e283e43de7c02a23518d9e1b96174fac3745a`).

Completion remains different. The first 15 RAM write times and addresses
agree. Word 16 at $6B32 arrives at 97,773,232 in Rumiga and 97,773,248
in WinUAE. Rumiga's spindle model writes 7,357 words and finishes at
104,349,808. WinUAE writes 7,358 and finishes at 104,350,816. At the
DMAL sample at 97,773,176 WinUAE has two words queued. The spindle
reader already queued a third at 97,773,168. This gives it an earlier
slot. Compare timing and pre-increment addresses separately from the
data words. The Rumiga observer captures the FIFO head at grant and
records the word at retirement. The WinUAE observer takes the bus latch
after the accepted transfer. The 188-field CPU digest above is unchanged.
The spindle run differs on 6,802 of 7,357 paired values and lacks the
final transfer.

The [buffered reader](disk/README.md#receive-phase) agrees with WinUAE
on the start cell (96492), word 16, transfer count and last write.
After correcting receive phase, 549 of 7,358 write times differ, down
from 1,455. Word 56 at $6B82 is the first difference, tick 97,809,568
versus 97,809,552 in WinUAE. The spindle remains the default.

For an independent timing check, take the first service at 97,758,624
and add 1,816 ticks per line. At each service `s`, the cumulative word
count is `min(7358, (phase + (s - 97757880 - 8) // 56) // 16)`. Place
new words in successive slots 16 ticks apart ending at `s + 112`.
This reproduces every observed write in each trace with its own initial
bit count, seven for WinUAE and six for the buffered reader. No phase
or grant data enter the candidate.

The one-bit difference already exists before the motor starts.
After the keyboard divergence, four ADKCON strobes split idle lines.
For a strobe at horizontal CCK `h`, the two intervals receive
`h // 7 + (227 - h) // 7` bits. WinUAE positions 202, 156, 111, 71 give
126 bits. Rumiga positions 19, 201, 156, 111 give 125. Motor start and
two selected STEP edges then contribute the same 3, 5 and 3 transient
bits in both runs. These are digital reference observations only.

### Isolating keyboard timing

With `--buffered --polled-keyboard`, the earlier keyboard IRQ matches
WinUAE but the first CPU difference moves to CIA-A TOD. The four ADKCON
writes now land at ticks 49,981,784, 50,001,432, 50,021,072 and 50,040,728.
The corresponding positions 39, 225, 183 and 143 give 127 idle bits.
The same calculation above reproduces all 7,358 writes with phase eight.
There are still 549 timing differences. The first is now word 52 at
$6B7A, tick 97,805,920 against 97,805,936. Matching the keyboard alone
does not recover the reference disk phase.

The combined control records 12,395,189 CPU starts and 152 disk reads.
Both keyboard settings differ from WinUAE on all 7,358 first-block words at their
original boundaries. Removing the first bit of the candidate stream
(polled) or the reference stream (wire) leaves 117,727 matching bits
against the opposite prefix. This is diagnostic only. Both verdicts
remain different.

### Separating shift phase from track position

The first word already differs ($5555 in WinUAE and $AAAA with the
polled keyboard). Of the 549 earlier writes in that run, 323 move by
16 ticks, 97 by 1,784 and 129 by 1,800. The phase calculation above
reproduces all three groups. The [driven board test](../../../crates/rumiga-core/tests/disk.rs)
`idle_service_changes_the_receive_phase_before_motor_start` reduces
this to one idle ADKCON write at HP 3 or 4, with fixed drive, motor and
DMA inputs. At tick 50,856 Paula has three or two words queued. Agnus
commits word 52 at 50,936 or 50,952. No grants or data are injected.

A separate [buffered image effect](disk/README.md#index-gap) affects
the data without changing that schedule. In an isolated sensitivity
run, increase only `2 * GROUP` to `3 * GROUP` in `Tod::pulse` and use
`--buffered --polled-keyboard`. This changes the counter delay by four
E periods. It leaves the first CPU difference against 877cde8b in
field 87, but moves the four ADKCON writes to HP 59, 18, 201 and 156.
These also produce 126 idle bits, hence the same phase seven as WinUAE.
All 7,358 times and addresses agree. Before modeling the gap, 3,353
values still differed, starting at word 656. With the gap all 7,358
values agree in this control. The control is excluded from normal
verdicts. The [CIA evidence](sync/README.md#tod-polling-and-alarm-audit)
does not justify changing the board's TOD timing.

### All 152 reads

The stock runner records WinUAE `DISK_start` and the bus latch after
`dmal_emu_disk`, and FS-UAE 3.2.35 `DISK_start` and `chipmem_wput_indirect`
in the disk DMA path. The full CPU recordings with the observers match
their uninstrumented counterparts. The two references retire 1,118,358
and 1,118,416 writes respectively. Both agree with Rumiga on track,
programmed length and destination at all 152 starts. No complete block
matches either reference with the buffered reader and normal TOD timing.

Retesting the previous core (`2ab8817`) with the same observer and the
wire keyboard makes the regression visible. With the buffered reader,
matching WinUAE start ticks fall from 22 to 16. Of the paired writes,
988,849 previously differed in time and 935,473 in value. Now 1,020,557
differ in time and 961,951 in value. Paired destination addresses still
match. There were 1,118,320 pairs before and 1,118,319 after. This is
an end-to-end comparison after the keyboard divergence, independent of
the controlled cases below. The default spindle remains unchanged.

The [successive read probes](disk/README.md#successive-reads) isolate two
errors independently of the phase difference at the first start.

- WinUAE services the receiver at tick 104,350,288 before the final
  RAM write at 104,350,816. The next motor and STEP transients now
  contribute 4, 4 and 6 bits. Block 2 starts at 150,774,600 on cell 28768.
  With the wire keyboard its first timing difference is word 58, 16 ticks
  late. With polling it is word 54, 16 ticks early. Both still have
  549 differences in write time.
- In the isolated three-group TOD control above, block 4 starts at 190,131,280.
  The two DSKLEN writes straddle the line boundary at positions 222 and 1.
  Starting before the five-CCK tail preserves cell 18723 and phase seven.
  Before the IPL fix, the first 25 blocks in this control matched WinUAE in full.

In that earlier run, the first timing difference in block 26 was word 2
at tick 433,039,536 versus 433,039,520. The first data difference is
word 46. Earlier STEP writes are already delayed. At 431,452,256
and 431,782,768 the head and fractional position agree, but WinUAE
samples a selected drive while Rumiga sees it deselected. With 48
ticks carried into a 1,816-tick line the selected receiver clocks
33 bits and the idle receiver 32. This accounts for phase six versus
eight on the same cell 99912. All five WinUAE video checkpoints match
in this control despite the disk differences. It is not a passing run.

### Distinguishing interrupt delivery from drive selection

Repeat the 4,000-field Workbench replay above with WinUAE
`984875027c38d332261809b58fafce53306f1a61` and FS-UAE 3.2.35. For the
isolated comparison only, apply the [+4 E counter control](sync/README.md#counter-deadline-sensitivity)
and use `--buffered --polled-keyboard`. Delay the count by one group and
shorten the subsequent alarm delay by the same amount. This control misses
both photographed counter values and is excluded from normal verdicts.

1. Before the [IPL hold](interrupts/README.md#interrupt-during-movem), the
   first CPU mismatch followed 2,321,745 starts and 5,812,161 STOP polls
   in field 329 between reads 3 and 4. After MOVEM.L at $FEAABC, WinUAE
   dispatched RTS at $FEAAC0 at 186,888,072. Rumiga reached the interrupt
   handler at $FC0D14 at 186,888,256 instead. The fix restored the PRB
   write at 431,451,624 and STEP at 431,452,584, both previously 720 ticks
   late. Through marker 850 all 217,698 writes agree, including 4,328 in
   the open read. The first 41 complete reads match over the longer replay.
2. On read 42 the first word was $5555 instead of $AAAA. The first timing
   error was word 39, 16 ticks late. At 614,864,624 both runs wrote $71 to
   CIA-B PRB. WinUAE sampled DF0 selected at line service, Rumiga deselected.
   Both advanced from cell 2494 with 32 ticks carried to cell 2527 with
   zero carry. Only the selected receiver saw all 33 bits. See the
   [synthetic control](disk/README.md#drive-selection-on-a-service-edge).
3. After both changes the first 80 reads (588,607 writes) agree. Read 81
   starts at 1,135,244,040 on track 65 in field 1997. The first write
   to $6B14 at 1,135,244,984 is $4A92 in WinUAE and $A549 in Rumiga.
   Word 20 retires 16 ticks early. Across 152 reads the control has 87
   matching WinUAE start ticks and no paired destination differences.

With the standard wire keyboard, spindle and TOD, all 152 starts agree
with both references on track, programmed length and destination. No
complete block matches. Read 1 retires 7,357 words against WinUAE's
7,358, with $AAAA instead of $5555 at word 1. FS-UAE starts at 97,724,208
instead of 97,757,880. The first CPU difference against WinUAE is still
in field 86 after 1,283,667 starts. FS-UAE first differs on VERTB at tick
80 and on dispatch time in field 16. These are CPU and DMA comparisons
only. The video results above belong to their original runs.

### Sprite contention before marker 503

In the same isolated control, CPU agreement previously ended after
2,757,751 starts and 10,647,785 STOP polls. At 285,953,800 BTST at $FC5A70
read $23 from DMACONR in WinUAE and $63 in Rumiga. The first register
mismatch was SR at $FC5A78 at 285,953,824.

The [last-line probes](blitter/README.md#sprite-dma-on-the-last-line)
isolate an earlier cause. Sprite 0 spans lines 298 to 314. After 358
matching sprite fetches Rumiga fetched $4F8C and $4F8E at 285,220,864
and 285,220,880 on line 312. The same extra fetches one field later,
at 285,789,272 and 285,789,288, competed with a D-only blit. Marker 503
itself is at 285,790,896. Suppressing these requests puts the write to
$12A00 back at 285,789,280 and clears busy at 285,953,792, eight ticks
before the poll.

To check the bus streams, combine the `sprites.observe` and `blitter.observe`
hooks in the WinUAE build above and compare sprite fetches and A/B/C/D
transfers in order through marker 504 (286,359,304). The hooked CPU stream
matches the full replay prefix with SHA-256
`33e0ef4eab10c8a3577e7e49a7737560e16ecdd338ee228e4c5b62fb7e5e8802`.
All 502 sprite fetches and 193,290 blitter transfers agree, including
105,082 destination writes.

Before the STOP correction, the next CPU mismatch in this control
followed 3,401,113 starts and 14,990,818 STOP polls. In field 685 both
dispatched STOP at $FC0F90 at 389,256,232. WinUAE recorded a wait at
389,256,248 and dispatched $FC0CE2 at 389,256,440. Rumiga dispatched
that handler at 389,256,424.

Both runs complete 4,000 fields and 152 disk reads after the blanking
change. The standard configuration still diverges in field 86 against
WinUAE and matches no complete reads. Only the isolated control matches
the first 80 reads. Neither run matches a complete read against FS-UAE.
In both runs all five RGB565 windows match WinUAE exactly. Against FS-UAE
field 1 matches, fields 3500, 3550 and 3560 differ by 86 samples each
(first at x=305, y=38), and field 4000 by 106 (first at x=296, y=38).
These are checkpoint comparisons, not a continuous video comparison.

### STOP entry in field 685

The same control with 98487502 shows CIA-A timer B reaching terminal
count at 389,256,184 and asserting IRQ at 389,256,224. Paula sets PORTS
and presents IPL 2 at 389,256,232, coincident with STOP. Both sides
agree on these source edges. For the WinUAE observation, apply the
`interrupts.observe` hooks to ticks 389,255,600 through 389,256,549 and
record mask, IPL pins and stopped state at dispatch. With no input
before field 3500 the 686-marker trace matches the full CPU prefix
(SHA-256 `9c83931c23840864ec0ef68d9f270e2c965235482cc8d5e8d49d5c03318bda32`).

With the [entry correction](interrupts/README.md#stop-entry) the wait at
389,256,248 and handler at 389,256,440 agree. The first difference is
now in field 1343 after 5,002,843 starts and 33,046,105 waits. Both
dispatch MOVEM.L at $FC8436 at 763,253,648. WinUAE enters $FC0D14 at
763,254,224. Rumiga proceeds to $FC843A at 763,254,040. The 4,000-field
disk and RGB565 results above are unchanged in both configurations.
The STOP correction does not resolve the first data difference on read 81.

To isolate the standard keyboard, retain the spindle model and truncate
the Workbench input before the first mouse event. Compare against the
same WinUAE stream before tick 50,469,984. With the serial wire, both
normal and +4 E TOD diverge after 1,283,667 starts in field 86. With
`--polled-keyboard` alone the first register difference moves to field
87 after 1,293,701 starts. Only combining polling with +4 E matches all
1,316,021 starts. See the [serial edge measurements](sync/README.md#byte-polling-control).
The reference's default byte delivery does not measure a physical
keyboard's clock.

### Initial bus accesses

The first unsupported CPU operations during bring-up were a write to
Kickstart at $F80000 and reads at $DC0000 and $D80000 while executing
from Chip RAM. The [board probes](sync/README.md#public-observations)
exercise these paths with synthetic instructions independent of the disk.
