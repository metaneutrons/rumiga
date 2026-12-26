# Emulator architecture

`crates/rumiga-core/src/emulator.rs` owns the machine. `run_frame` drives
`run_scanline`. CPU instructions from `m68k` access the address bus in
`memory.rs`. The emulator dispatches recorded custom-register writes,
updates interrupt state and advances devices. `playfield.rs` renders the
line using the palette changes recorded for it.

On the A500 the CPU bus retains the last word transferred, including
prefetches. Byte transfers drive both lanes. An unclaimed read samples this
value, or zero if the instruction runs from ROM. A stock A1200 follows the same
rule, except that its empty Zorro configuration window reads `$FF`. Installed
slow RAM shadows the corresponding custom register mirrors, and an active Zorro
board takes precedence over a floating slot.

The CPU runs against a scanline budget. Each PAL line advances raster time
by 454 CPU clocks. An instruction can finish beyond that boundary. The
machine charges those clocks to the next line before issuing another
instruction. The LOF latch adds one line to a field. It starts clear and
changes on writes to `VPOSW` or at wrap when `BPLCON0.LACE` is set.
`run_frame_observed` lets the host sample the CPU before each step without
performing a bus transfer.

The [A500 CPU bus](crates/rumiga-core/src/memory/cpu_bus.rs) timestamps
each word transfer using the 68000 prefetch and internal cycle hooks. The
first dispatch follows eight clocks of reset prefetch. The bus charges
waits for CIA accesses and the strobe and refresh slots on the chip bus.
CPU reads of the beam registers sample at the data cycle. With external
sync selected and no incoming signal, readback holds its value until
`BPLCON0.ERSY` clears. This latch is part of the desktop v1 image.

The CIA timers advance every ten CPU clocks, including while the CPU is
stopped. Timer rescheduling and the field boundary change the phase used
for CIA bus waits, including transfers within the instruction spanning VSync.
A masked CIA event reaches INTREQ after 15 CPU clocks and the CPU interrupt
pins six clocks later. The timed 68000 bus samples IPL on the instruction's
poll cycle. The CPU retains that sample across instructions and scanlines
until the next poll. Untaken conditional branches except the $FF encoding
skip the poll in the FS-UAE timing model. STOP polls the live pins after
eight CPU clocks and every four clocks thereafter. A poll interval that
crosses HSYNC uses the same saved CPU lead as a running instruction.
Wake-up starts exception entry directly, without an opcode fetch.
VERTB follows line zero by one colour clock, with the same six-clock
delay to the CPU pins. When a CPU step spans the field boundary, it can
already sample the new interrupt. The VSync event slot carries an
unacknowledged edge to line zero while preserving the boundary sample.
The end of vertical sync clocks CIA-A TOD on line 5
(PAL) or 6 (NTSC), including during STOP. ERSY without a sync source
suppresses this pulse. TOD counters start on a low-byte write and stop on
a high-byte write. A matching low-byte write or tick sets the ICR alarm
bit even when masked. CIA-A receives keyboard power-up and key bytes
every 16 lines when ready. A falling CRA serial-direction bit acknowledges
the transfer. Unacknowledged bytes repeat after 64 fields.

The Copper fetches on alternate colour clocks. CPU transfers and STOP
advance the same sequence of DMA slots. For a transfer crossing HSYNC,
the CPU checks the following line's Copper and display slots on a copy
of the device state. The scanline runner commits the register writes and
fetches once. A Copper MOVE takes effect on its
second fetch. VBlank arms the list restart. The active pointer changes on DMA
service. WAIT and SKIP use a free slot before comparing the beam and
also test blitter completion when BFD is clear.
An OCS MOVE below $80 stops the list until the next strobe. Setting
COPCON.CDANG lowers the limit to $40.

