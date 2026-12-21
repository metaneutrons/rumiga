# Local and hosted checks

The [workflow](.github/workflows/ci.yml) runs six gates. Use
`cargo xtask ci --gate NAME` to select one or `cargo xtask ci` for all.
Gate execution checks that the tracked worktree and index stay unchanged.

| Gate | Scope |
| --- | --- |
| `commits` | Conventional Commits and PR title when applicable |
| `lockfiles` | Locked Cargo metadata and frozen pnpm install |
| `host` | Core lint, tests, 45% line floor, documentation, feature profiles, MSRV and capture report tests |
| `compatibility` | Synthetic test inventory, skipped media policy and static API checks |
| `supply-chain` | Dependency and license policy for all retained packages |
| `portable` | Bare-metal RISC-V build and dependency boundary |

The hosted host matrix runs on Linux x86_64 and macOS arm64.
The public compatibility job checks reporting and test inventory. It cannot
certify any guest boot or UAE match. See [local measurements](evidence/README.md).

The firmware and historical governance evidence tools remain available on
request. Neither is required by the active workflow. Web dependency checks
remain in the lockfile and supply-chain gates.
