# How to qualify a machine

Qualification targets extend beyond the implemented board bench. Record source inspection separately
from execution. Keep synthetic fixtures, assertions and small authorized
inputs in the repository. Keep private captures local and regenerable.

The [M2 probe guide](../../tools/conformance/references/README.md) specifies
the executed WinUAE windows, controlled inputs and independent replay checks.
The [A500 interrupt probes](../../tools/conformance/cases/interrupts/README.md)
compare synthetic cold starts with WinUAE and a separate observer-only
FS-UAE build. Keep the FS-UAE discrepancy visible. Evaluate SC-03 on the
full workloads independently.

The [UAE evaluator](../../tools/conformance/examples/uae) owns trace
projection, comparison, instrumentation and capture in host Rust. The
external emulators execute their own native probes.
Use the same recordings for both evaluators when migrating a probe. Verify
agreement on exact and divergent cases, including the first mismatch,
the last matching event, counts and the strict verdict. Exercise malformed
evidence separately. Do not infer STOP polls or DMA grants from endpoints.

The [Minimig device probes](../../tools/conformance/cases/rtl/README.md)
compare CIA TOD, ICR, IRQ and Paula interrupt routing independently of
the CPU. Keep the fixed command checkpoints separate from the strict
comparison at each enabled clock. Agreement on the former establishes
neither edge timing nor physical hardware behavior. The Rust host harness
owns validation and comparison for both live and recorded Minimig output.
Require identical first differences, totals, checkpoint bytes and exit
codes when replacing a reference adapter. Reject malformed or incomplete
captures before returning a comparison verdict.

## Evidence model

Each case fixes a mechanism, initial state, external input sequence, expected
events, independent source and a counterexample that must fail. Preserve the
first unexplained mismatch even when the machines later reconverge. A change
needs a failing test on its parent, a passing test after the change and a
neighbor that would reject an overbroad fix.

| Layer | Stimulus | Required observation |
| --- | --- | --- |
| Device | Clock and pin vectors without a CPU | Outputs and precise latch edges, including one edge before and after the threshold |
| Board | Scripted physical bus requests and simultaneous pin changes | Decode, lanes, wait, grant, strobe, destructive read, IRQ and acknowledge order |
| CPU | Original minimal ROM programs with known bus effects | Reset vectors, instruction/data fetches, internal polls, exception frames and contention on both CPU families |
| Continuation | Restore at each legal fence of short cases and sampled cuts of long cases | Exact future event and output suffix plus final device state, including dirty media |
| Integration | Unforced cold execution with recorded external inputs | Matched observables at identical origins, separately for each reference |
| Portability | Same fixtures across portable and host builds | Identical canonical records, bounded memory and zero steady allocation |

## M1 bench scope

