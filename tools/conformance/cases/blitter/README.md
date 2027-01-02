# OCS Blitter on the PAL A500

The [39 cold programs](../../roms/blitter.txt) run on a 68000 with 512 KiB
Chip RAM, no expansion and no display DMA. Each row gives the program name
and original hexadecimal 68000 words. `*N` repeats NOP a decimal number
of times. The runner supplies SSP $4000, entry
at $FC0008 and a terminal BRA.S loop. The guest releases overlay, initializes
memory and writes the chip registers. Before the implementation the first
BLTCON write stopped the interpreter with `UnsupportedPort`.

## Reproduce

Use the [pinned Unix build and PAL settings](../../references/README.md).
Set `REF` to the reference builder checkout and `ARCHIVE` to the
[verified FS-UAE 3.2.35 tar.xz](../../../../specs/001-machine/verification.md).

```sh
cargo test --locked --test blits --test blitter_bus --test blitter
python3 -IB tools/conformance/references/blitter.py "$REF"
python3 -IB tools/conformance/references/blitter.py "$REF" --archive "$ARCHIVE"
```

The offline tests use [frozen WinUAE windows](windows.txt). Both Python
commands repeat the full two-field recording with additional probes.
Each pair of CPU recordings from the same reference must be byte-identical.
Compare from the first dispatch through the first terminal branch, including
events on that tick. A mismatch returns 1. The dual command currently
returns 1. Neither command can update the fixtures.

| Local binary | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| WinUAE 877cde8b with taps | `1d7968a1c125671a38004528071ab87dd21a8df3fc7f1598f274b46b37042801` |
| WinUAE 98487502 | `5425f51f6e69f65f2fab2207a39b4973445b9debda82f6ed4e7ab9b020046f9c` |
| WinUAE 98487502 with taps | `2ec7e869258803df839238d2bfdf3f3a53ec9738cc57a9c864737c107befd302` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE with taps | `a48b7e532d6de3e9c461f9bc7701098712b0e9971b9316335aea0476041fd0d8` |

## WinUAE observations

All 72,199 CPU dispatches matched, using the [same fields and run-length
encoding as Copper](../copper/README.md#observations). The other 649 records
also matched. Times are decimal in eighths of a CCK. Each transfer records
the channel, hexadecimal byte address and data word. The
[blitter.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/blitter.cpp)
taps cover 159 A, 16 B and 68 C reads plus 219 D writes. The
[custom.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/custom.cpp)
tap records 149 changes after `generate_dma_requests`. The `pins` word
combines DMACONR busy and zero with INTREQ bit 6. This is a passive
observation. It does not read DMACONR through the guest bus.

| Programs | Observable behavior |
| --- | --- |
| single, copy, zero, ones, data, overlap | Final write, constants, register source and overlapping buffers |
| shift, reverse, rows, bshift, onecolumn | First and last masks, cross-word shifts, reverse order and signed modulos |
| cookie, xor, blend, cdata | Minterms, ABC sources, direction and channel selection |
| fill, exclusive | Inclusive and exclusive fill, carry and row boundaries |
| bdata, test, checked, nochannel | B hold, disabled D and internal operations without memory transfers |
| tailshort, taillong | D-only blit across the final sprite slots in each PAL field length |
| busy, priority, wrap | CPU access to DMACONR, BLTPRI and refresh across a line boundary |
| disabled, enable, pause, ack | DMA gating, suspension of a channel and interrupt acknowledgement before restart |
| wait, ignore, skip | Copper writes BLTSIZE then executes WAIT or SKIP with different busy masks |
| line, slope, left, up, singledot, pattern | Two-word line mode, signed error, word crossing, direction, one dot per row and rotating texture |

In `single` the CPU writes BLTSIZE at 1072. Both busy and zero rise at
1080. The source arrives at 1104. Busy and zero clear at 1112, the
destination changes at 1128 and BLIT arrives at 1136. In `pattern` zero
clears at 1744 while the previous pixel still writes zero at 1752.
The line unit evaluates the next texture bit before committing D.

## Sprite DMA on the last line

These two ROMs set LOF through VPOSW and enable sprite 0 from line 310
to 314 with header $3640/$3A06. The final line of the field arrives
before its stop comparator. The CPU polls DMACONR twice during a
16-word D-only operation. Before the fix the short case read $6260
instead of $2260 at the first poll. At dispatch 563368, INTREQ was
$20 instead of $60. The two excess sprite fetches displaced D by 16 ticks.

| Case | Last line | Last DATA / DATB fetch | Busy clears | Final D | BLIT |
| --- | ---: | --- | ---: | ---: | ---: |
| tailshort | 311 | 561344 / 561360 | 563336 | 563352 | 563360 |
| taillong | 312 | 563160 / 563176 | 565160 | 565176 | 565184 |

For the fetch times, add `sprites.observe` to the WinUAE custom.cpp
probe, then retain only the blitter records for the frozen windows.
The [board test](../../../../crates/rumiga-core/tests/blitter_bus.rs)
also checks DMA on the preceding line, suppression after restoring a
pending blank and VERTB timing on the following line 0.

In [WinUAE custom.cpp](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/custom.cpp#L10481-L10487),
`check_vsyncs` arms blanking one line before rollover. `check_hsyncs`
makes it active one CCK later. `get_strobe_reg` and `process_dmal` sample
different stages. The horizontal strobe has already been selected when
sprite DMA becomes inhibited. Field wrap and the vertical interrupt
remain separate. No Blitter sequencer or CPU timing change is needed.

## FS-UAE disagreement

All 39 CPU windows first diverge before programming the blitter.
At $FC0010 FS-UAE dispatches at tick 136 with VERTB already set.
WinUAE and Rumiga dispatch at 144 with INTREQ clear. For `single` the
first write is at 1112 in FS-UAE and 1128 in WinUAE and Rumiga.

FS-UAE records the D writes in `src/blitter.cpp`. Four negative controls
(`test`, `checked`, `nochannel`, `disabled`) have no writes on either side.
All 35 active timed streams differ. Ignoring timestamps for diagnosis,
32 agree on every destination and data word. In `tailshort` and `taillong`
the first write is 16 ticks earlier in FS-UAE. All 16 addresses and values
agree in each case.

In `wait`, `ignore` and `skip` the FS-UAE detail trace shows two
Copper-initiated `do_blitter` calls at 1664 and 1760. Channel A already
read $3000 and $3002. The deferred restart enters `do_blitter2` at
1784 with A pointing to $3004. The second destination word at $4002
is therefore $BA98, while WinUAE and Rumiga write $53C4. The extra
`start` and `init` records show A's pointer and the Copper flag.
These records and the A reads are diagnostic only. The comparison retains the
original timestamps and all D writes.

## Bounds

[Direct Agnus tests](../../../../crates/rumiga-agnus/tests/blits.rs)
exercise all 256 minterms, the maximum size and a blocked final write.
[Board tests](../../../../crates/rumiga-core/tests/blitter_bus.rs)
combine disk DMA with BLTPRI and restore an outstanding write and IRQ.
The [interpreter test](../../tests/blitter.rs) also restores a waiting
Copper. The continuation runs without allocation. Explicitly copying
the interpreter state uses host allocation.

These observations cover the tested OCS operations. They do not establish
nonstandard line widths, simultaneous active pointer or control rewrites,
display contention, other Agnus revisions or physical hardware behavior.
No private ROM or game is used.
