# Working on Rumiga

Read the [constitution](.specify/memory/constitution.md) and the relevant
[design](specs/001-machine/plan.md) before editing. The product is **rumiga**, in lower case.
The first release target is 1.0.0. Use the scripted board and controlled
interpreter probes for early timing work.

## Implementation rules

1. Reproduce the first divergent event before changing emulation. Add a failing
   deterministic test and cite a manual section, identified hardware measurement
   or pinned reference with its configuration. Distinguish code inspection,
   simulation and physical measurement. Document disagreements explicitly.
2. Never special-case a title, ROM hash, PC, guest address, frame number or
   elapsed boot time to make software work. Real address decoding belongs in
   hardware. OS-aware inspection and disassembly belong in tools. Never patch
   guest memory or restore a reference value into a running candidate.
3. Keep each chip's latches private. No sibling chip dependencies, global
   machine singleton, hidden callbacks into the host or shared mutable machine
   handles. Route signals through the board. Add a crate when it has a concrete
   hardware contract and a stand-alone test. Do not scaffold empty crates.
4. Use the [time and bus contract](specs/001-machine/contracts/bus.md).
   Charge time once. Observe through side-effect-free peeks. Never advance a
   second raster to predict the first. Keep CPU instruction semantics and
   microtiming in the CPU project. Never grow a second opcode timing decoder.
5. The [configuration contract](specs/001-machine/contracts/machine.md) governs
   machine changes and restore. Profiles are data. The core owns MachineState.
   The host owns all formats, persistence, transports and device handles.
   No Serde, filesystem, host clock, entropy or OS dependencies in hardware.
6. Hardware crates use `#![no_std]` and `#![forbid(unsafe_code)]`. Allow explicit
   allocation at setup and state transfer. Bound buffers and test zero steady
   state allocations. No heap-backed message queue per bus cycle. Keep firmware,
   networking, web and REST work outside the current machine scope.

## Findings

- Before investigating a discrepancy, read [FINDINGS.md](FINDINGS.md) and
  the linked cases. Inspect the record with
  `cargo xtask findings show PAULA-001` using its actual ID.
- Follow the [register workflow](tools/conformance/findings/README.md).
  In the same change, record each new discrepancy, measurement gap or
  reference conflict and update the affected tests and cases. Reuse an ID
  for a recurrence. Preserve the first difference, contrary evidence and
  verified records. Exploratory reports require independent reproduction.
- Run `cargo xtask findings render`, `cargo xtask findings check`
  and `cargo test --locked -p rumiga-xtask findings`. After changing the CPU pin
  also run the check with `--cpu-tests`. Cite the IDs in the PR.
  A registered difference must still fail a strict comparison.

## Host tooling

Use Rust for repository checks, reference builds, stimulus, capture and
evaluation. Extend `cargo xtask` and the [UAE runner](tools/conformance/examples/uae).
Keep external emulators, RTL simulation and their native instrumentation
outside the board. Use shared typed fixtures and direct calls for public
probes. Check ported tools against the same inputs, including differences,
truncated evidence and exit status. Keep vendored Spec Kit tooling separate.

## Verification

- Follow the [test strategy](specs/001-machine/verification.md). Start with the
  focused reproducer, then test affected neighbors, cold boot and restore.
  Do not bless a mismatch as a pass. A screenshot cannot establish compatibility.
- Commit Cargo.lock and use locked builds.
  Run `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets -- -D warnings`
  and `cargo test --locked --workspace`. Check the core independently with
  `cargo check --locked -p rumiga-core --lib --no-default-features --target riscv32imafc-unknown-none-elf`.
  When adding the CPU, exercise it without host features. A host test cannot
  replace the cross-check. Record unrun checks and why.
- Pin stable Rust. Workspace MSRV is four minor versions behind that pin with
  patch zero. All packages inherit `rust-version.workspace = true`. Run
  `cargo xtask policy`, `cargo test --locked -p rumiga-xtask cla`
  and `cargo deny --workspace --locked check`. Review dependency and licence changes.
  The CI floor is 95% line coverage. Run
  `cargo llvm-cov --locked --workspace --summary-only --fail-under-lines 95`.
  Pin Actions by full SHA. Test new gates with a passing case and a counterexample.
- Keep private ROMs, disk images, captures, traces and credentials out of Git.
  Missing media is an explicit skip in discovery and an actionable error in a
  selected private run. Keep generated output in `target/`. Bound trace windows,
  check disk space before large runs and clean superseded artifacts you own.
  Never delete shared worktrees, unique evidence or another session's changes.
  Shared Spec Kit files are versioned developer inputs. Its active feature is local.

## Collaboration

- Repository content and Git communication are in English. Use conventional
  commits on topic branches without AI trailers. Disclose sources and assistance
  in PRs. Audit every issue and PR from the receiving maintainer's perspective.
  Keep unrelated changes separate. Review local Codacy findings before a push.
- Check the current base and worktree first. The owner authorizes pushes,
  dependency pins and PR merges on their own repositories and forks within
  the requested scope. Require green checks. Obtain separate approval for
  external issues, each upstream PR, forge settings.
  Preserve authorship and third-party notices. Owner `metaneutrons`
  needs no CLA comment or sign-off for their own work, including forks.
  Follow the [contribution licence](CONTRIBUTING.md#contribution-licence) for
  every external participant. Never sign for someone else.
- Keep CPU changes in individual topics on the m68k fork. Fast-forward `master`
  from upstream only. Build `next` from topic merges, test and pin a full SHA.
  No vendored patches in the board. Local pins are permitted.
- Use Spec Kit for substantial work as defined in the constitution. Do not
  produce progress diaries, duplicate task ledgers or placeholder features.
  Keep executable evidence with the behavior it protects.
