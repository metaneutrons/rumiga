# Reproducing emulator behavior

Run `cargo test --locked` for the default packages. Synthetic tests include
[OCS register and VBlank regressions](../crates/rumiga-core/tests/ocs_regressions.rs)
and [CPU comparisons](../crates/rumiga-core/tests/cpu_differential.rs).
The CPU tests compare instruction effects, without asserting cycle equivalence.

## Private tests

The default run ignores tests requiring private media. Use absolute environment
overrides or the local defaults below. Selecting these tests explicitly makes
a missing input an error.

| Environment variable | Default under `assets/` |
| --- | --- |
| `RUMIGA_A500_KICK13_ROM` | `kick.a500.34.005.rom` |
| `RUMIGA_A1200_ROM` | `kick.a1200.40.068.rom` |
| `RUMIGA_A1200_KICK314_ROM` | `kick.a1200.46.143.rom` |
| `RUMIGA_A1200_HDF` | `workbench-314.hdf` |

```sh
cargo test --locked --release -p rumiga-core --test boot_test --test trace_test -- --ignored --test-threads=1
```

## Local A500 capture

The optional desktop embeds `web/out`. With [the toolchain](../TOOLCHAIN.md)
and libslirp installed, generate that directory once if absent.

```sh
pnpm --dir web install --frozen-lockfile --ignore-scripts
pnpm --dir web run build
```

Run from the repository root with a local Kickstart 1.3 ROM.

```sh
out=target/evidence/a500-kick13-insert-screen
mkdir -p "$out"
cargo run --locked --release -p rumiga-desktop --bin rumiga-desktop -- \
  --model a500 --cpu 68000 --capture "$out/rumiga.png" \
  --capture-manifest "$out/rumiga.json" --capture-frames 1200 \
  "${RUMIGA_A500_KICK13_ROM:-assets/kick.a500.34.005.rom}"
python3 -B scripts/generate-compatibility-report.py --strict --current-git-only
```

The report requires a validated capture including frame and cycle counts,
digests, media metadata and the matching PNG. Strict mode also rejects mixed
reports containing failed observations or catalog errors. `measured` means
the data passed these checks. A milestone requires separate verification.
A static API check is `partial`. Missing private inputs are skipped.

Keep media and generated evidence local. The [scenario catalog](scenarios.json)
lists test targets, including frozen ones. Public CI reports inventory and
static checks separately from private measurements.
