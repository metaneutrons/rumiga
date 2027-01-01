# DF0 on the PAL A500

These thirteen public ROMs isolate the internal DD drive, CIA lines, Paula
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
| WinUAE plus disk hooks | `5483550b24e0c08d6fd520bee9d21e73a67aba3e34f0743a25aa280485b3f043` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE plus disk hooks | `256fd8299ced697608cbe421783ecee513c222b062522b1e35997080f125c540` |

## Inputs and measurements

Use M2 A500 settings with 512 KiB Chip RAM, real CPU speed and normal
floppy speed. The empty 901120-byte ADF has SHA-256
`df62f37da18a38aea318c9312b32b445901c0f16934f25259f758a50277bf7f0`.
The [host probe](../../src/df0.rs) builds a raw MFM surface for that input
including sector markers, header checksums and gap. Before executing either
reference the runner builds both cold trajectories. WinUAE uses
`rndseed=34952` and `memory_pattern=false`. The final cold insert uses
draws 15 and 16 of the xorshift32 sequence in main.cpp. The 24-bit
combination in disk.cpp `drive_insert` yields cell 29680 modulo 101344.
The FS-UAE input starts at the index (`--index`). The recorder checks
the first position at `rand_shifter` or `DISK_start` against each input.
A wrong or absent initial cell fails the experiment. No later position,
random shifter bits or clock correction enter the candidate.

The [guest setup](../../roms/df0.hex) normally follows the same 600 NOP
prefix as the [timer tests](../interrupts/README.md).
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
| write | Exact including seven RAM fetches, completion at 16352 and DSKBLK at 16368 |
| one | Exact including completion at 11576 without a RAM strobe and DSKBLK at 11592 |
| unselected | All 18 disk events match. First CPU difference at 10544 on idle DSKSYN |
| sync, syncshift | First CPU difference at 43616 on VERTB. First grant at 129032 versus 125416. Both see $4489. Rumiga writes a sixth word ($AAAA), WinUAE leaves it zero |
| syncfast | First CPU difference at 5384 on idle DSKSYN. Both DSKLEN writes, five grants and five RAM strobes match. End at 127368 versus 127352 |
| eject | Both read $EE then $E2. First CPU difference at 43624 on VERTB |

All thirteen FS-UAE CPU streams first differ at tick 48 on VERTB. Its
first DSKLEN write is eight ticks earlier. Both CIA-A samples match.
The final D0/D1 values agree in twelve cases, including $4489 and $2AAA
for `sync` and `syncshift`. In `syncfast` FS-UAE reads $2AAA from the
last location and Rumiga reads zero.

## Serial timing and counterprobes

The original receiver sampled only at spindle edges. It completed `one`
at tick 11080. The writer stopped when disconnected and finished `write`
at 16344 when connected. Both reference implementations clear fractional
time in `DISK_start`. The
[hardware manual, chapter 8, ADKCON bit 8](https://www.ikod.se/wp-content/uploads/2020/08/Amiga_Hardware_Reference_Manual_3rd_Edition.pdf#page=263)
specifies the nominal 2 and 4 microsecond rates. See the
[board contract](../../../../specs/001-machine/contracts/bus.md#pal-dd-transfers)
for the digital approximation. The six-word write prefetches one extra
word. Only six go to the surface. The same program with DF0 deselected
isolates the transmit clock.

The original `sync` started at cell zero and first received a grant at
328792. The seeded input encounters sector 3 first. The first sync word
ends at cell (350 + 3 × 544 + 3) × 16 = 31760. The probes bracket the
motor edge and the second DSKLEN. Positions below count raw cells.

| Case | Motor | DMA start | WinUAE cell | Rumiga cell |
| --- | ---: | ---: | ---: | ---: |
| sync | 10184 | 10760 | 29735 | 29690 |
| syncshift | 10264 | 10840 | 29738 | 29690 |
| syncfast | 5464 | 5960 | 29689 | 29688 |

Four NOPs before motor selection in `syncshift` move both strobes by
80 ticks. The physical interval remains 576 ticks, enough for ten cells.
WinUAE processes the interval from the preceding disk update in one
batch at ADKCON. Before FAST, `getonebit` consumes two or three raw
cells per sample. The motion tap still sees cell 29680 at selection.
The differing positions at equal elapsed time rule out a constant
angular correction. Rumiga keeps the motor edge causal. Its initial
DSKSYN appears at 126688 versus 124176 in the original `sync`.

With 300 prefix NOPs and FAST set before selection, `syncfast` places
motor start eight ticks after the horizontal update. The remaining
completion difference is two CCK. The WinUAE callback can process
multiple cells. An exact callback in one program does not prove a
physical bit edge. The shifter startup noise, idle comparator, analog
clock recovery, write splice and physical divider origins remain
unqualified. These measurements cover synthetic programs only.
