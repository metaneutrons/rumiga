# DF0 on the PAL A500

These twenty-three public ROMs isolate the internal DD drive, CIA lines, Paula
serial port and Agnus DMA. The host supplies a blank disk and cold reset.
The candidate runs the 68000 interpreter, with no supplied bus grants,
memory patches, IPL, shifter state or timing adjustment from a capture.

## Run

```sh
cargo test --locked --test drive --test dmal --test serial --test disk --test requests --test slots --test df0
python3 -IB tools/conformance/references/disk.py "$REF" --buffered
python3 -IB tools/conformance/references/disk.py "$REF" --archive "$ARCHIVE"
python3 -IB tools/conformance/references/disk.py "$REF" --archive "$ARCHIVE" --buffered
```

Use the [pinned Ninja build](../../references/README.md) and the
[verified FS-UAE 3.2.35 tar.xz](../../../../specs/001-machine/verification.md).
Omit `--archive` to compare only with WinUAE. The runner reports each
first difference and returns 1 for any discrepancy. It verifies the
frozen WinUAE observations before comparing them. Without `--buffered`,
the reader uses the motor edge. The flag selects the buffered model for
every program and both reference inputs. All three commands use the same
fixtures. Only the buffered WinUAE-only comparison currently exits zero.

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
| WinUAE plus disk hooks | `2e60f2f9ebc47c05d2719872a3d2ea7d74b641c8365af67dd9aa7a8b8af734d1` |
| WinUAE 98487502 | `535f68c1c0cd16f0e835fc914840f4bf17c5245e180fa33162b8779ff351fa1b` |
| WinUAE 98487502 plus disk hooks | `c829b1a7b5c00fd52f63c9f50516611f8c2c3b2d4b44f467c3fe2168fc056c26` |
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
The terminal branch is the last observed dispatch. The ejection and
interrupt latch cases span two recorded fields. All other references record one field.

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
| request | Rising bits of VERTB and DSKSYN in INTREQ, in a separate live comparison |

The WinUAE hook reads the requested mask and old INTREQ before the update
in `event_doint_delay_do_ext`. Compare rising bits through the guest's
terminal dispatch. Reassertions while a bit is high do not change INTREQ.
Keep request edges distinct from the first CPU dispatch observing them.
FS-UAE supplies only the dispatch observation for these interrupts.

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

With `--buffered` all 23 programs match WinUAE 877cde8b and 98487502
across 231869 CPU dispatches, 547 disk events and 26 rising request masks. The default
reader matches the eleven programs outside the WORDSYNC and phase probes
and the recorded CPU and bus streams in `phaseedge`.

| Program | WinUAE comparison |
| --- | --- |
| read, race130, race131 | Exact CPU and disk events including all six RAM strobes |
| zero, abort, arm | Exact including immediate completion, explicit abort and single enable |
| write | Exact including seven RAM fetches, completion at 16352 and DSKBLK at 16368 |
| one | Exact including completion at 11576 without a RAM strobe and DSKBLK at 11592 |
| unselected | Exact CPU, 18 disk events and idle DSKSYN at 10528 |
| latches | Exact across 35816 dispatches, one DSKLEN and four request edges |
| sync, syncshift | Buffered DSKSYN at 124176 and 124120 respectively. Both first grants at 125416 |
| syncfast | Buffered end at 127352, DSKBLK at 127368. Idle DSKSYN remains set |
| syncack | Acknowledging the idle request exposes the marker at 122024 |
| syncwrap | Motor starts before line service and FAST follows it. Block ends during the final RAM strobe at 129056 |
| phaseread | Two six-word reads with STEP between them, second DSKBLK at 31008 |
| phaseedge | Second DSKLEN at 10904 coincides with horizontal service, end at 16464 |
| phasestep | Two STEP pulses, DMA begins on cell 29871, end at 47336 |
| phaseidle | Motor running across deselection, idle DSKSYN at 12728, end at 52784 |
| phaseselect | PRB reselects DF0 on horizontal service at 47224, end at 76504 |
| phaseclock | ADKCON during deselection, idle DSKSYN at 14544, end at 45632 |
| phasehold | External sync hold before selection, VERTB at 83784, end at 84096 |
| eject | Exact across 38615 dispatches. Both read $EE then $E2. DSKSYN rises at 566608 |

All twenty-three FS-UAE CPU streams first differ at tick 48 on VERTB. In
`latches` and `phasehold` the first DSKLEN is 32 ticks later in FS-UAE. In the other DMA
programs it is eight ticks earlier. Both CIA-A samples match. FS-UAE
reads $20 twice in `latches`, Rumiga and WinUAE read $1000 then zero.

