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

The required `contribution-licence/v1` check runs on every PR.
**The owner (`metaneutrons`) needs neither a CLA comment nor a commit
sign-off for their own work**, including on forks. Dependabot is exempt
for its own work on same-repository PRs opened by the owner or Dependabot.

Exemptions apply to individuals. External contributors still need their own
evidence on owner-opened PRs and after maintainer fixes or rebases. Preserve
external authorship, co-authorship and sign-offs. Never sign for someone else.

Everyone must identify third-party material, its origin and licence in the PR.
Disclose AI assistance, review the result and verify you hold the necessary
rights. Keep AI tools out of author fields and attribution trailers.

### External contributors

Read [version 1](CONTRIBUTION-LICENSE.md) or the [German text](CONTRIBUTION-LICENSE.de.md).
By accepting, you license your contribution to everyone under
[Apache-2.0](LICENSES/Apache-2.0.txt). Rumiga as a whole remains GPL-3.0-only.

1. External commit authors and co-authors must use an email linked to their
   GitHub account. Sign off your commits with `git commit -s`. For co-authored
   commits, provide a matching `Signed-off-by:` for your `Co-authored-by:` email.
2. Each external PR opener, author and co-author must post an unedited top-level
   comment from their own GitHub account on every PR. If you have no identified
   historical contributions, post exactly this text.

```text
I accept CONTRIBUTION-LICENSE v1 and license my contribution to this pull request to everyone under Apache-2.0.
```

If the check identifies earlier work, verify the commit list and copy the
complete declaration from its summary, including the historical grant and
links. Resolve any errors before accepting. For the same list on a later PR,
use the current declaration above, a blank line and
`Previous historical grant: <comment URL>`. Link your original, unedited
top-level comment in a different PR. To correct a mistake, post a new comment.

When redistributing under Apache-2.0, include the licence, mark changed files
and preserve applicable notices, attribution and NOTICE contents.
