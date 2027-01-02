# A500 timer interrupts from reset

The [candidate](../../tests/interrupts.rs) runs eighteen synthetic PAL A500
programs through the board's 68000 port. Each starts cold with 512 KiB
of zeroed Chip RAM, OCS, no expansion and no input script. The guest
disables the overlay, writes a vector, enables Paula and one CIA timer,
then executes STOP or MOVEM. Neither IPL nor a reference register is injected.
The four original STOP handlers read ICR and INTREQR, clear the request
and read both again. Twelve variants bracket STOP entry. Two MOVEM
cases isolate the timing of interrupt acceptance.

Four further [INTREQR programs](../../tests/intreq.rs) check masked timer
requests and two drive probes isolate the latency of a FLAG interrupt.

## Reproduce

Run the public tests from the workspace root. No private media are used.

```sh
cargo test --locked --test interrupts --test intreq --test cia --test paula --test peripherals
```

For new measurements, follow the [builder instructions](../../references/README.md)
for the verified WinUAE build in a separate trusted `REF` checkout. Set `ARCHIVE` to the
[FS-UAE 3.2.35 source archive](https://github.com/FrodeSolheim/fs-uae/releases/tag/v3.2.35)
in tar.xz format. The [reference policy](../../../../specs/001-machine/verification.md)
pins the SHA-256. Run the comparisons independently.

```sh
python3 -IB tools/conformance/references/interrupts.py "$REF"
python3 -IB tools/conformance/references/fsuae.py "$REF" "$ARCHIVE"
```

The WinUAE runner compares the full one-field dispatch recording before
and after adding the bus and interrupt probes. All 22 recordings
stayed byte-identical within each pair on 877cde8b. The original eighteen
also passed on the [98487502 build](../sync/README.md#winuae-controls).
The FS-UAE runner covers those original eighteen cases. It inserts
dispatch and field observers only, builds with JIT disabled and repeats
each recording. Repeatability passed. The comparison exits **1**
on FS-UAE. All six original dispatch streams and all twelve new entry
windows differ. Neither runner updates fixtures.

## STOP and MOVEM inputs and comparison boundaries

Use the M2 PAL A500 settings and an empty write-protected disk in the
references. The candidate has no drive. The original [A](../../roms/irq-a.hex)
and [B](../../roms/irq-b.hex) words select CIA-A timer A (level 2) or CIA-B
timer B (level 6). Word 21, indexed from zero, selects count 3 or 4.
Each 256 KiB ROM begins with SSP $4000, PC $FC0008 and 600 NOPs.
WinUAE enables accurate CIA accesses during startup in `CIA_vsync_prehandler`.
The NOPs put the first access after that transition. The probe checks the
mode at every CIA strobe. The program ends in BRA.S to itself, followed by
zero padding and eight big-endian autovector words $0018 through $001F for
WinUAE's `iack_cycle`. Reset CCR is zero as in `newcpu.cpp`, `m68k_reset2`.
This is a deterministic initialization choice, not a physical reset measurement.

| Input | SHA-256 |
| --- | --- |
| a3 | `4de9252f711c4c1925ded476f9d23b352985cabdd436ca9bbeb39d06e88d8584` |
| a4 | `39bb2a2cf235c310d466ec7a34356be5d543931fafdfc8cbe48108792bd73564` |
| b3 | `cd3d54c7137393977968949ab657ae36e66667914fa50c670ba9a4ac18863d18` |
| b4 | `251f70c080f1a10b64d4369851b9f2f9ed540a4c7e09ed2bd0f1f52e27cd3d2b` |
| movem-post | `d817eb74eb20787a041cf5170fa18459fde8c5949f4788feb17342f120436c63` |
| movem-indirect | `c8ee5abdaee888af8b1d4425dfa08c3259087070892afc2a731fa73045d82d3c` |
| Empty ADF | `df62f37da18a38aea318c9312b32b445901c0f16934f25259f758a50277bf7f0` |

Local measurements used Apple Clang 21.0.0, Python 3.15.3 and Rust 1.101.0.
The WinUAE baseline binary had SHA-256
`15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b`
and the FS-UAE observer binary
`29db2e35ebf5874d340fc50d7406eefd92b553a068d51dbb17b32e0932c0b9d6`.

All times are decimal ticks (eight per CCK). Other values are hexadecimal.
NOP dispatch `i` starts at `32 + 16*i`, PC `0xfc0008 + 2*i`, SR $2700.
The six original fixtures continue at tick 9632 through the first dispatch of $FC0520.
Keep both ordered streams, including repeated STOP polls.

- `tick pc PC SR INTENA INTREQ D0 D1 A7` records CPU dispatches.
- `tick bus address` records 19 (STOP) or 23 (MOVEM) non-ROM strobes. Interleaved
  `terminal` records the timer bit, `irq` the CIA request to Paula and `ext`
  the external request latched by Paula. The latter two use the INTREQ mask.
  For coincident observations, list the pin edge before the bus strobe.
  This display convention makes no claim about sub-tick ordering.

On the first implementation without CIA support the DDRA write to $BFE201
failed. The first strobe must be at 9704, with the next dispatch at 9744.
The handler must see ICR $81 or $82 and INTREQR $0008 or $2000, then zero
for both. The candidate also repeats the comparison after saving and
restoring at each of 122 instruction or STOP boundaries across the STOP windows.

| Count on either CIA | Terminal | IRQ | INTREQ | Handler $FC04FE, WinUAE and Rumiga | Handler, FS-UAE |
| --- | ---: | ---: | ---: | ---: | ---: |
| 3 | 10664 | 10704 | 10712 | 10920 | 11000 |
| 4 | 10704 | 10744 | 10752 | 10976 | 11032 |

## External request readback

The [68000 test](../../tests/intreq.rs) checks two separate observations.
The first is the value software reads after acknowledging a timer. The
second is the time between a CIA IRQ and readable INTREQR. The
[Hardware Reference Manual, Appendix A](https://www.theflatnet.de/pub/cbm/amiga/AmigaDevDocs/hard_a.html)
defines the register and acknowledgement semantics but gives no half-CCK
latency for this path.

### A500 ECS observations

The [vAmigaTS intreqcia sources and A500 ECS photos](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/Paula/Interrupts/intreq)
encode the sampled word as 16 bands from bit 15 to bit 0. Inspect the
bright bands for bits 13 and 3 only. Bit 5 is VERTB and is outside this
comparison. The fourth photo is named `intreq4_A500_ECS.JPG`. The table
uses the actual instruction order in each source. These are published
observations, with no new physical measurement.

| Case | Acknowledgement | Hardware masked by $2008 | Rumiga and WinUAE final read tick | Masked result |
| --- | --- | ---: | ---: | ---: |
| intreqcia1 | Clear INTREQ | $2008 | 11152 | $2008 |
| intreqcia2 | Read both ICRs | $2008 | 11304 | $2008 |
| intreqcia3 | Clear INTREQ then read ICRs | $2008 | 11384 | $2008 |
| intreqcia4 | Read ICRs then clear INTREQ | $0000 | 11384 | $0000 |

The [original probe words](../../roms/irq-intreq.hex) reduce the cases to
two one-shot timer A starts on the high-byte writes and the four
[acknowledgement orders](intreq.txt). The PAL OCS probe leaves Paula
interrupts disabled, reads INTREQR into D0 before and after the selected
sequence and omits the display program. The photographs establish the
final masked bits only. The polling image in intreqcia0 has no independent
timestamp for the CIA pin.

Use the 600-NOP cold prelude in both engines. Without it the WinUAE
observer reports early accesses outside cycle-accurate CIA mode. Reject
those recordings. In the accepted runs CIA-A and CIA-B assert at 10424
and 10784. PORTS and EXTER first appear at 10432 and 10792. The first
read at 11008 returns $2008. The live runner checks that adding the
observers leaves the entire CPU recording unchanged, then checks the
edges, both read strobes and D0 after each read.

### Half-CCK discrimination

The [Minimig FLAG probe](../rtl/README.md#reference-observations) exposes
a request four ticks after IRQ. Rumiga exposes it after eight. Both drive
IPL after eight. The RTL bench routes FLAG to PORTS to isolate the logic.
On the A500 board a disk index drives CIA-B FLAG and hence EXTER.
Replaying the same RTL stimulus with route 1, INTENA $E000 and the
INTREQ clear mask $2000 gives IRQ at 84, readable EXTER at 88 and IPL 6
at 92. These are enabled RTL edges, with no phase sweep between them.

- Let the 68000 select DF0 at 544 with five, six or seven cells left
  before index. The respective IRQ ticks are 824, 880 and 936. Six
  MOVE.W reads per configuration start at 624 and repeat every 64
  ticks. All 18 strobes miss the interval from IRQ+4 through IRQ+7.
  At IRQ+0 the CPU reads zero and at IRQ+8 it reads $2000.
- For a discriminating control, use scripted motor selection at ticks
  8 through 16 with five cells left. Connect the 68000 at tick 32.
  Its fourth data strobe stays at 296 as IRQ moves from 288 through
  296. This deliberately bypasses normal E-phase gating during setup.
  Check the data strobe and D0 independently of the final IPL.
- In an isolated counterexample, advance only the readable PORTS and
  EXTER bits by half a CCK. Leave the encoder, software writes and other
  requests unchanged. The first wrong timer edge is 10428 instead of
  10432. All four final timer results and the 18 regular drive reads
  survive. IRQ at 289 through 292 changes D0 from $0000 to $2000 in
  the scripted control. This constant delay model does not measure
  sub-clock behavior in the RTL.

The current eight-tick external delay follows the WinUAE observations.
The hardware images cannot distinguish the two delays. To resolve this
on silicon, vary an asynchronous external request relative to a known
INTREQR read strobe and capture the request pin, bus data and IPL on
the same timebase.

## Interrupt during MOVEM

The [MOVEM program](../../roms/irq-movem.hex) uses CIA-A count 3. Change
only $4CDF to $4CD7 to compare (A7)+ and (A7). At tick 10600 both begin
reading D0–D3. The IRQ coincides with the $400A read at 10704. Paula sets
INTREQ at 10712. Compare both recordings across 41 restore boundaries.

| Addressing | Next PC and tick | Handler tick at $FC0510 |
| --- | --- | ---: |
| (A7)+ | $FC0504 at 10776 | 10976 |
| (A7) | $FC0510 at 10952 | 10952 |

Before the bridge held the explicit IPL sample, later bus cycles replaced
it and both forms went straight to the handler at 10952. The m68k-rs
[bus contract](https://github.com/metaneutrons/m68k-rs/blob/13d4491703081ffd125fe2232beb52b979e776d8/src/core/memory.rs#L418-L424)
specifies the hold. WinUAE 98487502 generated `cpuemu_13.cpp`,
`op_4cd8_13_ff`, samples before the postincrement reads. Its six measured
windows also match the 877cde8b fixtures. FS-UAE 3.2.35 calls `ipl_fetch`
near the final refill and reaches $FC0504 at 10800 in both cases.
The earlier VERTB difference below remains visible.

## STOP observation

The raw WinUAE stream contains both the STOP instruction and four-clock
waits. The boot comparator uses the 68000 stopped latch at dispatch,
recorded separately as zero-based changes in state. See WinUAE
[STOP generation](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/gencpu.cpp#L6966)
and [resume](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/newcpu.cpp#L8362).
Field markers count every raw record. Repeating a PC cannot identify a wait.

Rumiga records the instruction once, then writes
`tick poll count PC SR INTENA INTREQ D0 D1 A7`. PC identifies the original
STOP. Only consecutive identical samples 16 ticks apart share a run.
The comparator expands each sample, including the final open interval.
A changed register fails the comparison. A different tick, event kind or
PC ends the paired interval immediately. No rows are realigned.

WinUAE 877cde8b and 98487502 both retained their original CPU bytes
with the observer. Through tick 11,400 exclusive, both CIA programs
with count 3 match Rumiga on 617 starts and 14 waits each. Count 4
matches on 616 starts and 17 waits each. STOP starts at 10,504 and
the final two waits already see the request. The Rust test checks
the compressed rows across restore boundaries. Run the comparator
counterexamples with `python3 -IB tools/conformance/references/test_cases.py`.

FS-UAE 3.2.35 dispatches STOP once at 10,528. Its `src/newcpu.cpp`
handles the wait inside the `SPCFLAG_STOP` loop. The next recorded PC is
the handler. Only instruction starts can be compared on that stream.

## STOP entry

[Entry rows](stop-entry.txt) give the delay in NOP times, incoming mask
state, number of observed waits, stack write tick at $3FFE and handler
dispatch tick. Use both count-3 timer programs. Insert the delay just
before STOP and move the handler vector by the number of inserted bytes.
In the open control, replace the first four NOPs with MOVE.W #$2000,SR.
This keeps the STOP time fixed while changing its incoming mask from 7 to 0.
The handler is six bytes after STOP. Compare through its first dispatch
and resume from the entry and every wait boundary in the candidate.

Both CIAs assert IRQ at 10704. Paula latches the request at 10712.

| STOP tick | Waits, masked / open | Handler tick, masked / open |
| ---: | ---: | ---: |
| 10696 | 2 / 2 | 10920 / 10920 |
| 10712 | 1 / 1 | 10920 / 10920 |
| 10728 | 1 / 0 | 10936 / 10920 |

The original bridge sampled the end of the first interval. It skipped
the wait at 10712. Sampling the start of the interval alone still missed
the masked wait at 10728. WinUAE [MakeFromSR_STOP](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/newcpu.cpp#L2565-L2568)
delays an already pending interrupt newly enabled by STOP for one poll.
Level seven is excluded. The [pin test](../../../../crates/rumiga-core/tests/fences.rs)
checks that exception with an injected sample. It is separate from the
CIA measurements. FS-UAE enters STOP 24 ticks later in all twelve cases
and dispatches the handler at 11000. Internal waits are unobserved.

## TOD acknowledgement

The [level-2 probe](../../roms/irq-tod.hex) needs no private media.
Start with 345 NOPs and the same ROM autovectors as the timer probes.
The guest installs a level-2 vector, then triggers an alarm by writing
TODLO while Paula interrupts are disabled. It acknowledges both devices,
clears PORTS again, resets D1 and arms a natural alarm on VSYNC end.
The 68000 executes STOP. Each handler entry increments D0, acknowledges
the devices and returns with RTE. D1 records the last ICR byte.

Reverse the two instructions in the second and fourth blocks independently.
The earlier acknowledgement ends before the natural alarm. Only the
order in the handler should determine whether Paula sees a held line.
The [board test](../../tests/interrupts.rs) checks IRQ and PORTS, the
[handler and terminal dispatches](tod-ack.txt), and a suspend/restore
between acknowledgements. The control changes only the initial free-slot
search index in a private copy of WinUAE. Reference recordings must
repeat byte for byte. Any differing entry or return gives exit status 1,
including when the separate control agrees.

```sh
cargo test --locked --test interrupts tod_acknowledgement
python3 -IB tools/conformance/references/tod_ack.py "$REF" --control
python3 -IB tools/conformance/references/tod_ack.py "$REF" --archive "$ARCHIVE"
```

| First device during setup | First device in handler | Rumiga entries | WinUAE entries | Modified WinUAE entries | FS-UAE entries |
| --- | --- | ---: | ---: | ---: | ---: |
| CIA | CIA | 1 | 1 | 1 | 1 |
| CIA | Paula | 2 | 1 | 2 | 2 |
| Paula | CIA | 1 | 1 | 1 | 1 |
| Paula | Paula | 2 | 2 | 2 | 2 |

Both WinUAE 877cde8b and 98487502 enter at tick 8,240 like Rumiga.
The CIA-A IRQ rises at 8,024 and PORTS at 8,032 in Rumiga. Clearing
PORTS before reading ICR leaves the line asserted at 8,312. Rumiga
samples PORTS again at 8,320 and re-enters at 8,680. With the earlier
CIA-first order, stock WinUAE instead reaches the terminal branch at
8,520 with PORTS still set in INTREQ. In FS-UAE 3.2.35 the first entry
is at 9,384 with INTREQ $0028. The entry counts agree with the board,
but none of the four dispatch windows match.

### Same-tick ordering in WinUAE

In [custom.cpp](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/custom.cpp#L3359-L3494)
a guest INTREQ clear and an asserted CIA can schedule two callbacks
one CCK later. One clears the delayed interrupt request used for IPL.
The other sets both the readable and delayed requests. In
[events.cpp](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/events.cpp#L359-L514)
the lowest occupied index wins a deadline tie. The next allocation
starts at the last slot used. Changing only the initial index from
zero to one with both slots free switches the outcome of the second
case. The stock result depends on earlier queue use.

## Reference disagreement and limits

The last shared dispatch is $FC0008 at tick 32. At $FC000A, tick 48,
FS-UAE already has VERTB ($0020) in INTREQ. WinUAE and Rumiga read zero.
FS-UAE `src/custom.cpp` raises the interrupt at vertical position zero.
[WinUAE custom.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/custom.cpp#L12225-L12228)
uses a strobe transition. See the [separate VERTB probes](../disk/README.md#interrupt-edges)
for the first and wrapped fields in Rumiga.

After DDRA the dispatch at $FC04C0 occurs at 9736 in FS-UAE. Its
`src/cia.cpp` uses the CIA event origin and `ECLOCK_DATA_CYCLE`.
[WinUAE cia.cpp](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/cia.cpp)
uses `get_cia_sync_cycles` and `cia_wait_post`. The handler also sees
$89 on CIA-A in FS-UAE (serial flag set). Later samples are diagnostic.
No time shift or interrupt mask is applied to the comparison.

These dual-reference measurements cover the one-shot timer programs.
TOD tests drive sync edges using the PAL transfer hypothesis from the
[vAmigaTS todtim observations](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/CIA/TOD/todtim).
See the separate [polling and alarm audit](../sync/README.md#tod-polling-and-alarm-audit)
for full guest runs and the limits of the hardware photographs.
The three-word receive FIFO uses source inspection of WinUAE `disk.cpp`
(`DSKDAT` and `DSKDATR`) and driven offer/accept tests. No disk rotation,
disk DMA, serial input, complete keyboard or physical machine was tested.
