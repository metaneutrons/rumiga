# Machine configuration and continuation

Proposed behavioral contract. Operation names describe responsibilities.
Exact Rust signatures depend on the portable storage and CPU experiments.

## Catalog

A full desktop binary contains every qualified population. A reduced build
may omit devices. The same catalog drives capability discovery, validation,
construction and the test matrix. Features select code availability only.
A machine selection is always a runtime value. Adding an implementation of a
new chip requires a build. Selecting an installed revision does not.

| Preset | CPU and external address pins | Chip families | Chip / slow RAM | Glue |
| --- | --- | --- | --- | --- |
| A500 PAL stock | 68000, 24 | OCS Agnus and Denise, Paula | 512 KiB / none | Gary |
| A500 PAL expanded | same | same | 512 KiB / 512 KiB | Gary |
| A600 PAL | 68000, 24 | ECS Agnus and Denise, Paula | 1 MiB / none | Gayle |
| A1200 PAL | 68EC020, 24 | Alice and Lisa, Paula | 2 MiB / none | Gayle |

Each starts with two 8520s and one internal DD drive. Unlisted slots are
empty. These are proposed populations, not a declaration that all revisions
are interchangeable. Before enabling a preset, bind concrete revision IDs,
reset straps, oscillator ratios, supported ROM geometry, decode lines, bus
widths, overlays and mirrors to a tested board descriptor. Board wiring and
socket constraints belong to the board. Revision-specific latch behavior
belongs to the device. Never branch on a preset name inside a device.

## Admission

1. The host resolves a preset and explicit overrides to a typed `MachineConfig`.
   Example request in descriptive notation only
   ```text
   preset = A500PalStock
   expansion = SlowRam512KiB
   kickstart = ContentId(K)
   df0 = Empty
   ```
   Configuration syntax and local paths stay in the host. A preset is sugar.
   Equivalent expanded requests must produce the same identity.
2. `catalog.resolve` builds one immutable `ValidatedBoard`. Check socket
   compatibility, required and exclusive parts, clocks, chip access, RAM
   alignment, mirrors, bus termination and ROM mapping. Reject duplicate
   claims except explicitly wired aliases and fan-out. The 512 KiB slow RAM
   expansion must leave the DMA-visible Chip bank unchanged. Reject unsupported RAM
   geometry, an EC020 in the stock A500 socket or Lisa without Alice.
3. Distinguish invalid combinations, valid but unimplemented revisions,
   capabilities omitted from this build, missing or wrong immutable content,
   and insufficient storage. Return the offending field and constraint.
   Never substitute a similar model or guess a ROM's timing from its digest.
4. `prepare` binds verified immutable bytes and reserves all storage for a
   fresh board. Provide a checked size/alignment estimate including RAM, media
   overlays, output capacity, input queue and device scratch. Keep actual
   identities as canonical typed values, including all resolved options and
   the hardware semantics revision. A host digest can index this identity.
   Never use a Rust memory layout, preset label or unspecified hash as identity.

Start qualification with 256 KiB A500 and 512 KiB A600/A1200 ROM inputs.
As a negative example, a 512 KiB input on a descriptor wired only for
256 KiB must fail geometry validation before the controller receives it.
Support larger ROMs through explicit wiring and mirror tests.

The host verifies content against a stable digest and length before handing
off immutable data. The core checks geometry and matching identities. Loaded
media are mutable session state. Ejecting DF0 changes the medium, while
removing the drive changes the topology.

### DF0 media

The PAL DD population accepts 160 interleaved surfaces of 6334 big-endian
MFM words each, 2,026,880 bytes in total. The host prepares track data.
Protected media share immutable storage. Each writable surface set needs
one exclusive buffer and another of the same size for a snapshot.
`copy_with_disk` checks both capacities before copying RAM or media.

Cold media start at the index unless the host sets an initial cell via
`Prepared::set_disk_cell` after attaching the disk. Valid cells range from
0 through 101343. An invalid position leaves the previous angle intact.
The running controller has no angle setter. A snapshot retains spindle
position and fraction, receiver phase, any pending transition and both
serial shifts. Restoring it does not repeat cold initialization.

