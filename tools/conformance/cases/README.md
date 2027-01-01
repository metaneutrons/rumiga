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
python3 -IB tools/conformance/references/test_cases.py
python3 -IB tools/conformance/references/boot.py --workbench
python3 -IB tools/conformance/references/boot.py --workbench --ref "$REF" --archive "$ARCHIVE"
```

The first invocation of `boot.py` discovers media. The second runs the
entire 4,000-field case. Omit `--archive` for WinUAE only. Append
`--buffered` to select the optional DD reader. The independent
`--polled-keyboard` switch selects the [byte polling control](sync/README.md#byte-polling-control).
A difference in CPU,
first DMA start, any first-block RAM address or write time, or video
returns nonzero. Allow 64 GiB free under `target/`
for the conservative recording budget. The FS-UAE video hook must leave
its complete CPU recording byte-identical.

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
Rumiga CPU starts before tick 2,273,513,672. These are native counts.
The recorders can differ in their treatment of STOP polling.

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
reader all five crops and both disk read counts stay identical to the
spindle run. The buffered CPU issues 12,380,826 starts. Changing the write protection
setting on the reference copies left their respective CPU and video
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
slot. The comparison uses the pre-increment address on each pointer
advance. It checks timing and addresses, not word contents.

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

The combined control records 12,377,760 CPU starts and 152 disk reads.
Field 1 is exact against both references. Fields 3,500, 3,550 and 3,560
each differ by 134 RGB565 samples against WinUAE and 80 against FS-UAE.
At field 4,000 the respective counts are 50 and 84. Differences are
confined to the free-memory digits, within x 296–317 and y 19–25
before doubling. The table above describes the default keyboard only.

### Initial bus accesses

The first unsupported CPU operations during bring-up were a write to
Kickstart at $F80000 and reads at $DC0000 and $D80000 while executing
from Chip RAM. The [board probes](sync/README.md#public-observations)
exercise these paths with synthetic instructions independent of the disk.
