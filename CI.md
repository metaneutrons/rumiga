# Local and hosted checks

The [workflow](.github/workflows/ci.yml) runs six gates. Use
`cargo xtask ci --gate NAME` to select one or `cargo xtask ci` for all.
Gate execution checks that the tracked worktree and index stay unchanged.

| Gate | Scope |
| --- | --- |
| `commits` | Conventional Commits and PR title when applicable |
| `lockfiles` | Locked Cargo metadata, workspace-wide MSRV (stable minus four minor releases), toolchain pins and frozen pnpm install |
| `host` | Core lint, tests, 45% line floor, documentation, feature profiles, MSRV, capture report and synthetic FS-UAE comparator tests |
| `compatibility` | Synthetic test inventory, skipped media policy and static API checks |
| `supply-chain` | Dependency and license policy for all retained packages |
| `portable` | Bare-metal RISC-V build and dependency boundary |

The host gate locates the pinned m68k Git checkout through Cargo metadata.
It tests the fork with its own lockfile in both runtime profiles, checks
invalid feature combinations and keeps artifacts under `target/m68k-ci`.
The portable gate builds m68k through rumiga-core's `no_std` dependency.

The host and portable gates check the same closed set of core dependencies
in `toolchain/manifest.toml`, including build dependencies. Test-only edges
are separate. The host gate tests desktop state, file handling and the FS-UAE comparator with
`cargo test --locked -p rumiga-desktop --no-default-features --lib --example uae_trace`. This
requires neither the web bundle nor native window and networking libraries.
Normal desktop builds enable the `app` feature by default.

The hosted matrix runs on Linux x86_64 and macOS arm64.
For an exclusively [documentation-only diff](scripts/ci_scope.py), the hosted
workflow skips host, compatibility and portable jobs. Commits, lockfiles
and supply-chain checks always run. Manual runs and unknown ranges use
all six gates. The Required Quality Gate rejects unexpected skips, failures,
cancellations and missing scope output. Run `python3 -I scripts/test_ci_scope.py`
to test classification and the aggregate shell step.

The commit hook and CI use the same Rust validator. Titles are limited to
100 characters and full messages to 256 KiB. CI also checks the PR body
for AI attribution because GitHub uses it in the squash message.
The public compatibility job checks reporting and test inventory. It cannot
certify any guest boot or UAE match. See [local measurements](evidence/README.md).

The firmware and historical governance evidence tools remain available on
request. Neither is required by the active workflow. Web dependency checks
remain in the lockfile and supply-chain gates.

## Contribution licence rollout

The [checker](scripts/check-contribution-license.py) inventories earlier
contributions through [the pre-adoption commit](https://github.com/metaneutrons/rumiga/commit/92c853d5725d0dafbad9a7818dc51c1f5918e3d6).
Recheck the baseline before adoption if `main` advances. Earlier material
requires an explicit grant covering its commit list.

1. Run `python3 -I scripts/test-contribution-license.py` and `actionlint`.
   The [workflow](.github/workflows/contribution-license.yml) reads policy
   exclusively from `main`. Never execute PR code in this privileged job.
2. After merge, check that GitHub allows the automatic event. If blocked,
   scope any approved event policy to this workflow alone and allow only
   `pull_request_target`, `issue_comment` and `workflow_dispatch`.
3. Verify that an automatic `pull_request_target` run posts a successful
   `contribution-licence/v1` status on an owner PR's current head SHA.
   A manual dispatch does not prove automatic delivery. Recheck open PRs.
4. Only after this proof, require that status from GitHub Actions (app 15368)
   in a separate default-branch ruleset with no bypass. Keep the existing
   strict `Required Quality Gate` in force throughout.
