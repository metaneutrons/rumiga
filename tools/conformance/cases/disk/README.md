# DF0 on the PAL A500

These ten public ROMs isolate the internal DD drive, CIA lines, Paula
serial port and Agnus DMA. The host supplies a blank disk and cold reset.
The candidate runs the 68000 interpreter, with no supplied bus grants,
memory patches, IPL, shifter phase correction or timing adjustment.

## Run

```sh
cargo test --locked --test drive --test dmal --test serial --test disk --test df0
python3 -IB tools/conformance/references/disk.py "$REF" --archive "$ARCHIVE"
```

Use the [pinned Ninja build](../../references/README.md) and the
[verified FS-UAE 3.2.35 tar.xz](../../../../specs/001-machine/verification.md).
Omit `--archive` to compare only with WinUAE. The second command reports
each first difference and returns 1 for any discrepancy. It verifies the
frozen WinUAE observations before comparing them. The offline Rust tests
assert the qualified windows and individual invariants. They do not turn
the unresolved windows into exact matches.

The Python runner builds the Rust observer with Cargo, generates each
reference input, runs the normal CPU recorder and repeats with disk taps.
The two CPU recordings within each reference must be byte-identical.
WinUAE instrumented units are linked in a temporary directory. FS-UAE is
built from the release source, adding only recording hooks. Both runners
use temporary disk copies. The mounted status is measured via CIA-A.
The observed write-protect pin was high on both inserted copies even
though the WinUAE runner requests `floppy0wp=true`.

Local binary identities for the dual-reference run on macOS with Apple
Clang 21.0.0, Python 3.15.3 and Rust 1.101.0 follow. The scripts also
print the actual digests on each rebuild.

| CPU recorder | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| WinUAE plus disk hooks | `bc27b277ef33a701407cbaa3e4e9c0e1e3d99afaf7f3c37c6b48007cbea2c478` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE plus disk hooks | `24f8dd98c01bb0d740d22d0813104490585cb2ac42ab312b062191ee57a46cc0` |

## Inputs and measurements

Use M2 A500 settings with 512 KiB Chip RAM, real CPU speed and normal
floppy speed. The empty 901120-byte ADF has SHA-256
`df62f37da18a38aea318c9312b32b445901c0f16934f25259f758a50277bf7f0`.
The [host probe](../../src/df0.rs) builds a raw MFM surface for that input
including sector markers, header checksums and gap. The drive starts at
cell zero with no jitter. WinUAE seeds its rotation and shifter internally.
Initial angular equality is unknown. The [guest setup](../../roms/df0.hex)
follows the same 600 NOP prefix as the [timer tests](../interrupts/README.md).
It programs the overlay, selects DF0, starts the motor, sets the disk
pointer to $1000, enables master and disk DMA and selects FAST.
[Program variants and observer hooks](../../references/disk.py) are public.
The terminal branch is the last observed dispatch. The ejection case
spans two recorded fields. All other references record one field.

A line `count tick pc PC SR INTENA INTREQ D0 D1 A7` encodes consecutive
dispatches with unchanged registers, PC increment 2 and tick increment
16. Count and tick are decimal, register values hexadecimal. Expand
before comparing. The separate stream `tick kind value` uses decimal ticks
and a hexadecimal argument. Keep events at the same tick in recorded order.

| Kind | Observation |
| --- | --- |
| len | DSKLEN data at the guest write |
| grant | Slot number at the Agnus allocation |
| ram | Byte address of the DMA transfer |
| end | Completion with pointer before the final same-tick increment |
| irq | DSKBLK visible in INTREQ |

FS-UAE exposes DSKLEN and RAM operations. Its combined DMA function does
not supply a separate grant. Missing taps remain unobserved. Field 1 of
the WinUAE eject case ends at tick 564784. The board receives the eject
edge at that exact tick, even inside a running instruction. Both references
eject at the first completed field. D0 and D1 retain the port samples.

## Findings and scope

The initial board rejected the CIA-B port write at $BFD100.
A second counterexample was `race130`. Blocking the CPU at grant instead of
the data slot returned $AAAA at tick 12840. WinUAE returned zero at 12832.
The adjacent `race131` reads $AAAA at 12848. Both tests retain the full
CPU and DMA sequence through completion.

| Program | WinUAE comparison |
| --- | --- |
| read, race130, race131 | Exact CPU and disk events including all six RAM strobes |
| zero, abort, arm | Exact including immediate completion, explicit abort and single enable |
| write | CPU, allocations and all seven RAM fetches match. End and DSKBLK are eight ticks earlier in Rumiga |
| one | Both finish without a RAM strobe. Completion at 11080 in Rumiga and 11576 in WinUAE |
| sync | First CPU difference at 43616 on VERTB. First disk grant at 328792 versus 125416. Both see $4489. The sixth RAM word differs |
| eject | Both read $EE then $E2. First CPU difference at 43624 on VERTB |

Against FS-UAE all ten CPU streams first differ at tick 48 on VERTB, as
in the timer cases. Its first DSKLEN write is eight ticks earlier. Both
CIA-A samples match. The sync probe reads $4489 and $2AAA in Rumiga and
FS-UAE. Agreement on these values leaves the timing question open.

The six-word write prefetches one extra word into the FIFO. Only six go to
the surface. In WinUAE `disk.cpp`, `DISK_start` resets the bit counter,
`rand_shifter` perturbs alignment and `DISK_update` processes multiple
cells per call. `disk_dmafinished` records a callback time. Further probes
are needed to distinguish the physical final cell from that timestamp.
The candidate clocks cells individually. No result here is a physical
measurement or a disk boot. Non-FAST modes, analog jitter, write splices,
nonstandard geometry and raw flux capture remain unqualified.