FS-UAE returns $4489 and $2AAA in all five active WORDSYNC programs
using its index start. With the same index start, Rumiga returns that
pair in `sync` and `syncshift` on the spindle clock. The other three
and all five buffered runs read zero at the last location. Source
inspection of FS-UAE 3.2.35 disk.cpp shows that `doreaddma` suppresses
the word for an initial length of one. Its `DSKDATR` waits for an empty
FIFO and does not check the slot. The two references also differ in
their initial angles and slow-mode cell consumption.

## Interrupt edges

The [latch probe](../../roms/latches.hex) writes zero to DSKSYNC with
the shifter at zero. The first request appears at 9696. The guest reads
INTREQ, acknowledges it, repeats the same pattern and reads INTREQ again.
A mismatch followed by zero triggers another request at 10144. The guest
also acknowledges the cold VERTB to expose the next rising edge.

The WinUAE 877cde8b custom.cpp strobe stream at `handle_rga_out` changes
from STRHOR to STRVBL at 43608 on cold line 25, then again at 564800 on
line 0. INTREQ changes one CCK later at 43616 and 564808. A longer run
with a passive request tap also saw the subsequent pulse at 1131400.
The [restore test](../../../../crates/rumiga-core/tests/requests.rs)
suspends one tick before the first assertion. FS-UAE 3.2.35 custom.cpp
instead calls `send_interrupt` at line zero from the first field.