The default reader uses the spindle clock. The ccontrolled builder also accepts
`Prepared::with_buffered_dd(seed)` to reproduce the PAL image reader's
[service timing](bus.md#buffered-dd-reads). This choice covers the entire
run. The seed initializes the transient generator independently of the
angular position. The service interval, sample countdown and generator
state travel with the machine through suspension and restore.

A host encoding a sector image may identify a leading index gap in MFM
words on every track. This metadata travels with the medium through
ejection and copying. Raw media default to no declared gap. Only buffered
reads use this information. Never infer a gap by inspecting guest data.

`insert` returns the proposed medium on failure. `eject` hands the caller
the entire surface at the current fence. A scheduled `Input::Eject`
disconnects the disk at its tick before a coincident cell edge. The state
retains the detached surface until collection through `eject`. The occupied
slot rejects reinsertion until collection. An outstanding eject prevents
an immediate eject from racing a later insertion. Dirty data block board
replacement in either state. Stopping returns the complete state. The host
decides when and how to persist a returned surface.

## Session protocol

`MachineController` serializes mutating commands. Calls apply at a settled
[fence](bus.md#fences). A request made while executing takes effect at the
next returned fence. Include the session generation and actual tick in the
reply. A new generation rejects delayed commands from the previous session.

| From | Operation | To | Effect |
| --- | --- | --- | --- |
| Stopped | start(prepared) | Running | Install a fresh board at the defined power-on origin. |
| Running | suspend | Suspended | Freeze CPU, DMA, clocks, inputs and outputs after the reported cut. |
| Suspended | capture | Suspended | Borrow a consistent state or copy into caller storage. No advancement. |
| Suspended | resume | Running | Continue at the next unprocessed instant. |
| Running or Suspended | stop(disposition) | Stopped | Release the session after dirty data is accounted for. |
| Running or Suspended | replace(prepared, disposition) | Running | Atomically install the cold board, even for an identical profile. |
| Any | restore(prepared state, disposition) | Suspended | Install a validated continuation with its own board and time. |
| Running | reset(source) | Running | Drive specified reset lines for their defined duration. Time continues. |

Reject all other transitions without mutation. Stopped has no live board.
A guest STOP or HALT is CPU state within a running machine. The RESET
instruction, external reset and cold power-on have distinct line effects.
Test which RAM and latches survive each source. A paused host may still read
state. It may queue an input for a future tick, never apply it retroactively.

### Safe replacement

Prepare beside the live machine. At a fence freeze the old board and return
a generation-bound ticket identifying dirty media and their revisions. The
host can persist them and acknowledge that exact ticket, retain their owned
contents, cancel, or explicitly authorize discard. An active ticket excludes
other mutations. On cancellation or failed persistence release the ticket,
retain the old state and previous run mode at that cut. Elapsed guest time
before the cut is real. Commit is an infallible ownership swap after all
fallible work. Invalidate old scheduled inputs, output buffers and handles.
A restored session keeps its recorded future inputs with the new generation.
Host audio queues must be drained or dropped at a switch.

A constrained host unable to hold both boards gets a capacity error. It may
explicitly save and stop before a separate start. Never silently destroy a
live board to reclaim storage. Apply the same dirty-data rule to ejection
and swaps. Pin-level changes such as motor spin-down follow device timing.

## State boundary

`MachineState` is the complete typed continuation. Device state is owned by
its device and composed by the board. Provide read-only views and checked
reconstruction via device constructors. Restore into separate storage before
activation. No host codec may write private latches directly.

- Include resolved hardware and revision identities, ROM and medium identities,
  all writable memory and media deltas, drive head and bit phase, FIFO contents,
  chip and CPU latches, prefetch/cache, exceptions and sampled IPL.
- Include current tick, oscillator residues, next edges, beam, pending bus
  tokens and delayed effects, interrupt propagation, next ordering counters,
  external pin levels and future inputs. Preserve partial pixel and audio
  generation. Regenerate only caches proven to have no hardware effect.
- Exclude wall clocks, handles, host generation, diagnostics and delivered
  output. A sink receives completed output through the fence exactly once.
  A host that needs a seamless display owns its previously presented pixels.
- Validate revision support, required immutable bytes, bounded sizes,
  event order, references to live requests, FIFO indices and cross-device
  invariants before swapping. Reject past events and duplicate commits.
  No implicit migration or partial restore.

The host owns the first persistent envelope (version 1), format selection,
bounded decoding, integrity checks, file replacement and all I/O. It may
embed permitted bytes or resolve them by content ID. A different active
board is fine if the stored board can be reconstructed. A missing dependency
leaves the active board intact. The core has no serialization dependency.