The memory select tests use source inspection of [WinUAE memory.cpp at
877cde8b](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/memory.cpp#L2881-L2954)
and [slow RAM mapping](https://github.com/tonioni/WinUAE/blob/877cde8bb3df2c141b5c0847f40da7ca04b30189/memory.cpp#L3248-L3257).
Use a 24-bit non-JIT OCS board, a mirrored 256 KiB ROM and no slow RAM
aliasing. No-select and read-only responses are bench diagnostics. They
make no prediction about floating data lines or CPU-visible exceptions.
The [clock tests](../../crates/rumiga-signals/tests/clock.rs) check arithmetic
and partition invariance. The first E edge at tick 40 is a fixture origin.

The host binds a single pending stimulus and RAM slices. A change guard
borrows the controller exclusively. Dropping the guard cancels activation.
Dirty input blocks replacement. Stopping transfers the complete state to the
host. ROM identity uses full byte equality. The bench exercises in-memory
continuations only. Hardware reset and state codecs require
their own later evidence. The [M3 disk probes](../../tools/conformance/cases/disk/README.md)
add writeback and restore tests with caller-supplied raw track storage.

## Public suite

1. **Configuration and lifecycle.** Enumerate all advertised profiles. For
   each, verify probe-visible devices and memory aliases. Test A500 expansion
   presence at `$C00000`, no Chip RAM enlargement, overlays, absent selects,
   illegal pairings and missing build capabilities. Simulate resource failure,
   stale replacement, failed eject, bad restore and a stopped guest CPU.
2. **Clock and arbitration.** Check single ticks against varied partitions
   for many field lengths, phase residues, exact simultaneous edges and near
   overflow. Vary device iteration order. Run the [boundary fixture](contracts/bus.md#boundary-fixture),
   then hardware-derived Copper WAIT rollover, refresh versus CPU, Blitter
   priority, bitplane fetch and DMA pointer conflicts. Keep CIA E phase
   continuous across VSYNC and distinguish both TOD sources from VERTB.
3. **CPU gate.** Trace reset, a 68000 read/modify/write with a DMA collision,
   MOVEM and STOP wake-up with IPL changes just before and after a poll.
   Include a 68EC020 cold fetch, repeat with a warm cache, force a split access
   and repeat against an uncontended port. Require explicit access kinds and
   elapsed time. Inspect the first missing callback before altering scheduling.
4. **Peripherals.** Probe CIA timer B, ICR read side effects, Gayle selects
   around `$DA8000`, disk double-write enable and abort, sprite priority,
   late palette strobes, border pixels and Paula sample timing. For each
   asserted edge test an adjacent edge that must behave differently.
5. **Reproducibility.** Vary host batch size, trace state, output drain
   cadence and legal suspension points while preserving input timestamps.
   Compare tick stepping and any accelerated scheduler, including after
   restoring pending DMA and IRQ propagation. Exercise read-only observation
   versus no observers. Repeat on debug and optimized builds. Preserve fixed
   seeds and minimized failing cases for generated sequences.
6. **Resource limits.** Track steady allocations in a host harness after
   preparation. Exhaust every bounded queue, media overlay and output sink.
   Require a defined error or backpressure at a safe fence with no guest
   event lost. Run the independent bare-metal check in [AGENTS.md](../../AGENTS.md)
   and inspect the resolved target dependency graph for host feature leakage.

Run public tests offline after provisioning dependencies. Include generated
test programs with sources and expected vectors. Select previously recorded
hardware cases from vAmigaTS `119af0adc097a93ce5b6d3bfd30f72efd44f0fa8`,
including EC020 ICache/cacheflush. Verify provenance and permission to
redistribute each fixture. Run external-only cases separately when necessary.

## Reference protocol

Pin and record both binaries, toolchain, instrumentation diff, flags,
machine descriptor, ROM and media digests, initial RAM and reset phase,
input script digest, drive speed, output mapping and observation schema.
Use the [input definitions](../../tools/conformance/cases/matrix.toml)
as the starting input manifest. Do not copy previous results as golden data.

- [WinUAE 877cde8b](https://github.com/tonioni/WinUAE/tree/877cde8bb3df2c141b5c0847f40da7ca04b30189)
  on the headless Unix port with synchronous video (`-nomt`), deterministic
  initialization and no random start delay.
- [FS-UAE 3.2.35](https://github.com/FrodeSolheim/fs-uae/releases/tag/v3.2.35)
  from the release source archive with SHA-256
  `f3d3cb8d3df34b0b0125c45a5a3e187ff71050be5dc8455cc4505c0380269117`.
  The [controlled builder](../../tools/conformance/examples/uae/native/fsuae.rs)
  changes open bus reads, Paula behavior, expansion clock and line handling.
  Label this build separately. Start from upstream plus probes only. If an
  enabled RTC makes a stock run nondeterministic, report that limitation
  and record a fixed-clock control as a different configuration.
- Disable JIT, turbo and accelerated disk settings. Verify each effective
  configuration, including CPU mode, RAM and caches. Reject silent fallbacks.
  Compare fresh stock and instrumented outputs at common checkpoints before
  trusting the additional probes. Keep observer changes separate from
  behavioral reference patches.

Record the native timestamp, mapped tick and phase, origin, event kind,
source, target, transaction and beat, address, lanes, data and sampled lines
where applicable. Include CPU PC, SR and register checkpoints for diagnosis.
Map clocks by a declared rational transform from reset. Preserve missing
precision as unknown. Compare from the first shared observable edge and
report any unobserved reset prefix. A separately aligned diagnostic view
cannot overwrite the raw result. Match by causal identity, never by dropping
events until PCs happen to agree.

Stream per-window digests and retain a bounded rolling buffer. On mismatch
rerun from a verified checkpoint or cold start with full detail around the
first difference. Report the last equal event, competing requests and first
unequal input, grant, commit or sample. Test the comparator with a shifted
tick, duplicated write, lost poll, truncated stream and altered last pixel.
Size trace windows before the run. Remove disposable captures after verification.

## Private matrix

The [frozen manifests](../../tools/conformance/cases/README.md) own media and
input identities, exact checkpoint fields and the separate reserve cases.
All runs start cold in PAL with normal disk speed. Record the exact field
number convention and input edge in the manifest. Use the same convention
for eject and insertion. Verify first playable input by guest response and
a memory or execution checkpoint in the harness.

| Board and Kickstart | Stimulus | Fields and checkpoints |
| --- | --- | --- |
| A500 stock, 34.005 | Workbench 1.3D, disk icon double-click | 4,000 including the click and window response |
| A500 expanded, 34.005 | Workbench 1.3D, independent cold boot | 4,000 with a separate slow RAM probe, no assumed stock result |
| A500 stock, 34.005 | Turrican II, recorded level input | 4,250 including the final 100 playable fields |
| A600, 40.063 | Workbench 1.3D, no input | 1,241 including first Gayle reads |
| A1200, 40.068 | Super Stardust, disk 1 then 6, 1, 2 | 8,100 including the final 150 playable fields |

For Super Stardust eject at 1300, 2130 and 5200, insert at 1364, 2192 and
5260 respectively under the original script convention. Validate the disk
ID at each change. Predeclare an independent untuned workload for each CPU
family before tuning. Freeze its input hashes and checkpoints separately.
Once used to guide a fix, promote it to regression and choose a new holdout.

Compare CPU starts and state, selected bus and interrupt edges, memory at
checkpoints, Paula channel events before mixing, and every pixel in the
shared 752 × 572 RGB565 projection including borders. Fix origin, interlace,
channel conversion and field mapping in advance. Preserve native samples
for precision checks. No CRT, dynamic alignment, best crop, dropped field
or temporal tolerance. Equality in the projection only establishes equality
at that precision. A silent run does not qualify audio.

## First disk experiment

Start with Super Stardust DMA blocks 16–19. Recreate the historical block
mapping from the actual trace before using those labels. Record ordinal base,
start strobe, direction, length, pointer, drive, track and initial rotation.
These labels denote transfer episodes, not filesystem block addresses.
Bracket the window with the preceding and following episodes. Stop earlier
if the starting state already differs.

1. **Driven board test.** Feed captured CPU requests and external drive
   stimulus to a bench. Leave arbitration, FIFO release, RAM writes and IRQ
   timing entirely to the candidate. A narrower test that supplies grants
   can only establish downstream behavior. Mark every supplied signal.
2. **Free run.** Supply the same immutable media and user inputs from reset.
   No injected CPU schedule, grants, disk phase corrections or forced waits.
   Compare against each reference independently. The older controlled
   experiment cannot establish this result.
3. Compare drive selection, bit phase, sync match, DSKLEN writes, enable,
   FIFO push, request, grant, data strobe, address, remaining words, RAM,
   DSKBLK, INTREQ, IPL sample and IACK. If only the free run diverges, trace
   back to the first changed request or input. Check EC020 issue and cache
   behavior only where that evidence leads.
4. Reduce to a public synthetic case. Vary rotation and one competing slot.
   Rerun the whole matrix after changing shared behavior.

Reference starting points are the hardware manual sections on
[DMA](https://amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0170.html),
[DSKLEN](https://www.amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0192.html)
and [disk interrupts](https://www.amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0196.html).
Check actual edge positions against identified observations.

## Findings

Use the [register](../../FINDINGS.md) and its
[workflow](../../tools/conformance/findings/README.md) to track the first
divergent event and the evidence required to decide each open question.
Record unexplained differences even when they concern a reference,
instrumentation or a missing observable. Link the case and regression.
Keep observations from other boards and external adapters separate.
Preserve the original evidence when verifying or reopening a finding.
The register supplies no waivers and never changes a run verdict.

## Verdicts

Report one result per run, reference and observable. `EXACT` requires a
complete measured stream with zero differences at the declared resolution.
`DIFFERENT` retains the first difference and totals. `UNOBSERVED` covers a
missing signal or insufficient resolution. `SKIP` is allowed only during
discovery. Explicitly requested missing inputs, broken instrumentation or
truncated runs are `ERROR`. A measurement without comparison is `MEASURED`.

Require reset and CPU checkpoints, guest milestone evidence, agreed memory
checks, raw pixel projection and active audio events for the long runs.
The short device, disk and CPU probes additionally require the named
internal edges. Mark intentional silence as an expected absence with a
working positive audio control. Freeze exact windows and probes before tuning.
A strict equality gate accepts only EXACT for every required stream. Never count silent audio or absent
probes as successful coverage. Qualification requires the public suite,
specified user milestones and no unexplained differences in required streams.
When references disagree, keep both raw verdicts. Accept a specific hardware
expectation only with a reviewed independent source, counterprobe and test.
The differing reference remains DIFFERENT. Without that evidence the affected
claim stays open. Never tune a board to the majority vote of emulators.
