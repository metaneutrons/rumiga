# Time, bus and CPU contract

This is a deterministic implementation proposal. A phase names an ordering
constraint, not a measured propagation delay. Each enabled revision needs
evidence for the edges it uses.

## Clock domain

Use a checked `u64` count of master ticks since cold power-on. For the initial
PAL model one color clock (CCK) spans eight ticks. Nominal 68000 and EC020
clocks span four and two ticks respectively. A 68000 E period spans 40 ticks.
Neither the period nor the phase of a CIA pin is inferred from a field count.
Store clock origins and derive edges relative to them. Test initial phase and
reset effects separately for each wiring.

Keep oscillator frequency as a descriptor ratio. For a source with `p/q`
edges per tick, compute `wide = residue + elapsed * p` in checked `u128`,
emit `wide / q` edges and retain `wide % q`. Schedule the next observable
edge at `ceil((q - residue) / p)` ticks. Never aggregate across an observable
edge. This discrete rule applies only to signals sampled on that grid. If two
edges need an observable order within a tick, prove a phase ordering or refine
the grid before enabling that profile. Reject unsupported rates and overflow
before mutating time. No floating point, rounded per-line budgets or wall time.

Agnus advances horizontal and vertical counters on actual clock edges.
Keep raster rollover, sync edges, field parity, vertical blanking and the
VERTB request separate. Reset values come from the selected revision. Wire
TOD inputs individually to the correct board sources. A CIA synchronizes
them using its own internal state. A field marker is an observation only.
No line boundary resets a pending transfer, E phase or timer deadline.

## PAL A500 peripheral timing

The [cold interrupt probes](../../../tools/conformance/cases/interrupts/README.md)
exercise the following initial model. The scripted port drives an explicit
strobe. The 68000 port instead submits a request and waits for the hardware.

- On the stock 68000, Gary terminates writes to Kickstart ROM without
  changing its contents. An unpopulated $D80000–$DDFFFF data port
  still needs a chip bus grant. Empty extension reads at $E80000–$F7FFFF
  occupy the local bus. Preserve the most recent instruction prefetch
  word in the CPU adapter for undriven data reads, or zero for a ROM
  fetch. The [board probes](../../../tools/conformance/cases/sync/README.md)
  qualify specific byte and word reads. A scripted strobe still reports
  an absent device or read-only memory to its caller.
- A CIA request qualifies at the first tick with residue 8 modulo 40,
  including the current tick. Strobe 16 ticks later and release after another
  24 ticks. At residue 24, advance the CIA timer pipeline before the strobe.
  Counting complete E periods at residue zero is independent of this edge.
- Route CIA-A to PORTS and CIA-B to EXTER. A terminal count becomes an ICR
  event at the following E data edge. Paula latches the external request eight ticks
  after IRQ assertion. Software writes change register readback at the
  strobe and reach the priority encoder eight ticks later. A held source
  reasserts after a clear. Reading ICR cannot retract a queued edge.