BLTSIZE arms an operation. Both blitter and master DMA must be enabled
for it to advance. The blitter processes one area word or line pixel at
a time and preserves its pipeline when DMA is paused. The CPU and
blitter share the same strobe, refresh, bitplane, sprite and Copper reservations.
For CPU priority, a reserved slot counts against an area blit only
when it blocks a transfer. In line mode a blocked idle phase also counts.
Area blits with a destination keep the final write pending for an idle
slot and a D slot after BUSY clears. The busy and zero flags feed
DMACONR. Desktop v1 stores the pending write, shifter and
timing state, Copper phase and keyboard handshake.

On the timed A500 bus the eight sprite channels fetch two words each
in odd slots 21 through 51. The line before visible output and each
vertical stop fetch position and control. Active lines fetch pixel data.
The renderer consumes the latched words without advancing the pointer.

The [bitplane fetch schedule](crates/rumiga-core/src/playfield/dma.rs)
drives contention and chip RAM reads for OCS and AGA. It covers up to
six lores or four hires planes on OCS and up to eight planes on AGA,
subject to fetch width and resolution. AGA FMODE selects the words
presented by a transfer separately from the pointer increment. Each
plane adds its signed modulo on its last fetch. Unsupported combinations
retain the untimed fallback.

A priority blit can hold the CPU across several scanlines. The core
records the overwritten chip RAM words and write clocks until the raster
catches up. Bitplanes, sprites and Copper need the word visible at their
own bus slot, including when predicting the next line's reservations.

The [display mixer](crates/rumiga-core/src/playfield/mixer.rs) samples
BPLCON0/2/3/4 changes along the beam. A register write can affect DMA,
palette access and pixel output at different times. COLOR writes latch
their bank and nibble selection on the bus. AGA RDRAM reads include
pending writes without moving the renderer forward. Shifter and window
positions use 35 ns units before sampling at hires resolution. The last
30 output pixels overlap the next line. Desktop v1 preserves their color
sources, including half-bright and sprite-bank selection, in the existing
30-word field. The line's transient control table stays in the core.

The [collision detector](crates/rumiga-core/src/playfield/collision.rs) shares
the renderer's walk along the line. Reading `CLXDAT` or writing `CLXCON` first
evaluates the pixels up to the beam. The renderer evaluates the rest of the
line. Desktop v1 stores the masks and pending bits as an optional last field,
so older snapshots still load. CPUs without a timed raster see whole lines.

[Paula](crates/rumiga-core/src/audio/dma.rs) has one state machine for DMA,
manual playback and `ADKCON` modulation, clocked with the chip bus. CPU and
Copper writes reach it at their bus slot. Whenever the level of a channel
changes, it appends the clock and the new level to a log. After a frame
[`render_audio`](crates/rumiga-core/src/audio/output.rs) turns this log into
filtered 44.1 kHz stereo. Hosts that need no sound skip the call, and the next
frame drops the log. Snapshots do not contain it.

The [desktop adapter](crates/rumiga-platform-desktop/src/audio.rs) queues 50 ms
of sound and resamples it to the rate of the device. Host and device clocks
drift apart, so the adapter changes the speed by up to 0.5 percent to hold the
queue level. The queue runs empty while the machine is suspended, and playback
fades out and in again. Without a usable device the emulator runs silently.

[Timing tests](crates/rumiga-core/tests/cia_timing.rs) exercise CPU writes
on either side of a fetch, Copper pointer collisions, DMA restart and
changes to DDFSTOP and BPL1MOD. [Raster tests](crates/rumiga-core/src/emulator/scanline/raster_tests.rs)
cover late priority writes, palette readback and DMA during CPU stalls.
Mid-line resolution changes, individual blitter accesses and instructions
spanning scanlines remain approximate. The private PAL replays do not
establish NTSC timing or physical SHRES sampling.

The framebuffer starts after vertical blanking at PAL line 26 or NTSC
line 21. The display window gates the picture inside this raster. Hidden
lines can still advance bitplane pointers and apply modulos. Automatic
desktop views use the visible intersection computed by the core.

The framebuffer holds one field. `Emulator::interlaced_row` tells which row of
each pair an interlaced field fills. The desktop keeps the previous field and
combines both when it doubles lines.

