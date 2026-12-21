# Contributing

Read [AGENTS.md](AGENTS.md) for the scope, seven emulation rules and local checks.
Use a topic branch and English Conventional Commits with a subject of at most
100 characters. Keep changes small enough to isolate the first failing test.

For an emulation change, give the machine configuration, exact test command,
observed result before and after the change, and the reference for the expected
result. Prefer a synthetic guest. Keep [private media](evidence/README.md) local.

Use locked builds and follow the [dependency policy](DEPENDENCY_POLICY.md).
Review [CI](CI.md) before submitting. No historical milestone IDs are required.
