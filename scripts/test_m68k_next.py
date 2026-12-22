#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the fork rebuild with local Git objects and no remote access."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import m68k_next as fork


class RebuildTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name)
        fork.git(self.repo, "init", "-q")
        fork.git(self.repo, "config", "user.name", "Integration test")
        fork.git(self.repo, "config", "user.email", "test@example.invalid")
        self.base = self.commit("base")
        self.first = self.commit("fix", self.base)
        self.second = self.commit("feature", self.first)
        self.branches = {"master": self.base, "fix": self.first, "feature": self.second}
        topics = patch.object(fork, "TOPICS", {"fix": None, "feature": "fix"})
        topics.start()
        self.addCleanup(topics.stop)

    def commit(self, value, parent=None):
        path = self.repo / "file"
        path.write_text(value, encoding="utf-8")
        fork.git(self.repo, "add", "file")
        tree = fork.git(self.repo, "write-tree")
        parents = ["-p", parent] if parent else []
        return fork.git(self.repo, "commit-tree", tree, *parents, "-m", value)

    def test_repeatable_merge_only_history(self):
        result = fork.build(self.repo, self.base, self.branches)
        self.branches["next"] = result
        self.assertEqual(fork.build(self.repo, self.base, self.branches), result)
        self.assertEqual(fork.git(self.repo, "show", f"{result}:file"), "feature")
        commits = fork.git(self.repo, "log", "--first-parent", "--format=%P",
                           f"{self.base}..{result}").splitlines()
        self.assertEqual([line.split()[1] for line in commits], [self.second, self.first])

    def test_refuse_direct_commit_on_next(self):
        self.branches["next"] = self.commit("unique", self.base)
        with self.assertRaisesRegex(SystemExit, "Unexpected commit"):
            fork.build(self.repo, self.base, self.branches)

    def test_refuse_stale_dependent_branch(self):
        self.branches["feature"] = self.commit("stale", self.base)
        with self.assertRaisesRegex(SystemExit, "Rebase feature"):
            fork.build(self.repo, self.base, self.branches)

    def test_refuse_missing_or_merged_fix(self):
        with self.assertRaisesRegex(SystemExit, "Already upstream"):
            fork.build(self.repo, self.first, self.branches)
        del self.branches["fix"]
        with self.assertRaisesRegex(SystemExit, "Missing published branch"):
            fork.build(self.repo, self.base, self.branches)

    def test_refuse_conflict_and_squash(self):
        conflicting = self.commit("other", self.base)
        with self.assertRaisesRegex(SystemExit, "Rebase fix"):
            fork.build(self.repo, conflicting, self.branches)
        squash = self.commit("fix", conflicting)
        with self.assertRaisesRegex(SystemExit, "adds no changes"):
            fork.build(self.repo, squash, self.branches)


if __name__ == "__main__":
    unittest.main()
