# Contributing

Read [AGENTS.md](AGENTS.md) for the scope, seven emulation rules and local checks.
Use a topic branch and English Conventional Commits with a subject of at most
100 characters. Keep changes small enough to isolate the first failing test.

For an emulation change, give the machine configuration, exact test command,
observed result before and after the change, and the reference for the expected
result. Prefer a synthetic guest. Keep [private media](evidence/README.md) local.

Use locked builds and follow the [dependency policy](DEPENDENCY_POLICY.md).
Review [CI](CI.md) before submitting. No historical milestone IDs are required.

## Contribution licence

Read [version 1](CONTRIBUTION-LICENSE.md) or the [German text](CONTRIBUTION-LICENSE.de.md).
By accepting, you license your contribution to everyone under
[Apache-2.0](LICENSES/Apache-2.0.txt). Rumiga as a whole remains GPL-3.0-only.

1. Identify third-party material, its origin and licence in the PR. Disclose
   AI assistance, review the result and verify you can grant the necessary
   rights. Keep AI tools out of author fields and attribution trailers.
2. Use an email linked to your GitHub account and sign off each commit with
   `git commit -s`. Each human co-author must provide a matching `Signed-off-by:`
   for their own `Co-authored-by:` email.
3. The PR opener, each author and each co-author must each post a separate,
   unedited top-level comment from their own GitHub account on every PR.
   If you have no identified historical contributions, post exactly this text.

```text
I accept CONTRIBUTION-LICENSE v1 and license my contribution to this pull request to everyone under Apache-2.0.
```

If the check identifies earlier work, verify the commit list and copy the
complete declaration from its summary, including the historical grant and
links. Resolve any errors before accepting. For the same list on a later PR,
use the current declaration above, a blank line and
`Previous historical grant: <comment URL>`. Link your original, unedited
top-level comment in a different PR. To correct a mistake, post a new comment.

The owner (`metaneutrons`) is exempt for their own work, including on forks.
Dependabot is exempt for its own work on same-repository PRs opened by the
owner or Dependabot. Preserve external authorship, co-authorship and sign-offs
through fixes, rebases and squash merges. Never sign for another person.
Check `contribution-licence/v1` on the current PR head once the
[workflow is deployed](CI.md#contribution-licence-rollout).

When redistributing under Apache-2.0, include the licence, mark changed files
and preserve applicable notices, attribution and NOTICE contents.
