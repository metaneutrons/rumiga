# Rumiga

Rumiga is an experimental Rust-native Amiga emulator. The first target is a
PAL A500 with a Motorola 68000, OCS and 512 KiB chip RAM. The optional 512 KiB
slow RAM expansion is a separate profile.

## Run the core

Install Rust through rustup. The repository pins the host toolchain.
The default tests use synthetic programs and require no private media.

```sh
cargo test --locked
cargo test --locked -p rumiga-core --test ocs_regressions --test cpu_differential
python3 -B scripts/test_compatibility_report.py
```

The active CPU is `m68k`. Synthetic tests compare selected instructions with
`m68000`. Chipset regressions cover guest writes, Copper color changes,
sprite DMA and Paula volume. The current scheduler approximates timing.
Cycle accuracy and runtime compatibility with WinUAE or FS-UAE remain unverified.

The next step is a reproducible comparison against a pinned UAE configuration.
Locate the first divergent event before changing bus scheduling or timing.
Firmware, web/REST and network work is frozen. The optional desktop remains
available for local captures.

Read [the architecture](ARCHITECTURE.md), [test and capture instructions](evidence/README.md),
[CI](CI.md) and [contribution rules](CONTRIBUTING.md).
Earlier plans and results are in the [historical archive](docs/archive/pre-phase0/README.md).

## License

[GPL-3.0-only](LICENSE). Retain [third-party notices](THIRD_PARTY.md) and follow the
[provenance policy](docs/provenance/VELLUM_REUSE.md). Supply your own media.

External contributions accepted under [Contribution Licence v1](CONTRIBUTION-LICENSE.md)
([Deutsch](CONTRIBUTION-LICENSE.de.md)) are also available under
[Apache-2.0](LICENSES/Apache-2.0.txt). See [how to contribute](CONTRIBUTING.md#contribution-licence).
