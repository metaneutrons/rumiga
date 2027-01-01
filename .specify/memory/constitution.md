# Rumiga constitution

Initial design baseline · version 1.0.0 · 2027-01-01. This version identifies the
rules, independently of any emulator release.

## I. Hardware decides behavior

Model physical causes. A reproducible observation can challenge either the
implementation or the reference. Never repair guest state or tune execution for
particular software. Hardware correctness precedes speed and feature breadth.

## II. One owner per decision

One machine timeline orders externally visible effects. Each physical bus has
one authority for grants. Each latch has one writer. Every component can be
driven through explicit inputs and inspected without advancing it. Optimizations
must preserve the observable sequence of the simple execution path.

## III. Portable, composable hardware

The hardware libraries are safe Rust, usable with `no_std` and a bounded,
declared storage budget. Model and revision selection is runtime data within
the compiled capabilities. Shared hardware behavior has a single implementation.

## IV. Host independence

The machine owns complete, restorable hardware state. The host owns wall time,
files, persistent encodings, policy and presentation. Replaying a fixed initial
state and timestamped inputs must be independent of host scheduling.

## V. Evidence before claims

Every behavioral change needs a reproducer, a reference and an executable
regression. Preserve the first difference. Distinguish reproducibility from
agreement and agreement from proof of physical behavior.

## Engineering and review

Use the repository's AGENTS.md for dependency, review, test and publication
rules. The source-only design has no distribution channel. Apply the hardened
profile before distributing binaries, including verified provenance, SBOM,
signed artifacts and retrieval checks. Never publish implicitly.

Use Spec Kit for a new subsystem, migration or cross-crate contract change.
Requirements own acceptance, the plan and its linked contracts own design,
tasks own implementation status. Use tracking.md to connect one epic and one
issue per milestone when a forge is in scope. Small corrections with unchanged
contracts need only their tests and review. A change to these principles must
explain the trade-off, update affected specifications and tests together, and
receive explicit maintainer approval. Version incompatible changes as major,
new obligations as minor and editorial corrections as patch.
