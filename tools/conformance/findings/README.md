# Maintaining conformance findings

Start at the [index](../../../FINDINGS.md). These records explain observed
behavior and the decisions it supports. The [cases](../cases/README.md) own
protocols and measurements. Runnable tests own expectations. The machine spec
owns design decisions and tasks. No finding changes a comparison result.

## Working on a case

1. Search the index, including verified rows. Inspect related records with
   `python3 -IB scripts/findings.py show PAULA-001`. Reproduce the earliest
   unequal event before changing the board. Distinguish observation from
   inference. Use the same ID when a failure recurs.
2. Update one TOML file per independently testable phenomenon. Group repeated
   symptoms with the same cause. Split independent uncertainties and link
   them with `related`. Use the next unused number for the subsystem, e.g.
   [PAULA-001](PAULA-001.toml). Never delete, recycle or renumber an ID.
3. Record the profile, first differing signal, timing origin, references and
   controls, including contrary evidence. Retain the original observation
   when a fix lands. Put new measurements in the case and update the
   corresponding results. Use the [catalog](catalog.toml) for shared probes
   and reference pins. Add a new alias for a changed pin.
4. Run the reproducer, regression and neighboring controls. Include the
   records, updated cases, tests and regenerated index in the same change.

```sh
python3 -IB scripts/findings.py render
python3 -IB scripts/findings.py check --base "$(git rev-parse HEAD)"
python3 -IB scripts/test-findings.py
# Once the locked dependencies are cached
python3 -IB scripts/findings.py check --cpu-tests
```

In a PR include one line such as `Findings: PAULA-001, CIA-005` or
`Findings: none` for unrelated work. CI checks declared IDs and requires
IDs for explicit DIFFERENT or UNOBSERVED results. It checks paths, local
headings, named Rust tests, history and the generated index. It cannot
discover an unreported observation, verify a remote issue, or decide
whether a measurement is sufficient. Reviewers check those claims.
Catalog commands are displayed, never evaluated by the validator. Follow
the linked guide for prerequisites, paths and probe options.

## Record fields

- `id` matches the filename. `title` names the observable difference.
  `scope` is `current` for this board and its benches, `exploratory` for preliminary
  observations and `external` for separate integrations. Reproduce an exploratory
  claim here before opening a related current-board record.
- `baseline` is the full Git SHA of the evidence snapshot, not necessarily
  the first affected revision. For exploratory imports the SHA identifies the published
  protocol, not the original run. The initial board inventory uses c881579.
  Historical profiles and pins remain separate. An imported measurement
  does not imply a new run. `profile` specifies the configuration.
- `priority` is P0 for invalid evidence or a blocking regression, P1 for
  current qualification blockers, P2 for bounded discrepancies and P3
  for low-impact or later work. Priority is independent of certainty.
- `kind` distinguishes implementation-defect, reference-defect,
  reference-disagreement, hardware-unknown, measurement-defect,
  missing-behavior and architecture-debt. Disagreement alone does not
  identify the faulty implementation. RTL simulation is a reference.
- `status` starts at open. Use investigating for active isolation,
  blocked for an unavailable prerequisite, deferred for later scope,
  resolved for a decision or fix pending confirmation, and verified
  after the stated acceptance criteria pass. Reopen on contrary evidence.
  Verification is limited to the named observable and profile.
- `probe` selects a catalog entry. Each `[results]` key names a source.
  Begin each value with a [verdict](../../../specs/001-machine/verification.md#verdicts)
  and specify the measured quantity or limitation. Keep collateral
  differences visible, including in verified records.
- `first` gives the earliest discriminating event or the precise gap in
  coverage. `decision` gives the current interpretation. `next` gives the
  discriminating experiment for every unverified case. `close_when` is
  the criterion for closure. A resolved or verified case requires a
  `resolution`. Every finding needs an `evidence` path or HTTPS link.
  A fixed implementation
  defect also requires a `test` named as `path/to/test.rs#function`.
  Use `issues` for GitHub issues and PRs, never as the only evidence.

## CPU regressions

The `m68k:` prefix resolves a Rust test inside the locked interpreter.
The optional offline check verifies the named source functions. Run the
tests separately. The initial import used a fresh export at the catalog's
`fork` revision. In the export only, add the following test targets to
Cargo.toml because automatic discovery is disabled.

```toml
[[test]]
name = "trace_exception_interaction_tests"

[[test]]
name = "divide_carry_flag_tests"

[[test]]
name = "exception_frame_matrix_tests"
```

Export Cargo.toml, src and tests outside any other workspace. Run
`cargo generate-lockfile --offline` and
`cargo test --locked --offline --lib --tests` there. The results cover
interpreter regressions. They do not establish motherboard timing.

## External reports

The historical A1200 address-error trial is local to the m68k fork on
`fix/68020-address-error`. Its baseline identifies the trial commit.
The earlier partial frame count is an archived report only.

The DE25 adapter study belongs to a separate private project. The analyzer
is `tools/de25/n11a/toccata.py` at DE25-Amiga revision
`d66cc8e7340a43e6a153b411f19514794ad9d4c7`. Compare the hub and driver
controls in that project. Keep private media, raw traces, machine paths,
screenshots and credentials out of the register.
