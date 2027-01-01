# OCS bitplane DMA on the PAL A500

The [46 cold programs](../../roms/bitplanes.txt) run on a 68000 with
512 KiB Chip RAM and no expansion. Each row gives the case, a decimal
NOP count, hexadecimal setup words, a slash and the remaining words.
Insert the NOPs at the slash. The runner supplies SSP $4000, entry at
$FC0008 and a terminal BRA.S loop. The CPU releases overlay, fills
Chip RAM and programs the custom chips. Before Agnus decoded the
display registers the first DIWSTRT write produced `UnsupportedPort`.

## Reproduce

Use the [pinned Unix builder and PAL settings](../../references/README.md).
Set `REF` to its checkout and `ARCHIVE` to the
[verified FS-UAE 3.2.35 archive](../../../../specs/001-machine/verification.md).

```sh
cargo test --locked --test playfield --test bitplane_bus --test blitter_bus --test bitplanes
python3 -IB tools/conformance/references/bitplanes.py "$REF"
python3 -IB tools/conformance/references/bitplanes.py "$REF" --archive "$ARCHIVE"
```

The offline comparison expands [frozen WinUAE windows](windows.txt).
Each Python run records two fields twice per reference and program.
The CPU recordings from the same reference must remain byte-identical
with the extra taps enabled. Compare from reset through the first dispatch
of the terminal branch, including events on that tick. A mismatch fails
the command. Neither command can rewrite the fixture.

| Local binary | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| WinUAE with taps | `799ec9b58e9f6a41074401ca8680baa97dc3d55924876cb68c1eeda85ce5556b` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE with taps | `c7f3b9d20ae113386ecd370921bd8472e7888087b5ee40f75d60151eeb1b4038` |

## Observations

The [CPU encoding](../copper/README.md#observations) uses decimal ticks
in eighths of a CCK. Bus fields are hexadecimal. Taps in
[custom.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/custom.cpp)
capture `generate_bpl`, `bitplane_rga_ptmod`, the 16-bit RAM read and
`custom_wput_copper`. The D write comes from
[blitter.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/blitter.cpp).
All 154,644 CPU dispatches and 3,945 bus records match WinUAE in order.

| Record | Count | Fields after tick and record type |
| --- | ---: | --- |
| `select` | 1,306 | Plane number starting at one, final-word flag |
| `grant` | 1,306 | Plane, physical byte address, signed modulo as a word |
| `fetch` | 1,306 | Plane, physical byte address, RAM word |
| `move` | 11 | Copper register offset and data |
| `D` | 16 | Blitter destination address and data |

In `low`, Agnus selects plane 1 at 5968, samples $3000 at 5976 and
reads $1101 at 5984. In `four`, a pending Copper MOVE reaches INTREQ
at 6152 after 24 consecutive fetches. In `blit`, the D write at 5920
shares a tick with the first grant. The first display word occupies
the bus at 5928.

| Programs | Behavior under test |
| --- | --- |
| low, two, six, high, seven, limit, zero | Slot order, resolution, plane count and disabled combinations |
| classic, normal, highline, wide | $38 to $D0 fetches, dense Hires and CPU waits |
| early, hard, hardstop, late, reload, equal, round | Hard limits, stop sequencing and rearming |
| cold, hidden, vertical, ninth, field | Vertical window, ninth stop bit and blanking at field wrap |
| masked, wrapped, complete, interleave | Even addresses, physical pointer wrap, positive and negative modulos |
| off, enable, miss, disable, restart | DMA master and channel timing around start and in flight |
| cpu, locked, five, four, blit | Chip RAM contention with CPU, Copper and Blitter |
| repoint, change, mod, switch | Copper pointer, plane count, modulo and resolution updates |
| cut, startedge, stopedge, diwcut, midline | CPU and Copper changes to the fetch and display windows |

## FS-UAE disagreement

The dual run returns 1. All 46 CPU traces first differ at $FC0010.
FS-UAE dispatches at tick 136 with VERTB set. WinUAE and Rumiga
dispatch at 144 with INTREQ clear. For `low`, FS-UAE first reads $1101
at $3000 at tick 7800, exactly 227 CCK later. Only three of the six
words fit before the FS-UAE terminal branch.

The [FS-UAE taps](../../references/bitplanes.py) record the ordinary
word read and the optimized `long_fetch_16` path in `src/custom.cpp`.
Timestamps are the service times reported by FS-UAE. Batched reads can
share one time. The comparison retains all raw times and order. The
additional `values` diagnostic strips the timestamp only.

Five controls (`limit`, `off`, `hidden`, `miss`, `zero`) have empty read
streams on both sides. All 41 active timed streams differ. In 14 windows
FS-UAE performs no reads before the branch. In the other 27, the first
read is always 1,816 ticks later than in WinUAE and Rumiga.

* Six complete streams (`vertical`, `ninth`, `field`, `complete`,
  `interleave`, `wide`) agree on the plane, address and data for all
  329 reads, ignoring time.
* In 20 more cases the FS-UAE word stream ends after a matching prefix.
* In `restart`, the guest disables and re-enables DMA. WinUAE and Rumiga
  fetch plane 2 at $3100 at 5952, then $3102 at 7768. FS-UAE first
  fetches $3100 at 7768. Its next word is plane 1 at $3000. This case
  differs in the transfer sequence even after removing timestamps.

## Bounds

[Direct Agnus tests](../../../../crates/rumiga-agnus/tests/playfield.rs)
isolate DDF start and pointer sampling. Board tests cover
[restore after a grant](../../../../crates/rumiga-core/tests/bitplane_bus.rs)
and [DF0, playfield and priority Blitter traffic](../../../../crates/rumiga-core/tests/blitter_bus.rs).
The [CPU test](../../tests/bitplanes.rs) checks bounded observation without
heap traffic during execution. The diagnostic sink allocates its fixed
pin buffer at setup or explicit clone.

These measurements cover OCS fetches on short PAL lines. They do not
establish Denise output, sprites, nonstandard overlaps with refresh or
disk slots, interlace, ECS or AGA timing. No physical hardware, private
ROM or game was used.
