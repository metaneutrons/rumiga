# PAL OCS Copper

The [22 programs](../../roms/copper.txt) run from cold reset on the A500
with 512 KiB Chip RAM, 68000, no expansion or display DMA. Each row gives
the name, number of trailing NOPs in decimal and original big-endian hex
words. The runner adds reset vectors and a final BRA.S loop. The guest
releases overlay, installs its list in RAM and programs the custom chips.
The old controlled requester failed at the first COP1LC write. No timing
or memory values from a reference enter the candidate.

## Reproduce

Use the [pinned Unix reference build and A500 settings](../../references/README.md)
and the [FS-UAE 3.2.35 release archive](../../../../specs/001-machine/verification.md).
Set `REF` to the builder checkout and `ARCHIVE` to the .tar.xz file.

```sh
cargo test --locked --test sequencer --test copper_bus --test copper --test reference
python3 -IB tools/conformance/references/copper.py "$REF"
python3 -IB tools/conformance/references/copper.py "$REF" --archive "$ARCHIVE"
```

The first command works offline. The other commands run each reference
twice for two fields, with and without the Copper taps. The complete CPU
recordings within a reference must be byte-identical. Compare from the
first dispatch through the first dispatch of the terminal branch, including
events on that tick. A difference returns 1. Only the dual run currently
returns 1. The runner checks the [frozen measurements](windows.txt)
against fresh WinUAE results and cannot rewrite them.

The local dual run produced these SHA-256 digests. The runner prints
the binary identities again for every build.

| Recorder | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| WinUAE with Copper taps | `d519363e305b508a9dd5048bb82e49a36726654a86c33f2a78d8d447ead1af9d` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE with Copper tap | `88071ed8db04a30378fc6efc2fa0682ab2bf17ccf5bee794db8eb275571ad465` |

## Observations

In the WinUAE 877cde8b run all 68,661 dispatches and 586 bus records
matched in order. Each CPU row stores the repeat count, initial tick,
`pc`, PC, SR, INTENA, INTREQ, D0, D1 and SP. Expand repeats by 16 ticks
and two bytes. Time is decimal in eighths of a CCK. Registers, addresses
and data are hexadecimal.

The [WinUAE custom.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/custom.cpp)
taps recorded 183 grants in `alloc_copper_cycle` and its dummy variant,
183 read addresses and 183 data words in `process_copper`, and 37 writes
in `custom_wput_copper`. A `move` combines the register offset in the
upper half with the data word in the lower half. See `generate_copper`,
`coppercomp`, `COPJMP` and `custom_wget_1` for the inspected logic.

| Programs | Observable behavior |
| --- | --- |
| busy, idle | Identical read-modify-write sequence with and without Copper DMA. The first operation takes 56 or 48 ticks. |
| move, wait, skip | Paula request writes, delayed fetch, taken and untaken SKIP. |
| mask, hmask | Vertical and horizontal masks, SKIP followed by WAIT. |
| wrap, late, high | Last odd slot, rollover read from address zero and transition from line 255 to 256. |
| chain, jump2, restart | Copper and CPU list changes, odd pointer masking, restart from a parked WAIT. |
| denied, danger, blocked | COPCON changes the lowest writable offset from $80 to $40. $3E still halts. |
| queued, resume | Jump while disabled and a Copper that clears its own DMA bit. |
| readjump, readram, readcopper | COPJMP read strobe and CPU bus latch after a custom write, RAM write or active list. |
| field | Automatic COP1LC reload on the first vertical wrap. |

In `wait` the dispatch at tick 2888 samples INTREQ before the MOVE to
$09C at the same tick. The next dispatch at 2904 reads $0010. A separate
ordered WinUAE log confirmed this sequence. In `wrap` the first word
arrives at 1808. The dummy read at 1824 overlaps the second word's
grant. The MOVE reaches Paula at 1832. In `field` the old pointer is
read at 564808, followed by the first list word at 564824 and the
repeated MOVE at 564840.

## Reference disagreement

FS-UAE 3.2.35 first differs in all 22 programs at the second dispatch,
before list setup. PC $FC0010 arrives at tick 136 with INTREQ $0020.
WinUAE and Rumiga reach it at 144 with INTREQ clear. For `move` the
first INTREQ write occurs at 880 versus 992. For `wait` it occurs at
4704 versus 2888, one PAL line apart. No phase correction is applied.

The FS-UAE tap records calls to `custom_wput_copper` in `src/custom.cpp`.
Its `update_copper` handles COPJMP internally and can defer writes.
This tap cannot establish grant or read times. The three negative
controls `idle`, `denied` and `blocked` produce no writes in either
stream. All 19 other timed write streams differ. Ignoring timestamps
for diagnosis, only `queued`, `high` and `restart` have the same register
and value sequence among these 19. The other 16 streams differ in
content or length within the observation window. Hook placement and
the terminal branch cutoff limit what those differences establish.

## Scope

[Direct Agnus tests](../../../../crates/rumiga-agnus/tests/sequencer.rs)
drive the busy input and check wrapping at the 512 KiB boundary.
The [board test](../../../../crates/rumiga-core/tests/copper_bus.rs)
restores an in-flight MOVE with concurrent disk DMA and checks IPL.
These are model tests. [Blitter programs](../blitter/README.md) also
exercise WAIT and SKIP with an active blitter. COLOR00 is observed at
the bus only. Palette visibility, bitplane and sprite
contention, simultaneous pointer writes during automatic restart and
general open-bus behavior remain unverified. No physical hardware or
private workload was run.
