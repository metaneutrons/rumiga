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
