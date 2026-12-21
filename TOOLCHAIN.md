# Toolchain

Use rustup with [rust-toolchain.toml](rust-toolchain.toml). The machine-readable
pins are in [toolchain/manifest.toml](toolchain/manifest.toml). The default
Rust tests require neither Node.js nor an embedded SDK.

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
