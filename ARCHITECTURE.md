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

## Suspending a machine

The owner can call `Emulator::suspend(self)` after an instruction, scanline
or frame returns. This consumes the machine without executing more cycles.
Only `SuspendedMachine::resume(self)` returns a runnable emulator. Both calls
work with `no_std`. The external owner must also pause input, audio output and
network pumps. A snapshot cannot recreate a host socket or rewind a peer.

With `std`, the stopped machine supplies `to_bytes()` and
`SuspendedMachine::from_bytes(&image)`. The [desktop adapter](desktop/src/lib.rs)
adds atomic file replacement and loading. A failed save leaves the caller in
possession of the paused machine. Decode and validate the replacement before
dropping the original.

```rust
let paused = emulator.suspend();
rumiga_desktop::save_state(path, &paused)?;
let mut restored = rumiga_desktop::load_state(path)?.resume();
restored.run_frame();
```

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
payload in declaration order follows. The final little-endian CRC32 covers
header and payload and detects accidental corruption. It provides no
authentication or encryption. Images are buffered in memory. The entire
payload must fit in 4 GiB minus one byte, including mounted images.
An incompatible change to field order, types, enum variants or fixed array
dimensions requires a new version. The stock A500 layout is pinned by a test.
This is a Rumiga-specific format and cannot import UAE save states.