- Retain the resolved IPL history in machine state. The 68000 samples the
  level from 16 ticks earlier. A STOP poll at the end of a 16-tick idle
  interval uses the sample at its start, 32 ticks before the return.
  Apply this to the first STOP interval too. In the 68000 adapter the
  incoming interrupt mask qualifies that first sample. A previously masked
  request waits for the next poll even when STOP lowers the mask. Level
  seven bypasses this gate. Preserve the observed pins and let the CPU
  apply the loaded SR. These delays are specific to this profile. See
  the [entry probes](../../../tools/conformance/cases/interrupts/README.md#stop-entry).
- Drive the end of vertical sync into CIA-A and horizontal sync into CIA-B.
  Agnus supplies both edges automatically. Scripted sync inputs inject
  additional edges for isolated pin tests. Advance existing transfers before
  latching a new edge at the same tick. The E-clock divider keeps its phase.
  Each TOD pipeline accepts a single pending transfer. A second pulse while
  busy leaves that transfer intact. A disk word stays in Paula until
  accepted. Both pending signals and FIFO order survive a state transfer.

### PAL A500 game ports and keyboard

A scheduled input changes connector state at its tick after the regular
device edges. The next bus read samples the resolved pins. The controller
accepts one pending event, including while the 68000 is connected.
A host can reserve that same slot for a connector change on the next
actual Agnus field wrap. Resolve it inside the bus interval even when
the CPU is mid-instruction. A change to field length changes the event
time. The host owns the recording and field index. A key also reserves capacity in a sixteen-code queue. Reject overflow before
changing state. Capture queue order, line phases, pending input, serial
shift progress, interrupt delay and partial capacitor charge at the fence.

- Denise counts completed mouse transitions separately per axis, modulo
  256. Apply stick contacts in pin order supplied by the host. JOYTEST
  changes only the upper six bits of each counter on both sockets.
- CIA-A samples grounded fire lines on PA6 and PA7 alongside DF0 status.
  Resolve each pin against the data direction and output latch.
- Paula samples P5 and P9 at the line strobe and on POTGOR and CIA-A PRA
  reads. The line strobe clocks POT counters. A digital capacitor step
  on a guest read is distinct from a debugger peek. Pull-ups default to
  present on port zero and absent on port one.
- Resolve the SP and CNT levels before the E phase. Released lines read
  high. A rising CNT clocks the input shift register and any timer set to
  count external pulses. Sample CNT at Timer A underflow for gated Timer B.
  A steady level or falling edge never counts as a positive transition.
- Rotate the raw key code left once, invert it and shift MSB first.
  Drive data, lower CNT and raise CNT at nominal 20 µs intervals. Release
  SP after the hold interval. Preserve the 143 ms rising-edge interval
  during resynchronization. Raster strobes do not clock the keyboard.
- A direction change resets the serial shift phase. The CIA contribution
  to SP drives the handshake. In output mode a queued SDR byte starts
  clocking on continuous Timer A underflows. Present bits on falling CNT
  and finish after eight rising edges. Retain one following SDR byte.
- Tie CIA-B PA0 to its SP and PA1 to its CNT. Resolve port latches and
  shift register output on both nodes after each CIA-B write, SP first.
- The eighth rising CNT passes two E data edges before the synchronizer.
  The byte then qualifies at the next E sync and reaches SDR and ICR
  together at the second data edge from that sync, masked or enabled.
  A direction change discards a byte in transit but not its cause.
  [A500 photographs](../../../tools/conformance/cases/ports/README.md#cia-b-serial-photographs)
  bound the total for CIA-B. Applying it to the keyboard is an inference.
- Byte polling injects a completed SDR at the synchronizer. There masked
  completions set ICR bit 3 immediately, as in the UAE reference.
- Sample the mask at delivery. An ICR read clears visible causes
  and the IRQ latch. Pending transfers and queued Paula edges survive.
  Observe through `MachineController::cia_serial` and `pins` at settled
  cuts without introducing serial transitions into the CPU trace buffer.

For reference comparison only, a cold board may select byte polling
instead of the wire source. Share the buffered disk line service,
including during external sync hold, without advancing the raster. On
every sixteenth service, present one encoded byte if acknowledged.
The first byte is zero. Retain the same startup order and input queue.
Ending serial output clears the wait. After 64 field wraps without
acknowledgment, present a fresh zero and wait again. Preserve the divider
and outstanding acknowledgment on suspend. CIA-A owns SDR, ICR and
interrupt timing. Polls do not drive CNT or decrement external timers.

See the [input cases](../../../tools/conformance/cases/ports/README.md)
for independent reads, IRQ timing limits and divergent reference behavior.

### PAL OCS refresh strobes

Use the [cold and wrapped probes](../../../tools/conformance/cases/disk/README.md#interrupt-edges)
and [sync windows](../../../tools/conformance/cases/sync/README.md).
At the horizontal trigger, two CCK before the strobe slot, Agnus advances
the raster. A short field has 312 lines and a long field has 313. VPOSW
sets LOF and the high vertical bit. LACE alternates parity on wrap.
HSYNC ends at HP 35. VSYNC ends on line 5 at HP 18 in the short field
or 132 in the long field. HP is the Agnus counter before the bus slot
offset. VHPOSR uses a one-CCK read lookahead.

With no genlock source, external synchronization in BPLCON0 inhibits
new CIA sync edges after the two-CCK register delay. Finish the current
line and hold the beam at HP 0. Release starts a new horizontal phase.
Copper, display, disk grants and refresh use this phase. Master ticks,
E cycles, pending TOD transfers and spindle rotation continue throughout.

Cold power-on
clears the vertical blank and equalization latches. Line 25 still emits
STRVBL. After wrap, line 0 emits STRVBL, lines 1 through 8 emit STREQU,
lines 9 through 25 emit STRVBL and the remaining lines emit STRHOR.

Paula observes the transition from STRHOR to either vertical strobe. It
asserts VERTB one CCK later. Clearing INTREQ during blanking does not arm
a second interrupt. The next STRHOR arms the detector. Raster state,
detector state and the interrupt delay all survive suspension. The field
marker and the separately driven TOD pins do not generate VERTB.

### PAL OCS Copper

Agnus uses the same raster for refresh and [Copper comparisons](../../../tools/conformance/cases/copper/README.md).
The comparator samples the line before the horizontal trigger increments
it. Bit 7 of the vertical position always participates. Bit 15 of the
second instruction word bypasses the blitter busy input. WAIT rechecks
until satisfied. SKIP samples at the grant for the next instruction and
can suppress its MOVE without suppressing the two reads.

One DMACON latch gates disk, bitplane, Copper and Blitter requests. A Copper
address grant reserves a read one CCK later. At the PAL rollover the
extra read from address zero neither loads the instruction registers
nor advances the list pointer. A reload reads the old pointer before
installing COP1LC or COP2LC. Field wrap strobes COP1LC independently
of Paula's VERTB. Preserve pending grants, restart delay, the CPU chip
bus latch and both instruction words across suspension.

A MOVE presents its register strobe on the second data phase. The
68000 dispatch probe samples interrupt registers before a coincident
MOVE. The settled board view includes the new register value and Paula
delivers the corresponding IPL change one CCK later.

### PAL OCS bitplane DMA

Use the [cold playfield probes](../../../tools/conformance/cases/bitplanes/README.md).
The vertical DIW latch gates DDF start. Horizontal display clipping belongs
to Denise. Agnus compares the masked DDF start on the odd CCK and steps
through eight positions per fetch unit, including unused positions. The
stop comparator finishes the unit in progress and requests one final unit.
In high resolution that unit includes two groups of four positions.

Keep selection, address grant and RAM data one CCK apart. Grant samples
the physical pointer and, on the last word of the plane, its signed
odd or even modulo. It reserves the following data slot ahead of Copper
and Blitter. The RAM read updates the shared data latch, advances the
pointer modulo 512 KiB and blocks the CPU in that slot. Disabling DMA
leaves accepted transfers in flight. Preserve the staged register writes,
window latches, fetch position, outstanding selection and grant on restore.

### PAL OCS sprite DMA and mixing

The [sprite probes](../../../tools/conformance/cases/sprites/README.md)
use the same three bus stages as the playfield. Channel n has two
selection opportunities at raw Agnus positions 23 + 4n and 25 + 4n.
The last vertical count (311 short, 312 long) arms blanking. One CCK
later the internal gate inhibits sprite requests. The already selected
refresh strobe is still STRHOR. Line 0 starts the vertical strobe sequence
seen by Paula. Preserve this distinction across suspension. See the
[blitter contention probes](../../../tools/conformance/cases/blitter/README.md#sprite-dma-on-the-last-line).

Line 25 and the nine-bit vertical stop select POS and CTL. Stop wins
over start. An active channel selects DATA and DATB. The OCS bitplane
sequencer inhibits a selection or its subsequent grant even during an
unused plane position. A granted word retires independently of later
DMA enables. Preserve channel state, pending requests and grants across
state transfer.

Agnus uses the vertical parts of POS and CTL. Denise sees their horizontal
parts and the odd channel's attach bit. Route CPU, Copper and DMA writes
to the same inputs. DATA arms and CTL disarms the horizontal comparison.
A match captures both words. Output starts on the next Lores pixel and
continues for 16 pixels even in Hires. Keep the partial words and the
current pixel through suspend.

Collect collisions before sprite and playfield priority. CLXCON gates odd
channels and specifies enabled plane bits and their expected levels.
CLXDAT returns the accumulated matches with bit 15 set and clears the
latch on that read. A pin observation has no such side effect. At the
left DIW edge, compare the preceding sprite sample against zero. Keep
the normal comparison within the enabled display.

### PAL OCS playfield output

The [Denise probes](../../../tools/conformance/cases/denise/README.md)
exercise the chip path through the raw RGB output. Deliver a committed
Agnus word to the corresponding BPLxDAT input at the RAM strobe. The
CPU and Copper strobes reach the same latches. DIWSTRT, DIWSTOP and
BPLCON0 reach both chips. Denise owns the horizontal DIW comparison,
the shifters and palette. Agnus alone decides which memory words arrive.

A BPL1DAT strobe stages a group of up to six 16-bit words. The previous
group can still be shifting. Compare each BPLCON1 nibble separately
against the low horizontal counter bits. Load odd and even shifters
independently and shift most significant bit first. Hires consumes one
bit per dot, Lores one per two dots. Palette lookup happens at output.
Keep pending register strobes, both word groups, the partial shift,
window and HAM color in machine state.

The controller supplies a synchronous sink for reset, instruction and
scripted intervals. Each dot has an exclusive end tick and a 12-bit
$0RGB value before host conversion. Emit the previous dot before applying
a coincident new write. Continue to clock Denise even without a sink.
The sink, field buffer, projection and line doubling belong to the host.
Blanking and sync are outside this active-image comparison.

### PAL OCS Blitter

Use the [cold Blitter probes](../../../tools/conformance/cases/blitter/README.md)
for normal area operations and two-word line mode. BLTSIZE is strobed
one CCK before startup. The first accepted startup slot sets BZERO.
A disabled DMA channel can remain busy without progress. Disk, refresh,
bitplane and Copper reservations take precedence. The CPU may use internal
Blitter cycles. After three lost slots, make the next otherwise free
slot available to a waiting CPU unless BLTPRI is set.

Count the final logic step separately from the last D transfer. Publish
busy clear to DMACONR one CCK after the final step is granted and to
the Copper comparator one CCK later. Paula latches BLIT and updates
interrupt priority four CCK after the grant. A delayed D write does
not extend these signals. Preserve the prior source words, fill carry,
line error and texture, pending output, reservation and interrupt delay
in machine state. Chip RAM can change only on a committed D cycle.

### PAL OCS audio

Paula owns the four channel sequencers and its own copy of DMAEN and
AUDxEN. At the line strobe it hands Agnus one request per channel, `Next`
or `Reload`. Agnus owns the pointers. It grants raw positions 12, 14, 16
and 18 to channels 0 to 3 and transfers each word one CCK later, which
then strobes AUDxDAT. An idle slot stays free for the Copper, Blitter and
CPU. `Reload` copies the location as it stood one CCK before, so a
location write in the preceding CCK is too late. A strobe of AUDxDAT by
CPU, Copper or DMA takes the same path.

Clock the channels once per CCK, independent of the raster. AUDxDAT and
AUDxIR pass one input register. A transition raises its request in INTREQ
one CCK later. The [audio cases](../../../tools/conformance/cases/audio/README.md)
give the evidence. Preserve both registers, the running byte and a pending
request across suspension.

`Output::audio` reports the signed sample and the volume of a channel at
each change, with its tick. The initial level is zero. A modulator outputs
zero. Pulse width modulation, filters, mixing and resampling belong to the
host. An output may not block or call back into the board.

## PAL DD transfers

Drive selection latches the motor. The spindle advances while deselected.
A raw DD cell passes every seven CCK, most significant bit first.
An index wrap drives CIA-B FLAG. The deterministic ready interval
uses the lower bound of WinUAE's 18-field spin-up model. Media present
at cold reset begins with no pending disk change. An empty drive or a
live exchange asserts /CHNG. Only a selected step with media present
releases it after a change. /WPRO reflects the medium's write capability
independently. The drive has no file I/O.

Paula samples DKRD independently of motor selection. Accumulate transitions
through the closing tick of each receive window. FAST selects seven CCK,
slow mode fourteen. The divider runs at idle. A DMA start opens a new
window, dropping any incomplete pulse window while retaining shifted bits.
Arming, reloading and aborting do not reset the clock. The initial DKWD
grid is relative to power-on. Slow writes pair a blank raw cell with each
data cell. Disconnecting the medium prevents recording without stopping
the serializer. These are nominal digital rules. The hardware manual
specifies the rates. Divider phase and sub-cell sampling remain hypotheses.

DSKBYTR exposes equality as a level. DSKSYN records a new match through
the one-CCK request path. Writing DSKSYNC reevaluates the shift register
immediately. Acknowledging INTREQ leaves the comparison intact. Only
serial input can release the WORDSYNC gate. With no source the first
completed idle sample can qualify a match. Service it at the line trigger
or a DSKBYTR read, DSKLEN, DSKSYNC or ADKCON write, whichever comes first.
This approximates the observed WinUAE idle timing. Keep an undriven CIA-B
select at reset distinct from explicit deselection. A selected running
mechanism with no medium also has an idle data input.

For the [measured OCS cases](../../../tools/conformance/cases/disk/README.md),
the second enabled DSKLEN strobe starts DMA. Disabling DSKLEN aborts
without completing a block. WORDSYNC gates the serial path. A receive
word consumes a count at FIFO admission. With one word remaining and an
empty FIFO, completion precedes admission. A write moves the FIFO head
into the transmit shifter at the first cell and counts the last cell.

Agnus samples DMAL at horizontal slot zero. Reads use the trailing slots
and writes the leading slots. Grants at 6, 8 and 10 reserve the following
data phases at 7, 9 and 11. Only data phases occupy the shared RAM port.
Retire the pointer once per RAM strobe and wrap within Chip RAM. The
serial count and RAM pointer can advance separately. Block completion
schedules DSKBLK two CCK later. When the count is exhausted, a read
normally ends as the FIFO drains. In the last DMAL slot it also ends
with one word left after the transfer. No further grant follows for that
word (WinUAE 877cde8b disk.cpp `DSKDATR`, probe `syncwrap`). Media removal
leaves accepted FIFO words and granted RAM transfers intact.

### Buffered DD reads

The [optional buffered reader](machine.md#df0-media) models the digital
image timing observed in WinUAE 877cde8b. Use the same board ticks,
Agnus grants, Paula comparator, DMA counters and interrupt delays for
both readers. The nominal reader above remains the hardware hypothesis.

A line trigger or disk service register strobe closes the open interval.
Horizontal register coordinates start one CCK before the line trigger.
Line-to-line intervals still count exactly one line. Selection alone
does not close the interval. Outside DMA, apply the current selection
at service. During DMA also check whole DD periods from the previous
service edge. Consume complete windows on the old surface before a live
exchange. An unselected motor keeps turning and retains fractional time.
The undriven receiver counts only complete DD periods within each interval.
A selected stopped drive without DMA supplies no serial clock.

A selected motor start or STEP can shift transient bits into Paula.
The buffered clock owns its deterministic generator and the countdown
to the next disk service while external sync holds the raster. During
the hold, service the disk every PAL line period without advancing the
beam or generating a sync edge. Preserve both across machine restore.

At service, the spindle carries its fractional period. A new DMA start drops
that fraction. FAST advances one raw cell per period. Slow reads combine
a pair of cells and skip another cell if the second contains a transition.
This rule applies only to buffered image traversal.

For a declared index gap, the WinUAE 877cde8b image reader skips one to
three sample widths when the selected head reaches the even cell one
third of the way into that gap. The drive owns this angular advance.
No extra sample, time, index pulse or DMA request is produced. Use the
disk service's existing xorshift draw for the skip. Active DMA can sample
before service closes, so preview the draw without consuming it twice.
This deterministic variation belongs to the image model only.

Use the [DF0 probes](../../../tools/conformance/cases/disk/README.md#buffered-wordsync)
to distinguish these clocks. No execution path accepts a target position
or an interrupt timestamp from a reference.

## Ordering within a tick

The board holds the only `now`. Execute the following finite phases. Use a
frozen input image for each phase. Commit its resolved outputs together.
The bridge must submit requests before the affected P1. A callback after
P5 cannot retroactively request that tick. Do not repair a late callback by
moving the transfer to the next tick. Treat it as a CPU integration failure.
An effect may target a later phase or a future tick, never an earlier phase
of this tick. Chip iteration order cannot settle a race.

| Phase | Action |
| --- | --- |
| P0 · drive | Present due pin transitions, clock edges and external inputs. Order host changes on the same pin by accepted sequence. Reject late input and queue overflow. |
| P1 · request | Expose eligible requests and stable address, direction, width, byte enables and outgoing data. Decode selects from current wires. |
| P2 · grant | Resolve competing requests separately per occupied resource. Preserve outstanding reservations and exclude conflicts. |
| P3 · sample | Strobe due transfers including earlier grants. Latch read values from the phase input and capture write data. No side effects on a retry. |
| P4 · commit | Apply due latch changes, destructive read effects, memory writes, token retirement and scheduled device transitions exactly once. |
| P5 · observe | Resolve outputs such as IPL, deliver due CPU polls, acknowledge completed beats and emit timestamped observations. |

A pin with latency is scheduled for its actual later edge. A poll that sees
the prior IPL uses a latch captured before the transition. Model an earlier
sampling edge explicitly. Revisions must define a truth table for concurrent
sets and clears, or simultaneous register and DMA effects. Missing evidence
is an unresolved case. Never settle a collision by sorting device IDs.
Record both the sampled value and the resulting latch. Pure inspection uses
a separate peek interface. It cannot consume the CIA ICR, FIFO or bus state.

## Resources and transactions

A request identifies its master, transaction, beat, earliest issue time,
address, operation, lanes, width and function (instruction, data or interrupt
acknowledge). Decode once per physical address phase and hold the selected
route per the protocol. Preserve the full logical CPU address for faults.
Mask external pins at the bus boundary. Split accesses using the selected
port's width and alignment rules. Let the CPU define legal transfers and
fault sequencing. Never implement an unaligned or partial I/O access by
reading and writing a wider side-effectful register.

| Route | Authority and cost |
| --- | --- |
| Chip RAM and custom bus | Agnus/Alice grants occupied chip phases from its revision-specific slot logic. Include refresh, display, sprite, audio, disk, Copper, Blitter and CPU. Test blitter priority and CPU starvation rules. |
| ROM, slow RAM and expansion | Gary/Gayle and actual board wiring specify selects, shared resources and termination. Slow RAM can consume chip bus time without being addressable by DMA. Never assume every non-Chip target is independent. |
| CIA | Board decode plus E-clock qualification and lane wiring. Propagate waits while other devices keep running. |
| CPU internal or cache hit | CPU advances to its next exposed edge. No external grant for a hit. Misses issue real bus beats. |

A request can wait through any number of opportunities. Keep its identity
stable. A grant reserves the required phases until completion or an explicit
abort. For coupled resources the board intersects eligible windows before
committing reservations. Agnus remains the sole chip grant authority.
A pipelined address phase may coexist with a previous data phase only when
the resource map allows it. A strobe, acknowledgement, pointer update and
interrupt may each have a different timestamp. Preserve those distinctions
across a line, fault, reset or suspension. Define cancellation for each reset
source. A completed write is never repeated or rolled back by a later fault.

### Boundary fixture

Synthetic protocol test with an artificial line edge at tick 800 and a single
exclusive port. The test responder delays data by eight ticks and holds the
port through the data tick. Offers occur every eight ticks. This is deliberately
independent of real disk slot positions.

| Tick | Expected events |
| --- | --- |
| 792 | DMA D0 and CPU C0 request. D0 wins. Reserve one FIFO word. |
| 800 | Line edge. C0 still waits. D0 writes one word at P4 and releases the port. |
| 808 | C0 wins. The new address phase must observe the retired D0. |
| 816 | C0 reads the written value and finishes once. |

Vary the line edge by one tick, remove D0, insert a reset before data and
restore a scripted cut after tick 792. A reset that cancels D0 must leave
RAM untouched. A line edge alone cannot cancel it. A real-chip companion
probe must establish actual grant eligibility and propagation independently.

## CPU interface

The original port was the [interpreter port](https://github.com/metaneutrons/m68k-rs/blob/17a68aa372b58ccf168cbe6d098a27b25d2c86d9/src/core/memory.rs).
The [M2 adapter](../../../tools/conformance/references/README.md) uses
the fork's separate 68000 prefetch and sequential EC020 advance callbacks.
The interpreter owns decoding. The adapter owns the experimental EC020
instruction port until more interpreter edges have been qualified.
Its `AddressBus` callbacks are synchronous. `step_with_hle_handler` is an
instruction entry point. Do not assume it can yield at arbitrary ticks.

Split mutable ownership into CPU and board fabric for the duration of a
step. The adapter borrows only the fabric. The CPU exposes internal progress
up to a request, access kind, poll or completion. The fabric advances all
other devices to that point, waits for completion while servicing other
masters and returns data, elapsed waits or fault details. The CPU accounts
for any overlap using its pipeline state. The board may never call the CPU
recursively. Latch pin changes in the fabric until their defined sample.

The minimum information flow is shown below. These are semantic events,
not a claim that the existing interpreter implements each callback.

```text
CPU -> fabric   internal progress to next visible edge
CPU -> fabric   transfer(id, kind, address, width, lanes, data)
fabric -> CPU   completion(id, sampled data or fault, elapsed wait)
CPU -> fabric   poll(edge, fresh or held)
fabric -> CPU   sampled level or no new sample
CPU -> fabric   end of step with accounted elapsed interval
```

A poll that falls inside a transfer must be declared before advancing past
it or taken from an explicitly timed latch. A step may repeat any supported
sequence of transfers and polls. No one-to-one mapping between steps and
bus operations is assumed.

Use one monotonic cursor for elapsed time. The adapter must state whether
each callback includes fixed bus duration. Count only the interval not yet
advanced. Never append a nominal instruction total after charging transfers.
For example, four internal ticks plus an eight-tick beat stalled by eight
ticks plus four internal ticks end at tick 24 from origin zero. A reported
nominal cost of 16 is a cross-check. It cannot place the beat.

`sampled_ipl()` returns the latched value. `None` preserves a pending level,
`Some(0)` explicitly clears it. Test held samples, fresh internal polls, STOP
wake-up and acknowledge separately. Require explicit evidence for EC020
prefetch, cache hits, split cycles and internal overlap. If the callback
stream omits a required edge, stop qualification and propose the smallest
CPU-side change. Never derive missing bus times from a board opcode table.

## Fences

A fence is after P5, outside the interpreter call, with all work due through
that tick committed and the next unprocessed instant known. A pending future
DMA beat is legal. A live Rust call stack is not serializable. A scripted
requester can expose every tick. An instruction-step adapter exposes only
settled returns. On guest STOP or HALT the board must still yield fences
without waiting for a future interrupt.

`run_until(t)` requests the first reachable fence at or after `t`. Return
the actual tick, reason and consumed input horizon. A trace marker at `t`
is exact even if the return is later. Queue inputs ahead of execution.
Resume from the reported cut. Compare runs at common fences and compare raw
event prefixes at exact requested ticks. Never promise a mid-instruction
snapshot. A potentially unbounded synchronous wait or insufficient output
capacity needs a bounded continuation or an explicit unsupported profile
before execution. Never inject a guest timeout for host convenience.

The simple scheduler visits every tick. A faster implementation may skip only
to the minimum proven next event across CPU, clocks, devices, reservations,
input, observation and the requested limit. Advance all residues consistently.
Prove equality against the simple path with skipping disabled.