The [hardware manual](https://www.theflatnet.de/pub/cbm/amiga/AmigaDevDocs/hard_8.html)
distinguishes the sync interrupt from WORDSYNC gating. WinUAE disk.cpp
`DSKSYNC` evaluates register writes immediately. With DF0 deselected,
`disk_doupdate_read_reallynothing` checks the idle input during disk
service. Delaying the first ADKCON strobe past line service moves the
first interrupt to 10912. A register strobe at 9920 instead produces
9928. With no CIA-B drive programming, ADKCON alone produces no interrupt.
The [board model](../../../../specs/001-machine/contracts/bus.md#pal-dd-transfers)
uses those service edges for idle input only. After ejection the empty
running drive qualifies at the following line service. This reproduces
the reference's batching boundary. No physical measurement establishes
the cold reset phase or the electrical behavior of an open DKRD line.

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

| Case | Motor | DMA start | WinUAE cell | Spindle cell | First spindle difference from WinUAE |
| --- | ---: | ---: | ---: | ---: | --- |
| sync | 10184 | 10760 | 29735 | 29690 | DSKSYN 126688 vs 124176 |
| syncshift | 10264 | 10840 | 29738 | 29690 | DSKSYN 126768 vs 124120 |
| syncwrap | 10704 | 11280 | 29754 | 29690 | DSKSYN 127208 vs 123672 |
| syncfast | 5464 | 5960 | 29689 | 29688 | DMA end 127368 vs 127352 |
| syncack | 5464 | 6040 | 29690 | 29690 | DSKSYN 121968 vs 122024 |

## Receive phase

The first four [phase programs](../../roms/df0-phase.txt) use the same blank DD
surface and 32-word read. Each `*N` expands to N NOPs. The guest reads
the first and last destinations. Before the fix, `phasestep` and
`phaseidle` returned $AAAA instead of $5555 at the first destination. The other
two completed 56 ticks early (`phaseclock`) or 112 early (`phasehold`).
The latter two end with 31 RAM strobes. Keep the final destination and
DSKBLK in the verdict even when a full FIFO drain would look preferable.

WinUAE 877cde8b `disk.cpp drive_step` perturbs the receiver on a selected
STEP. `disk_doupdate_read_reallynothing` counts whole idle periods per
service, independently of the rotating disk fraction. In `custom.cpp`,
`fakehsync_handler` maintains disk service when external sync stops the
beam. The [board test](../../../../crates/rumiga-core/tests/disk.rs)
extends the hold to forty line periods and restores between services.
These tests do not qualify rapid STEP rejection or analog head settling.

### Successive reads

In WinUAE 877cde8b `disk.cpp DISK_update_predict` schedules `DISK_DMAEND`
when the last word reaches the receiver. This can split a line before the
final FIFO transfer. Omitting that service changes the next draw used by
`rand_shifter`. In `phaseread` the guest acknowledges DSKBLK, steps and
reads again. The starts are at ticks 10680 and 25928 on cells 29733 and
30005. Without the extra service the second DSKBLK is absent at tick 31008.
The regression compares both CPU and DMA traces through the guest reads.

In `phaseedge` the two DSKLEN writes occur at 10824 and 10904. The first
leaves eight ticks of cell phase. The second arrives at horizontal position
one, before `DISK_hsync`. The previous `disk_hpos` is already past one,
so `DISK_update(1)` consumes no time or jitter draw. `DISK_start` clears
the open fraction at cell 29736. The remaining nine CCK advance one cell
and leave 16 ticks. Closing the line first loses those 16 ticks even though
the short guest trace still matches. Check the fraction both with scheduled
writes and at the first CPU dispatch after the grant.

### Drive selection on a service edge

The [phaseselect input](../../roms/df0-phase.txt) extends the deselected
interval of `phaseidle` to 2223 NOPs. WinUAE 877cde8b and 98487502 record
4938 dispatches and 66 disk events. With the old select level, tick 76528
was the first CPU mismatch. INTREQ was $1020 instead of $1022. Compare
the two adjacent E strobes by changing the NOP count in the same interval.
The [board test](../../../../crates/rumiga-core/tests/disk.rs) drives the
same writes without the CPU and checks the first word and DSKBLK edge.

| NOPs | CIA-B PRB | Second DSKLEN | Cell | First word | DSKBLK |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 2220 | 47184 | 48432 | 30407 | $AAAA | 76520 |
| 2223 | 47224 | 48472 | 30408 | $AAAA | 76520 |
| 2224 | 47264 | 48512 | 30409 | $5555 | 76576 |

The WinUAE `disk.cpp` function `DISK_update` samples the select level
for the whole buffered interval. The spindle retains fractional cell
time during deselection. The undriven receiver counts only complete
periods in the interval. A coincident PRB write is already visible at
service. Defer the idle batch and its idle sync comparison through the
strobe. Active DMA and the continuous spindle use their existing clocks.
FS-UAE first differs at tick 48 on VERTB and writes DSKLEN at 48384
instead of 48392. Its last sampled word is $AAAA instead of zero.

## Index gap

WinUAE 877cde8b `disk.cpp decode_amigados` places a skip point at
`(gap_words * 8 / 3) * 2`. On the PAL 6,334-word image with eleven
544-word sectors, the gap is 350 words and the point is cell 1,866.
`disk_doupdate_read` advances the head there without adding a sample.
`update_jitter` and the defaults in `cfgfile.cpp` select one to three
sample widths using `1 + ((draw >> 4) % 3)`.

In the first 188 fields of the [stock run](../README.md#first-read),
logging the existing draw and the branch at `drv->skipoffset` left
the CPU digest unchanged. The two visits occurred at reference service
ticks 98,134,536 and 103,809,536. Draws 523,523,541 and 3,545,965,396
skipped two and one FAST cells. These are service times, not precise
timestamps for the head crossing. The host declares the gap on encoded
ADF media. Raw media and the spindle reader have no automatic skip.
This models image traversal, not a physical motor speed measurement.

[Drive tests](../../../../crates/rumiga-floppy/tests/drive.rs) check
the exact cell, pair widths and raw media. The [board test](../../../../crates/rumiga-core/tests/disk.rs)
checks three generator seeds and restores one tick before the sample.

## Buffered WORDSYNC

Four NOPs before motor selection in `syncshift` move both strobes by
80 ticks. The elapsed interval remains 576 ticks, enough for ten cells.
WinUAE processes the open interval since the preceding disk service at
ADKCON. Before FAST, `getonebit` consumes two or three raw cells per
sample. The motion tap sees cell 29680 at selection. The resulting
different angles for the same elapsed time rule out a fixed correction.

The buffered model uses the [service clock](../../../../specs/001-machine/contracts/bus.md#buffered-dd-reads).
A separate xorshift32 stream starts with the cold seed. The pre-motor
draws account for the reset and line services, disk register accesses
and the ready delay before the motor transient. The stream reproduces
the initial bit count without reading shifter state from the reference.
This models cold selection in these tests. Later random draws on other
devices and analog startup noise are unqualified.

In `syncfast` WinUAE services the line at 127128 with four samples
left after processing the batch. The next completion occurs at
127128 + 4 × 56 = 127352. The nominal reader instead counts from
the DMA start. Acknowledging the idle interrupt in `syncack` exposes
the different marker times even when both readers start DMA on the
same cell.

In `syncwrap`, the sixth word arrives at 129000 after the DMAL sample.
The two reserved transfers leave one late word in the FIFO. The original
board issued a further grant at 130864. WinUAE disk.cpp `DSKDATR` ends
the block on slot 2 at 129056. Both readers now use that same rule.
The [board test](../../../../crates/rumiga-core/tests/disk.rs) checks
the cold cells and restores nine ticks before each request.

The measurements cover synthetic PAL programs. Open-line behavior,
analog recovery, write splice and physical divider origins remain
unqualified. Callback timing alone cannot establish electrical timing.
