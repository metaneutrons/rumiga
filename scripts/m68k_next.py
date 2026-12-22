#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Rebuild metaneutrons/m68k-rs:next from published branches without checking them out."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

# Merge prerequisites before dependants. No patches live exclusively on next.
TOPICS = {
    "fix/68000-jsr-prefetch": None,
    "fix/step-interrupt-entry": None,
    "fix/68060-halt": "fix/step-interrupt-entry",
    "feat/sampled-ipl": "fix/step-interrupt-entry",
    "feat/68000-bus-timing": None,
    "fork/portable-interpreter": "feat/sampled-ipl",
    "fork/state-access": "fork/portable-interpreter",
}


def git(repo, *args, **kwargs):
    return subprocess.check_output(
        ["git", "-C", repo, *args], text=True, **kwargs
    ).strip()


def require_remote(repo, remote, owner, *options):
    url = git(repo, "remote", "get-url", *options, remote).removesuffix(".git")
    if url not in (f"https://github.com/{owner}/m68k-rs", f"git@github.com:{owner}/m68k-rs"):
        raise SystemExit(f"Unexpected {remote} repository for {owner}")


def ancestor(repo, older, newer):
    result = subprocess.run(
        ["git", "-C", repo, "merge-base", "--is-ancestor", older, newer], check=False
    )
    if result.returncode not in (0, 1):
        raise SystemExit("Cannot determine branch ancestry")
    return result.returncode == 0


def merge(repo, head, branch, tip):
    # Reject conflicts. Never publish a partial tree or carry a manual resolution.
    try:
        tree = git(repo, "merge-tree", "--write-tree", head, tip)
    except subprocess.CalledProcessError as error:
        raise SystemExit(f"Rebase {branch} before rebuilding next.\n{error.output}") from error
    if tree == git(repo, "rev-parse", f"{head}^{{tree}}"):
        raise SystemExit(f"{branch} adds no changes. Check for an upstream squash or duplicate.")
    # Same inputs and Git identity yield the same integration commit on repeat runs.
    stamp = max(int(git(repo, "show", "-s", "--format=%ct", ref)) for ref in (head, tip))
    date = f"@{stamp} +0000"
    return git(
        repo, "commit-tree", tree, "-p", head, "-p", tip,
        "-m", f"Merge branch '{branch}' into next",
        env=dict(os.environ, GIT_AUTHOR_DATE=date, GIT_COMMITTER_DATE=date),
    )


def verify(repo, head):
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp) / "candidate"
        git(repo, "worktree", "add", "--detach", path, head)
        try:
            for features in ([], ["--no-default-features", "--features", "no_std"]):
                subprocess.run(
                    ["cargo", "test", "--locked", "--quiet", *features],
                    cwd=path, check=True,
                )
        finally:
            git(repo, "worktree", "remove", path)


def check_history(repo, master, previous):
    """Do not overwrite a hand-written commit during a rebuild."""
    history = git(repo, "log", "--first-parent", "--format=%P%x09%s", f"{master}..{previous}")
    for line in history.splitlines():
        parents, _, subject = line.partition("\t")
        if len(parents.split()) != 2 or not subject.startswith("Merge branch '"):
            raise SystemExit("Unexpected commit on next. Preserve it on a topic branch first.")


def build(repo, master, branches):
    """Stop before publishing if any patch is stale or already incorporated."""
    if not ancestor(repo, branches["master"], master):
        raise SystemExit("The fork master has diverged from upstream")
    if previous := branches.get("next"):
        check_history(repo, master, previous)
    head = master
    for branch, base in TOPICS.items():
        if branch not in branches:
            raise SystemExit(f"Missing published branch {branch}")
        tip = branches[branch]
        if base and not ancestor(repo, branches[base], tip):
            raise SystemExit(f"Rebase {branch} on the latest {base}")
        if ancestor(repo, tip, master):
            raise SystemExit(f"Already upstream. Retire {branch} before rebuilding.")
        head = merge(repo, head, branch, tip)
    return head


def fetch(repo):
    require_remote(repo, "upstream", "benletchford")
    require_remote(repo, "origin", "metaneutrons")
    require_remote(repo, "origin", "metaneutrons", "--push", "--all")
    git(repo, "fetch", "--no-tags", "upstream", "master:refs/remotes/upstream/master")
    git(repo, "fetch", "--prune", "--no-tags", "origin", "+refs/heads/*:refs/remotes/origin/*")
    refs = git(
        repo, "for-each-ref", "--format=%(refname:strip=3) %(objectname)", "refs/remotes/origin"
    )
    return dict(line.split() for line in refs.splitlines())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("repo", type=Path, help="Local clone of the m68k-rs fork")
    parser.add_argument("--publish", action="store_true", help="Update the fork after tests")
    args = parser.parse_args()
    repo = args.repo.resolve()
    branches = fetch(repo)
    master = git(repo, "rev-parse", "refs/remotes/upstream/master")
    head = build(repo, master, branches)
    print(f"master {master}\nnext   {head}", flush=True)
    verify(repo, head)
    if args.publish:
        # Keep pinned revisions fetchable after a later rebuild replaces next.
        lease = f"--force-with-lease=refs/heads/next:{branches.get('next', '')}"
        git(
            repo, "push", "--atomic", lease, "origin",
            f"{master}:refs/heads/master", f"{head}:refs/heads/next",
            f"{head}:refs/tags/rumiga/{head}",
        )
        print(f"Published {head}")


if __name__ == "__main__":
    main()
