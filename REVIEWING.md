# Reviewing changes

Reproduce the regression with the supplied command. Check the named reference
and the exact machine configuration. Confirm the fix generalizes to a second
input or boundary case. Reject guest-specific writes and forced boot progress.

Check deterministic replay, the portable build and the distinction between
measured, skipped and verified behavior. Flag private inputs, unrelated scope
and any exceptions to [the project rules](AGENTS.md).
