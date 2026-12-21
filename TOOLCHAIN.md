# Toolchain

Use rustup with [rust-toolchain.toml](rust-toolchain.toml). The machine-readable
pins are in [toolchain/manifest.toml](toolchain/manifest.toml). The default
Rust tests require neither Node.js nor an embedded SDK.

The stock core still targets Rust 1.85.0. Use Rust 1.88.0 or newer for the
full host workspace, including the desktop and xtask. The ESP target uses
the separate nightly pinned in `firmware/rust-toolchain.toml`. Its Rust
dependencies come from crates.io with checksums in `Cargo.lock`.

Keep the shared lockfile on `libc 0.2.191` while `esp-idf-sys 0.39.0`
checks the declaration of `flock` that [libc removed for ESP-IDF](https://github.com/rust-lang/libc/pull/5660).
Verify the locked ESP32-P4 release build before advancing that pin.

For the host and portable [CI gates](CI.md), install the pinned cargo-nextest
and cargo-llvm-cov versions from the manifest, then run

```sh
rustup component add llvm-tools-preview
rustup toolchain install 1.85.0 --profile minimal
rustup target add riscv32imafc-unknown-none-elf
cargo xtask ci --gate host --gate compatibility --gate portable
```

The lockfile and supply-chain jobs use the pinned Node.js and pnpm versions.
Supply-chain checks also require cargo-deny and cargo-audit. The optional
desktop capture uses libslirp, pkg-config and a web export. Historical firmware
instructions are [archived](docs/archive/pre-phase0/TOOLCHAIN.md).