`step_instruction` is useful for CPU tests. It cannot certify machine timing.

`rumiga-platform` defines the platform boundary. The stock core builds
with `std` or `no_std` plus an allocator. `m68000` is a test reference.
Desktop capture, firmware, web services and host networking are outside the
default package set.

## Machine lifecycle

[`MachineController`](crates/rumiga-core/src/controller.rs) owns a single session.
Its `MachineStatus` describes the host lifecycle independently of the 68000
`STOP` instruction. The controller has no clock, thread or file access.

| Status | Available access | Transitions |
| --- | --- | --- |
| `Stopped` | No machine | `start(config)` creates a fresh running machine |
| `Running` | `running_mut()` for input, instructions, scanlines or frames | `suspend()` freezes the session, `stop()` detaches it |
| `Suspended` | `suspended()` for read-only inspection or saving | `resume()` restores execution access, `stop()` detaches the frozen session |

`new()` starts empty. `MachineController::from(emulator)` takes over a prepared
machine. `MachineController::from(paused)` attaches a suspended session without
running it. Starting an occupied controller returns `None` and preserves the
session. Repeated suspend or resume requests leave the machine at the same
boundary. All such requests on an empty controller return `None`.

`stop()` returns the complete `SuspendedMachine` once, including dirty media.
The host can save it, attach it to another controller or dispose of it.
The next `start` creates an independent machine. Only `resume` continues the
attached session. Neither transition executes guest instructions.

## Desktop control and media

The interactive desktop applies commands on the emulation thread between
frames. HTTP handlers wait for the outcome. Both the status endpoint and
the support bundle expose `lifecycle` as `Running`, `Suspended` or `Stopped`.
The legacy `running` flag is true only in `Running`. The host window and
REST server remain responsive while guest execution is inactive.

| POST under `/api/machine/` | Accepted from | Effect |
| --- | --- | --- |
| `pause` | Running or Suspended | Freeze and keep the last display |
| `resume` | Suspended or Running | Continue the attached session |
| `stop` | Running or Suspended | Finalize host outputs, release the machine and clear the display |
| `start` | Stopped | Cold boot with the launch hardware and ROM, configured media and runtime settings |
| `reset` | Running or Suspended | Reset the CPU, deferred while suspended |

Invalid transitions return HTTP 409. A failed boot leaves the controller
stopped. A failed writeback leaves the session in its previous lifecycle
with its media attached. Files are replaced atomically one at a time.
An error on a later file cannot undo earlier writes.

While suspended, device commands return HTTP 202. The desktop applies the
latest request per drive or setting on resume and discards queued changes on
stop. The queue stays outside snapshots. While stopped, floppy selection and
runtime settings apply to the next start. Use the floppy endpoints to change
images. Hardware, ROM and HDF path and policy come from the desktop launch
arguments. PUT requests that try to change these fields return HTTP 409.

The desktop writes back dirty ADF images before eject, replacement or stop.
The core releases the image and its cached track while retaining the drive,
motor and cylinder. The next cold boot rereads mounted disks. HDF writeback
still requires explicit opt-in. The host gives later CPU traces, input
recordings and HDF snapshots separate numbered paths such as `boot.trace.2`.
Stopping does not create a machine state file.

## Suspending a machine

The owner can call `Emulator::suspend(self)` after an instruction, scanline
or frame returns. This consumes the machine without executing more cycles.
The core owns [`MachineState`](crates/rumiga-core/src/state.rs) and validates
it on restore. Both `std` and `no_std` support the same typed API. The external
owner must pause input, audio output and network pumps. A snapshot cannot
recreate a host socket or rewind a peer.

```rust
let paused = emulator.suspend();
let state = paused.snapshot();
let restored = Emulator::restore(state)?;
let original = paused.resume();
```

`snapshot()` creates an independent copy including RAM and disk images.
`state()` borrows the frozen state. `into_state()` transfers ownership without
copying media. Only the original paused session keeps its trace sink and
scratch buffers. Restoring detached state starts with fresh scratch buffers
and no host resources.

