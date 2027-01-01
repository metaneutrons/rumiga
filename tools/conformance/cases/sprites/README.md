# OCS sprites on the PAL A500

The [50 synthetic programs](../../roms/sprites.txt) use a 68000, OCS,
512 KiB Chip RAM and no expansion. Each line contains a name, decimal
NOP count, setup words, slash and remaining words. Insert the NOPs at
the slash. The runner supplies SSP $4000, entry at $FC0008 and BRA.S
to itself. Two MOVE.W instructions sample CLXDAT into D0 and D1.
Before the implementation, execution stopped at CLXCON with
`UnsupportedPort`. During development `after` exposed a border collision
at tick 98296 with D0=$8267 instead of $8001.

## Reproduce

Use the [pinned Unix builder](../../references/README.md) and
[FS-UAE archive](../../../../specs/001-machine/verification.md).
Set `REF` to the builder checkout and `ARCHIVE` to the FS-UAE 3.2.35
source tarball. No private inputs are needed.

```sh
cargo test --locked --test sprite_slots --test sprite_mixer --test sprites
python3 -IB tools/conformance/references/test_cases.py
python3 -IB tools/conformance/references/sprites.py "$REF"
python3 -IB tools/conformance/references/sprites.py "$REF" --archive "$ARCHIVE"
```

Keep the first terminal dispatch in the [CPU and bus window](windows.txt).
Expand the [CPU runs](../copper/README.md#observations) before comparison.
Bus rows use decimal ticks in eighths of a CCK, stage name, hexadecimal
custom register offset, physical byte address and data. Unused fields
are zero. Compare records in order, even at simultaneous ticks. The
offline [pixel fields](pixels.txt) use the [Denise run encoding and
projection](../denise/README.md). Video continues through the terminal
loop to the end of the first field. The live test compares both copies
of every row independently, checks repeatability and rejects changes to
the dispatch trace from the bus observers. It never rewrites fixtures.

| Local binary | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| WinUAE with sprite taps | `f389fe40c978b45107e136d88f387aeafb3d9dd3b4b06f0a022944dbbb726c05` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE with sprite and video taps | `61015b32ab35993dcf81a53f7e046d56be257a3b7a8483a76b8eb541736bc0a8` |

## Observations

| Programs | Behavior |
| --- | --- |
| single, spread, overlap, rear, odd, oddmask | All eight channels, transparent pixels, fixed order and odd-channel collision enables |
| attach, upper, evenctl | Odd CTL bit 7 joins a pair into a four-bit pixel, even CTL leaves the pair separate |
| left, right, cross, before, after, gate | Clipping, left-edge collision against zero and early display enable |
| reload, late, highline | A second header, vertical bit 8 and an inactive versus active playfield |
| hires, hirespf, early, fastfetch | Sprite width, bitplane competition and withdrawn grants |
| manual, manual0, disabled, nogate | CPU strobes, arming across lines, DMA enables and BPL1DAT gating |
| priority0 through priority4, dual1 through dual3, pf2 | BPLCON2 thresholds and front playfield selection |
| mismatch, bothmasked, mask6, noclx, latch | Plane comparisons before priority and sticky read-to-clear state |
| pair01, pair03, pair12, pair13, pair23, oddmask | Six distinct pair-to-pair collision bits |
| copper, jump, cpu, slots, blitter | COP1LC with and without COPJMP1, Chip RAM reads and active Blitter DMA |

WinUAE and Rumiga agree on 339,623 CPU dispatches, 100 CLXDAT values,
1,436 selections, 1,430 grants, 1,430 fetches and all 21,507,200
projected RGB565 pixels. In `single` the first POS selection is at
43768, its grant at 43776 and the $2C4A read from $2000 at 43784.
In `early` the $156 selection at 78352 never reaches the grant stage.
In `before` the two sprites end just before DIW opens. The field stays
black while D0 reports $8267. In `after` the overlap lies entirely to
the right of DIW and D0 reports $8001.

The inspected WinUAE paths are `generate_sprites`, `sprstartstop` and
`bitplane_rga_ptmod` in [custom.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/custom.cpp)
and `sprwrite`, `matchsprites2`, `do_hstrt_ecs`, `denise_sprite_colour`
and `denise_collide_sprites` in [drawing.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/drawing.cpp).
These are emulator comparisons. Physical timing, pathological same-cycle
register conflicts and ECS or AGA behavior remain unqualified.

## FS-UAE disagreement

The dual command exits with 1. No time shift or pixel alignment is applied.
All CPU streams first differ at $FC0010 after the CIA access. FS-UAE reports
tick 136 with INTREQ $20. WinUAE and Rumiga report tick 144 with INTREQ
zero. In `single` the first FS-UAE fetch occurs at 45600, one PAL line
later than 43784. All 47 nonempty candidate fetch streams differ in
timing. Register, address and data sequences agree in 46 of those 47.
In `cpu` the terminal dispatch precedes the first FS-UAE sprite fetch.
The longer `slots` window includes the reads on both sides.

With `collision_level=full` verified in the FS-UAE settings, both CLXDAT
reads agree in 20 programs. In `single` FS-UAE returns $81FF then $8000.
WinUAE and Rumiga return $8023 then $8001. FS-UAE `custom.cpp` runs
`do_sprite_collisions` and `do_playfield_collisions` at line completion.
With no planes enabled in CLXCON these paths set $01FE and $0001
respectively. The per-pixel latch can reassert between same-line reads.

48 fields agree. The two differing fields contain 232 unequal projected
pixels in total. Both first differ on VPOS 44, doubled row 36.

| Case | First x | FS-UAE | Rumiga and WinUAE | Unequal pixels |
| --- | ---: | --- | --- | ---: |
| gate | 70 | 0000 | 8EEA | 8 |
| copper | 114 | BFE6 | 9EFF | 224 |

`copper` only loads COP1LC and enables DMA. The otherwise identical
`jump` also strobes COPJMP1. All three implementations then display
the moved sprite and updated color at the same coordinates.
