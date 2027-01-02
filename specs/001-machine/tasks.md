# Implementation tasks

Proposed paths are relative to the repository root. Work in order within a
milestone. Add the failing case before each behavior. Freeze holdout identities before any workload tuning. A task may span small
reviewed changes. [Verification](verification.md) defines the tests.

## M1 Board bench

- [x] T001 [US1] Establish the portable workspace in `Cargo.toml`, `rust-toolchain.toml` and `crates/rumiga-signals/src/lib.rs` with checked tick and lane tests.
- [x] T002 [US1] Add stock, expanded and invalid population cases in `crates/rumiga-core/tests/catalog.rs`. Implement validated descriptors in `crates/rumiga-core/src/catalog.rs`.
- [x] T003 [US1] Test overlays, aliases, byte lanes and slow RAM in `crates/rumiga-gary/tests/selects.rs` and `crates/rumiga-memory/tests/lanes.rs`.
- [x] T004 [US2] Drive a scripted requester from `crates/rumiga-core/tests/bench.rs` through the scalar scheduler in `crates/rumiga-core/src/fabric.rs`. Exercise residues, partitions and overflow.
- [x] T005 [US3] Test failure atomicity, dirty media and replay in `crates/rumiga-core/tests/session.rs`. Implement the controller and checked state in `crates/rumiga-core/src/controller.rs` and `crates/rumiga-core/src/state.rs`.
- [x] T006 [US3] Check storage bounds and host allocations in `tools/conformance/tests/storage.rs`. Run portable gates and SC-01.

## M2 CPU decision

- [x] T007 [US2] Add exact and deliberately corrupted streams in `tools/conformance/tests/compare.rs`. Implement first-difference reporting in `tools/conformance/src/compare.rs` and evaluate public timing probes in `tools/conformance/examples/uae/`.
- [x] T008 [US2] Implement the synthetic rollover fixture in `crates/rumiga-core/tests/bus.rs` and real refresh and Copper contention probes in `crates/rumiga-agnus/tests/slots.rs` with the arbiter in `crates/rumiga-agnus/src/lib.rs`.
- [x] T009 [US2] Audit and pin the interpreter in `crates/rumiga-cpu/Cargo.toml`. Exercise access, wait and poll callbacks in `crates/rumiga-cpu/tests/edges.rs` against original programs in `tools/conformance/roms/`.
- [x] T010 [US2] Connect the adapter in `crates/rumiga-cpu/src/lib.rs` and `crates/rumiga-core/src/cpu_bus.rs`. Prove 68000 contention and EC020 fetch/cache timing including a split cycle.
- [x] T011 [US3] Add STOP, sample hold, pending grant and resume tests in `crates/rumiga-core/tests/fences.rs`. Resolve any missing interpreter edges or state on isolated CPU topics before accepting SC-02.

## M3 Classic boards

- [x] T012 [US4] Extend the independent reference adapters to cold workload runs under `tools/conformance/examples/uae/`. Stream CPU and DMA comparisons in the Rust host evaluator. Check parity with the previous evaluator before retiring it. Freeze public probes, input manifests, required streams and unseen workload identities under `tools/conformance/cases/`. See [case definitions](../../tools/conformance/cases/README.md).
- [x] T013 [US2] Test E, TOD, timer, FIFO and IRQ edges in `crates/rumiga-cia/src/lib.rs` and `crates/rumiga-paula/src/lib.rs`. Wire their board-level handshakes in `crates/rumiga-core/src/io.rs` and `crates/rumiga-core/src/fabric.rs`. Verify live and replayed Minimig comparisons in `tools/conformance/src/rtl/comparison.rs` against the previous adapter before retiring it.
- [x] T014 [US2] Model rotation and media writes in `crates/rumiga-floppy/src/lib.rs`. Exercise DMA, eject and completion in `crates/rumiga-core/tests/disk.rs`. Retain [open timing differences](../../tools/conformance/cases/disk/README.md) for qualification.
- [x] T015 [US4] Exercise OCS fetch, Copper, Blitter and sprite collisions in `crates/rumiga-agnus/src/` and `crates/rumiga-denise/src/`. Connect keyboard, mouse and drive signals. Check CIA serial lines, timer sources and interrupt phases in `crates/rumiga-core/tests/cia_lines.rs` and mid-byte restore in `crates/rumiga-core/tests/ports.rs`.
- [x] T022 [US4] Run the four Paula audio channels in `crates/rumiga-paula/src/audio.rs` and `crates/rumiga-agnus/src/audio.rs`. Emit raw levels through `crates/rumiga-core/src/output.rs`. Compare DMA, modulation and interrupts with WinUAE and A500 photographs in `tools/conformance/cases/audio/`. Retain AUDIO-006 for a hardware capture.
- [ ] T016 [US3] Implement host-only persistence in `hosts/headless/src/state.rs`. Test cold restore, malformed input, mismatched identities and cross-population replacement in `hosts/headless/tests/restore.rs`.
- [ ] T017 [US4] Establish A500 cold runs, then qualify ECS and Gayle with `crates/rumiga-gayle/src/lib.rs` and `tools/conformance/cases/a600/`. Run SC-03.

## M4 AGA board

- [ ] T018 [US4] Test Alice, Lisa and EC020 revisions in `tools/conformance/cases/a1200/`. Enable the validated A1200 population in `crates/rumiga-core/src/catalog.rs`.
- [ ] T019 [US2] Reconstruct disk episode identities and compare driven and unforced windows in `tools/conformance/tests/disk_window.rs`. Reduce the first causal mismatch to an independent device or board test.
- [ ] T020 [US1] Exercise all board changes and restore paths in `hosts/headless/tests/switch.rs` including unsuccessful changes and stale events.
- [ ] T021 [US4] Run complete public, private and holdout sets from `tools/conformance/cases/`. Report separate strict verdicts for SC-04 and rerun SC-01 through SC-03.

## Coordination

Maintain [tracking.md](tracking.md) when scope changes. If publication is
authorized, verify the epic and milestone issue URLs on the forge before
adding them. Use the task IDs in implementation reviews.
