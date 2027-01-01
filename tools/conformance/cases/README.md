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
entire 4,000-field case. Omit `--archive` for WinUAE only. A difference
in either CPU or video returns nonzero. Allow 64 GiB free under `target/`
for the conservative recording budget. The FS-UAE video hook must leave
its complete CPU recording byte-identical.

The host encodes 160 tracks of eleven 512-byte sectors into a protected
surface, following WinUAE 877cde8b `disk.cpp decode_amigados`.
It uses the [DF0 insertion phase](../src/df0.rs) for seed 34952.
Both UAE runs request `floppy0wp=true`. Check WinUAE's settings and
FS-UAE's emitted `debug.uae`. The original file is never written. Each action in the [mouse recording](inputs/workbench13.input)
takes effect at the corresponding Agnus wrap. Eight movements begin at
3,500. Button transitions at 3,550, 3,553, 3,557 and 3,560 double-click DF0.
Compare every RGB565 sample in the five 752 × 572 checkpoints, including
both copies of each progressive line. The first active crop extends
40 Hires samples beyond the marker. Finish it without extending the
CPU interval or shifting the next crop.

### Observations

Rumiga issues 133 disk reads by field 3,500 and 151 by field 4,000.
The desktop responds to the double-click with an open Workbench1.3D
window containing seven icons. The protected run records 12,238,200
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
bytes free and FS-UAE reports 350,696. Repeating FS-UAE with explicit
write protection produced byte-identical CPU and video recordings to
its default run. In a separate Rumiga control, a writable surface
changed disk timings from the sixth transfer onward and changed the
displayed memory count. No pixels are masked in the verdict.

### Execution limits

Both CPU comparisons diverge at the [empty-drive observations](sync/README.md#private-cold-start).
WinUAE agrees for 1,283,667 dispatches before the keyboard interrupt
in field 86. FS-UAE already reports VERTB at tick 80. The first 7,358-word
read starts at tick 97,735,600 in Rumiga and 97,757,880 in a separate
WinUAE disk trace. This difference follows the keyboard divergence.
Its cause has not been isolated. No offset is applied.

The first unsupported CPU operations during bring-up were a write to
Kickstart at $F80000 and reads at $DC0000 and $D80000 while executing
from Chip RAM. The [board probes](sync/README.md#public-observations)
exercise these paths with synthetic instructions independent of the disk.