## Saving and loading through the desktop

The dashboard and Machine page share a **Machine states** panel. A name
selects a private `<name>.rumiga-state` file directly under `--storage-root`
(default `./rumiga-media`). Keep the directory trusted. State files cannot
be uploaded or deleted through the generic media endpoints. Names start
with an ASCII letter or digit and contain up to 64 ASCII letters, digits,
underscores or hyphens. The API accepts no host paths or raw images.

| Request | JSON body | Result |
| --- | --- | --- |
| `GET /api/machine/states` | None | Entries with `name`, byte `size` and `modified_unix_ms`, newest first |
| `POST /api/machine/state/save` | `{"name":"intro","overwrite":false}` | Save at a frame boundary and preserve Running or Suspended |
| `POST /api/machine/state/load` | `{"name":"intro"}` | Replace the session and show the saved frame in Suspended |

A save blocks guest execution during encoding and atomic file replacement.
Saving from Stopped or reusing a name without explicit `overwrite: true`
returns HTTP 409. Loading works from any lifecycle. A missing file returns
404, an invalid image 422 and an incompatible desktop profile 409. Use the
same CPU, memory, chipset decoding, video standard, ROM and network settings
as the original session. Host network connections cannot be restored.

The desktop validates the replacement and prepares its display before
finalizing the outgoing session. A failure keeps the old machine and its
pending commands. A successful load clears those commands and host input
history. Resume explicitly to continue. Embedded floppy and hardfile images
have no writeback paths. Save another state to preserve changes before eject,
stop or another load. Newly inserted host images retain normal writeback.
A subsequent cold boot uses the host media selection from before the load.

## Desktop state files

The [desktop adapter](desktop/src/lib.rs) owns encoding, versioning, checksums
and atomic file replacement. It reads `paused.state()` directly. A failed
save leaves the caller in possession of the paused machine. Decode and
validate the replacement before dropping the original.

```rust
let mut controller = MachineController::from(emulator);
rumiga_desktop::save_state(path, controller.suspend().unwrap())?;
let mut restored = MachineController::from(rumiga_desktop::load_state(path)?);
restored.resume().unwrap().run_frame();
```

Other hosts can choose their own representation. The desktop also exposes
`encode_state(&MachineState)` and `decode_state(&bytes)` for in-memory images.
The latter returns a validated, suspended machine.

The image contains the CPU, RAM, ROM, chips, beam, pending writes, scheduler,
input queues, replay cursor, recorder, audio filters, framebuffer, emulated
network queues and complete mounted media including dirty data and pending
DMA. Keep `*.rumiga-state` private. Trace sinks are flushed on suspend and
retained for in-memory resume only. Reattach host transports after loading.
Allocation capacities and per-line scratch buffers are rebuilt on demand.
The state, frame and media digests sample selected values for comparisons.
They cannot reconstruct the machine.

Use trusted local files. Rumiga v1 begins with `RUMIGAST`, a little-endian
16-bit version and a little-endian 32-bit payload length. A MessagePack
payload in [desktop v1 field order](desktop/src/state/v1/mod.rs) follows. The final little-endian CRC32 covers
header and payload and detects accidental corruption. It provides no
authentication or encryption. Images are buffered in memory. The entire
payload must fit in 4 GiB minus one byte, including mounted images.
The v1 layout targets the m68k 0.19 interpreter. The host saves the two-word
prefetch queue, pending bus and exception state, raw 80-bit FP registers,
address translation caches and pipeline timing at instruction boundaries.
Version 1 also includes the data bus, CPU clocks carried into the next
scanline, long-field latch, CIA bus phase, timer startup delays, TOD run
state, Copper comparison delay and pending CIA interrupt delays. Earlier development images, including the
m68k 0.1.5 layout, are incompatible. Tests pin the stock A500
layout and populated A500 and A1200 images.
This is a Rumiga-specific format and cannot import UAE save states.
