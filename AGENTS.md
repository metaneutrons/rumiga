# Working on Rumiga

Build a Rust-native Amiga emulator. Prioritize reproducible A500 PAL behavior
with a 68000, OCS, 512 KiB chip RAM and empty expansion slots. Treat 512 KiB
slow RAM as a separate configuration. Kickstart 1.3 is a private test input.

## Seven rules for emulation work

1. Keep AmigaOS structures out of the hardware core. Guest-aware inspection
   belongs in tests or external debugging tools. Never repair guest memory.
2. Never special-case a ROM hash, title, PC, guest address, frame number or
   elapsed boot time to force progress. Hardware address decoding and timing
   must follow the documented device behavior.
3. Reproduce the defect before changing behavior. Include a deterministic
   regression test, expected observations and a named reference. Cite a manual
   section, a documented hardware run, or a pinned WinUAE/FS-UAE revision,
   configuration and relevant source or trace. Record the first divergence
   when comparing traces. Identify source inspection separately from execution.
4. Missing private media means SKIP. Use ignored tests with an explicit reason.
   If a selected run requires missing media, fail with a useful diagnostic.
5. A screenshot alone cannot establish compatibility. State the observable
   milestone and compare register, memory, interrupt, bus or timing evidence
   at reproducible checkpoints. A validated capture only means `measured`.
6. Implement the smallest hardware behavior the test requires. Introduce
   abstractions only for demonstrated needs. Preserve deterministic execution,
   the safe Rust boundary and the stock `no_std` build.
7. Put evidence in runnable tests. Keep generated output in `target/`.
   Do not generate status reports, task ledgers or roadmaps to claim progress.

## Scope and verification

- Work on Amiga hardware in `crates/rumiga-core`. Keep CPU changes on
  separate branches in the [m68k fork](docs/m68k.md). Mirror upstream
  `master` by fast-forward only. Build `next` exclusively from topic merges.
  If a merge conflicts, rebase the affected topic and rebuild `next`.
  Pin a tested SHA in Rumiga. `crates/m68000` provides
  an independent test reference. Keep host time and I/O in adapters.
- Firmware, ESP, web/REST and networking are frozen. Limit maintenance to
  security, reproducibility or an explicitly approved scope change. Use the
  desktop for local diagnostics and captures. Archive files are historical.
- Keep the workspace MSRV four minor releases behind pinned stable Rust,
  with patch zero. All crates inherit `rust-version.workspace = true`.
  Follow [the toolchain policy](TOOLCHAIN.md) when updating Rust.
- Run the focused regression, then `cargo test --locked`,
  `cargo clippy --locked --all-targets -- -D warnings`,
  `cargo fmt --all -- --check` and `python3 -B scripts/test_compatibility_report.py`.
  See [evidence](evidence/README.md) for private runs and [CI](CI.md) for gates.
- Keep ROMs, disk images, private traces, captures and credentials out of Git.
  Use English Conventional Commits on a topic branch. No AI attribution trailers.
  Do not push or open an upstream PR without specific authorization.

## Contribution provenance

[Contribution Licence v1](CONTRIBUTING.md#contribution-licence) is checked
on every PR. The owner (`metaneutrons`) needs no CLA comment or sign-off for
their own work, including on forks. If GitHub cannot link an author to an
account, resolve attribution before merging.

Verify external contributors individually and preserve their authorship and
sign-offs. Only contributors themselves can accept or sign for their own work.
Disclose third-party sources and AI assistance in the PR.
