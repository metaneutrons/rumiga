# OCS Denise on the PAL A500

The [44 synthetic ROMs](../../roms/denise.txt) run from reset with a
68000, OCS, 512 KiB Chip RAM and no expansion. Each row gives the name,
decimal NOP count, setup words, slash and remaining words. Insert the
NOPs at the slash. The runner supplies SSP $4000, entry at $FC0008 and
a final BRA.S loop. The guest initializes its own palette, Chip RAM and
Copper lists. The first COLOR00 write originally stopped the interpreter
with `UnsupportedPort`.

## Reproduce

Use the [pinned Unix builder and PAL settings](../../references/README.md).
Set `REF` to its checkout and `ARCHIVE` to the
[verified FS-UAE 3.2.35 archive](../../../../specs/001-machine/verification.md).

```sh
cargo test --locked --test shifters --test video --test denise
python3 -IB tools/conformance/references/test_cases.py
python3 -IB tools/conformance/references/denise.py "$REF"
python3 -IB tools/conformance/references/denise.py "$REF" --archive "$ARCHIVE"
```

The offline tests expand [WinUAE measurements](windows.txt). A name starts
a field. Each subsequent row begins with a decimal number of identical
scanlines, followed by runs of decimal length and hexadecimal RGB565.
The first capture checked that both copies of each scanline were identical.
The live comparison checks both rows independently. It fails on differences
and never rewrites measurements. The dual command currently exits with 1.

Each live reference records the first field twice. WinUAE runs with
synchronous Denise. FS-UAE is built from the release source using only
observers. Check that the CPU recording stays byte-identical after
installing the video tap before framewait. Reject interlace, missing
or additional samples, and unstable pixel streams.

| Local binary | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| FS-UAE 3.2.35 with CPU and field taps | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE with additional video tap | `530bb843db7d5134cccde64f15cf2cf23ac11cc33aa5b5b67e78be156e264015` |

## Pixel coordinates

The [board](../../../../crates/rumiga-core/src/fabric.rs) emits a 12-bit
RGB value every two ticks. The [host adapter](../../src/denise.rs) samples
from dot 184 on PAL lines 26 through 311. Dot zero on line one starts at
tick 32. For zero-based x and doubled row y, the sample ends at
`32 + (25 + floor(y/2)) * 1816 + 2 * (184 + x + 1)`. Preserve samples
beyond the end of the horizontal counter. The crop spans that wrap.
No samples before tick 45802 enter this projection.

Expand each nibble by multiplying by 17, keep the top five red and blue
bits and six green bits, then repeat each row once. Compare all 752 × 572
pixels including the borders. No CRT filter, alignment search, tolerance
or reference-specific offset is used.

## Coverage

| Programs | Observations |
| --- | --- |
| low, two, four, five, hires, hi, stride | Plane order, resolution, source words and pointer progression |
| fine, max, early, wrap, split, himask, hiwrap | BPLCON1 phase, nibble independence, mask and word boundaries |
| scrollmove, shiftlate | Copper changes to scroll during active fetches |
| border, clip, full, wide, right, edge, last, viewport | DIW edges, overscan, field end and residual data across lines |
| color31, ehb, half, ham | Palette mask, extra half-bright and HAM6 component holds |
| dual0, dual64, dualscroll, priority | Playfield transparency, overlap, relative scroll and priority changes |
| copper, bands, rainbow, cpu, cpuplay | Palette lookup at the output dot inside and outside the playfield |
| manual, pair, cpuword | Direct BPLxDAT strobes and subsequent BPL1DAT loads |
| zero, masked, drop, pause | Plane count at transfer, pipeline drain and restart |

WinUAE and Rumiga agree on all 18,926,336 projected pixels. In `low` the
first word reaches BPL1DAT at tick 78624. The first red dot ends at
78638 on line 44, x=74. In `drop` the old group drains before plane 2
disappears at x=298. In `priority` the BPLCON2 change reaches the mixer
four Hires dots after the Copper write. See the inspected
[WinUAE drawing.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/drawing.cpp)
functions `expand_drga_early`, `expand_drga`, `bpldat_docopy`,
`checkhorizontal1_ecs` and `hstart_new`.

## FS-UAE disagreement

38 fields match. Six differ at 3,304 projected pixels in total.
Coordinates use the same zero-based crop. The two values are RGB565.

| Case | First VPOS | x | FS-UAE | Rumiga and WinUAE | Unequal pixels |
| --- | ---: | ---: | --- | --- | ---: |
| edge | 44 | 0 | F800 | 0000 | 1,020 |
| cpu | 26 | 508 | ADD9 | 3186 | 1,672 |
| cpuplay | 44 | 74 | 001F | F800 | 444 |
| pair | 45 | 234 | 07E0 | 0000 | 96 |
| cpuword | 43 | 138 | F800 | 0000 | 64 |
| priority | 44 | 272 | DBB1 | 001F | 8 |

In `edge` FS-UAE displays the first six dots as foreground. In `pair`
the second manually triggered word group starts 32 dots earlier. In
`priority` the visible change occurs at x=272 instead of 276. For
`cpuword` the same pattern appears one scanline earlier. In `cpu`
the first palette change is at x=508 on line 26 versus x=512 on line 27.
In `cpuplay` FS-UAE already shows blue at the left edge, where WinUAE
and Rumiga show red until x=256 and green until x=296. The
[CPU and DMA observations](../bitplanes/README.md#fs-uae-disagreement)
also differ between the references. Pixel positions alone cannot isolate
a fault in either implementation.

[Chip tests](../../../../crates/rumiga-denise/tests/shifters.rs) exercise
individual strobes. The [board test](../../../../crates/rumiga-core/tests/video.rs)
restores a partially shifted word between dots. The [interpreter test](../../tests/denise.rs)
checks continuous timestamps from reset and no heap traffic in the running
sink. The measured scope excludes sprite mixing, collisions, sync levels,
analog output, interlace, ECS and AGA. No commercial ROM, game or real
hardware was used.
