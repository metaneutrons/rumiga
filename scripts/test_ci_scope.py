"""Exercise change classification and the actual hosted aggregate step."""
import os
from pathlib import Path
import runpy
import subprocess
import textwrap
import unittest
from unittest.mock import patch

DOCS_ONLY = runpy.run_path(str(Path(__file__).with_name("ci_scope.py")))["docs_only"]
WORKFLOW = Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml"


class ScopeTests(unittest.TestCase):
    @patch("subprocess.run")
    def test_diff(self, run):
        run.return_value.returncode = 0
        for paths, expected in [
            (b"README.md\0docs/design/jump.md\0.github/ISSUE_TEMPLATE/bug.yml\0", True),
            (b"README.md\0src/lib.rs\0", False),
            (b".github/workflows/ci.yml\0", False),
            (b"src/\nREADME.md\0", False),
            (b"CONTRIBUTION-LICENSE.md\0", False),
            (b"docs/test.py\0", False),
            (b"", False),
        ]:
            with self.subTest(paths=paths):
                run.return_value.stdout = paths
                self.assertEqual(DOCS_ONLY("pull_request", "a" * 40), expected)
        self.assertIn("--no-renames", run.call_args.args[0])
        run.return_value.stdout = b"README.md\0"
        run.return_value.returncode = 1
        self.assertFalse(DOCS_ONLY("push", "b" * 40))

    @patch("subprocess.run")
    def test_unknown_range(self, run):
        for event, base in [("push", "0" * 40), ("push", ""), ("workflow_dispatch", "a" * 40)]:
            self.assertFalse(DOCS_ONLY(event, base))
        run.assert_not_called()

    def test_aggregate(self):
        job = WORKFLOW.read_text().split("\n  quality-gate:\n")[1]
        script = textwrap.dedent(job.split("        run: |\n", 1)[1])
        for mode, native in [("true", "skipped"), ("false", "success")]:
            results = dict(COMMIT_RESULT="success", LOCKFILE_RESULT="success",
                           SUPPLY_CHAIN_RESULT="success", HOST_RESULT=native,
                           PORTABLE_RESULT=native, COMPATIBILITY_RESULT=native)
            env = dict(os.environ, GITHUB_STEP_SUMMARY=os.devnull, DOCS_ONLY=mode, **results)

            def passes(**changes):
                return subprocess.run(
                    ["bash", "-eu", "-o", "pipefail", "-c", script],
                    env={**env, **changes}, stdout=subprocess.PIPE, check=False,
                ).returncode == 0

            self.assertTrue(passes())
            self.assertFalse(passes(DOCS_ONLY=""))
            for key, expected in results.items():
                for state in {"success", "skipped", "failure", "cancelled"} - {expected}:
                    with self.subTest(mode=mode, key=key, state=state):
                        self.assertFalse(passes(**{key: state}))


if __name__ == "__main__":
    unittest.main()
