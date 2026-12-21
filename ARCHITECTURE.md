# Emulator architecture

`crates/rumiga-core/src/emulator.rs` owns the machine. `run_frame` drives
`run_scanline`. CPU instructions from `m68k` access the address bus in
`memory.rs`. The emulator dispatches recorded custom-register writes,
updates interrupt state and advances devices. `playfield.rs` renders the
line using the palette changes recorded for it.

The CPU currently runs against a scanline budget. Copper, DMA, interrupts
and CPU accesses do not yet share a cycle-accurate bus scheduler. Compare
observable events against a reference before replacing this loop.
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

The interactive desktop processes commands between frames. While suspended
it refreshes the last window image and stops guest input and network pumping.
Reset, media and configuration requests wait for resume. The latest request
per drive or setting wins. These pending host commands stay outside snapshots.
Closing the window detaches the session for host cleanup. The legacy REST
start and stop routes still alias resume and pause.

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
Incompatible changes to this desktop schema require a new version. Tests
pin the stock A500 layout and populated A500 and A1200 images.
This is a Rumiga-specific format and cannot import UAE save states.
