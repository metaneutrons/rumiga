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
