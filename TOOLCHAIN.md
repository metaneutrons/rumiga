# Toolchain

Use rustup with [rust-toolchain.toml](rust-toolchain.toml). The machine-readable
pins are in [toolchain/manifest.toml](toolchain/manifest.toml). The default
Rust tests require neither Node.js nor an embedded SDK.

All workspace crates inherit the minimum supported Rust version (MSRV)
from the root `Cargo.toml`. It is the initial release of the minor
series four releases behind pinned stable Rust (`1.N.P` → `1.(N-4).0`).
When advancing stable, update `host.rust_msrv`, the workspace MSRV and
the host CI install step together. Stable patch updates leave the MSRV
unchanged. CI checks the rule against the pinned versions offline.

The ESP target uses the separate nightly pinned in
`firmware/rust-toolchain.toml`. Its Rust dependencies come from crates.io
with checksums in `Cargo.lock`.

Keep the shared lockfile on `libc 0.2.191` while `esp-idf-sys 0.39.0`
checks the declaration of `flock` that [libc removed for ESP-IDF](https://github.com/rust-lang/libc/pull/5660).
Verify the locked ESP32-P4 release build before advancing that pin.

The workspace [patches `build-time`](crates/esp-build-time/) because
`esp-idf-sys 0.39.0` depends on it unconditionally. The upstream implementation
pulls in `chrono` (RUSTSEC-2026-0543). The local proc macro implements only
the two UTC formats referenced by `esp_app_desc!` using the pinned `time`
crate. It honors `SOURCE_DATE_EPOCH` when supplied. Unsupported formats fail
at compile time. The firmware currently uses the SDK's own descriptor.
Recheck the patch on ESP dependency updates and remove it when the upstream
dependency no longer needs `chrono`.

For the host and portable [CI gates](CI.md), install the pinned cargo-nextest
and cargo-llvm-cov versions from the manifest, then run

```sh
rustup component add llvm-tools-preview
rustup toolchain install 1.96.0 --profile minimal
rustup target add riscv32imafc-unknown-none-elf
cargo xtask ci --gate host --gate compatibility --gate portable
```

The lockfile and supply-chain jobs use the pinned Node.js and pnpm versions.
Supply-chain checks also require cargo-deny and cargo-audit. The optional
desktop capture uses libslirp, pkg-config and a web export. Historical firmware
instructions are [archived](docs/archive/pre-phase0/TOOLCHAIN.md).
