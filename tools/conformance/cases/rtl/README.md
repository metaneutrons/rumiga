# CIA and Paula against Minimig RTL

This device probe drives the [Rust chips](../../src/rtl.rs) and a
[SystemVerilog bench](bench.sv) from one fixed sequence. The RTL is
[Minimig-AGA for MiSTer at 0173cfa67cb8](https://github.com/MiSTer-devel/Minimig-AGA_MiSTer/tree/0173cfa67cb8f59e8bc6a2e51c78b99d80cb4bd3/rtl).
The [Rust runner](../../examples/minimig/main.rs) pins the stimulus and raw
RTL recording. Its [simulator adapter](../../examples/minimig/simulator.rs)
pins the full revision and SHA-256 of each unmodified module.
Only `cia_timerd`, `cia_int` and `paula_intcontroller` are instantiated.
This is digital simulation. It measures neither a physical 8520 nor the
whole Minimig board. CPU acceptance, serial shifting, the keyboard MCU,
the DDRA latch and the sync generator are outside the comparison.

## Reproduce from the workspace root

The Rust suite checks command boundaries against [the RTL fixture](checkpoints.txt).
It also checks transient differences, invalid streams and source integrity.
These tests need no HDL simulator, external sources or private media.

```sh
cargo test --locked --test rtl
cargo test --locked --example minimig
```

For live simulation install Icarus Verilog (`iverilog` and `vvp`, measured
with 13.0). The first command uses curl to fetch the pinned sources into
`target/rtl/<revision>/`. Substitute `--source /path/to/rtl` to use local
files of the same identity. Subsequent runs use the cache by default.

```sh
cargo run --locked --example minimig -- --fetch --keep
cargo run --locked --example minimig
cargo run --locked --example minimig -- --checkpoints-only
```

To replay a recording against the current Rust chips, set `RUN_DIR` to the
directory printed by `--keep`. Replay verifies the
stimulus and recording hashes and the frozen fixture. It uses the same
[comparator](../../src/rtl/comparison.rs) as a live run. It does not invoke
Icarus or repeat the simulator reset and determinism checks.

```sh
cargo run --locked --example minimig -- --replay "$RUN_DIR/minimig.txt"
```

The default comparison returns **1** for any differing edge, including a
transient that later disappears. With `--checkpoints-only` the same report
appears and only command boundaries affect the verdict. Exit **0** means agreement for the
selected observations. Exit **2** indicates invalid evidence or a setup
failure, including missing sources, unknown bits, a changed capture or a
stale fixture. Each side must repeat byte for byte in a live run. The RTL
also runs with reversed case order to detect state leaking across resets. There is no
alignment search, timing tolerance or automatic fixture update.

## Clock and observations

Each case starts with a fresh Rust CIA and Paula and three synchronous
reset edges in RTL. Tick 4 is the first enabled 7 MHz edge after reset.
Each subsequent edge spans four board ticks. All three RTL modules gate
sequential updates with `clk7_en`, held high for each simulated edge.
The Rust driver advances four master ticks, applies the scheduled access
and routes CIA IRQ to PORTS or EXTER. The RTL samples the same stimulus
on the rising edge. A TOD pulse here enters Rumiga before its internal
sync delay and Minimig directly at the counter input. A serial event
means byte completion in Rumiga and a pulse at the RTL ICR's SER input.
These boundaries explain why identical stimuli need not give identical
edge times. Do not calibrate a board delay from this comparison alone.
Minimig has no serial receiver behind SER. Its `ciaa.v` derives that pulse
from `kms_level`, a complete key code delivered by the host, and ignores
CNT for SDR. `ciab.v` ties SER low. The RTL therefore contains no
measurement of the delay from the eighth CNT edge to ICR.

With `--keep`, the printed directory contains the following text streams.

- `vectors.txt` supplies only decimal inputs to Icarus. Each row gives tick,
  route (0 PORTS, 1 EXTER), source (0 idle, 1 TOD, 2 serial, 3 FLAG), CIA
  write strobe, CIA register (0 idle), byte, custom byte offset and word.
- `minimig.txt` contains tick followed by the last CPU-visible CIA read byte,
  visible TOD, ICR including bit 7, IRQ, INTENAR, INTREQR and positive IPL.
  Data are hexadecimal. Sample the read byte before the destructive edge
  and retain it until the next read. Sample all other outputs after the
  edge. Select read ports without clocking to avoid additional side effects.
- `rumiga.txt` has case name, checkpoint bit, input row and the seven
  candidate outputs. The report gives the first differing tick and signals
  for each case in Rumiga/Minimig order.
- `checkpoints.txt` pairs each case name and initiating input row with
  the final RTL row of that command. Apply each stimulus for one edge.
  The fixed interval including this edge is 40 ticks for register access,
  160 for serial or FLAG and 800 for TOD. Never wait for a particular result.

When extending the probes, inspect the raw files from `--keep` and the
first divergence before revising any pins. Regenerate the fixture only
from the simulator's checkpoint file. Review changes to both stream hashes
and repeat both comparisons.

## Reference observations

The 16 cases match at all 275 command boundaries. **2,996 of 7,180 edges
differ** with the initial candidate. The strict comparison fails in each
case. These counts describe sampled edges, not independent defects.

| Probe | First observations in board ticks |
| --- | --- |
| PORTS and EXTER, four acknowledgement orders each | Pulse at 364. Minimig shows TOD=1 and IRQ at 368, then INTREQ at 372. Rumiga shows TOD=1 at 760, IRQ at 984 and INTREQ at 992. |
| Count alone and count with simultaneous DDRA write | Pulse at 324. Visible increment at 328 in Minimig and 760 in Rumiga in both variants. Neither loses the count. |
| Masked alarm | Minimig has ICR=04 at 328. Both sides preserve the cause while masked, assert on enable and clear on read. |
| Carry and latch | First visible write differs at 244 and 204 respectively. At the 12-bit carry Minimig exposes 001000 at 328 before 002000 at 332. Both set the alarm cause. A high-byte read holds the old count across 24-bit wrap until the low-byte read. |
| Serial | IRQ at 84 in Minimig, 144 in Rumiga. IPL reaches 2 at 92 and 152 respectively. |
| FLAG | Both raise IRQ at 84 and IPL at 92. Readable PORTS rises at 88 in Minimig and 92 in Rumiga. |
| Paula priority | After master enable at 84, IPL reaches 6 at 88 in Minimig and 92 in Rumiga. Clearing groups steps down through all six levels. |

In the eight acknowledgement cases the first alarm occurs with Paula's
master interrupt disabled. The second runs with the selected source enabled.
Reading ICR first allows the following INTREQ clear to release the request.
Clearing INTREQ while IRQ is held leaves a pending request after ICR is read,
regardless of the earlier order. This isolates the line behavior relevant
to the [board acknowledgement probe](../interrupts/README.md#tod-acknowledgement).
Both alarms here use pulses. The board probe also exercises a TOD write,
a real handler and RTE.
