"""Offline pass and fail controls for the conformance register."""

import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import findings as f


class Findings(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.folder = self.root / f.FOLDER
        self.folder.mkdir(parents=True)
        (self.folder / "catalog.toml").write_text("""
[references]
board = "case.md"
[probes.edge]
guide = "case.md#first-edge"
command = "cargo test --locked"
""")
        (self.root / "case.md").write_text("## First edge\n")
        (self.root / "test.rs").write_text("#[test]\nfn at_edge() {}\nfn helper() {}")
        (self.folder / "CIA-001.toml").write_text("""
id = "CIA-001"
title = "Read | sample"
priority = "P1"
kind = "implementation-defect"
status = "open"
scope = "current"
baseline = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
profile = "A500"
probe = "edge"
evidence = "case.md#first-edge"
first = "IRQ before read"
decision = "Check phase"
next = "Sample either side"
close_when = "Read within one CCK"
[results]
board = "DIFFERENT one tick"
""")
        self.catalog, self.records = f.load(self.root)
        self.row = self.records["CIA-001"]

    def test_index_is_stable_and_checked_without_rewriting(self):
        index = self.root / f.INDEX
        index.write_text(f.render(self.records), encoding="utf-8")
        self.assertIn(r"Read \| sample", index.read_text(encoding="utf-8"))
        f.check_index(self.root, self.records)
        self.row["priority"] = "P2"
        with self.assertRaisesRegex(ValueError, "stale"):
            f.check_index(self.root, self.records)
        self.assertIn("P1", index.read_text(encoding="utf-8"))

    def test_invalid_records(self):
        for change in (
            {"id": "CIA-1"},
            {"priority": "high"},
            {"baseline": "main"},
            {"status": "fixed"},
            {"kind": "timing"},
            {"scope": "private"},
            {"probe": "missing"},
            {"next": ""},
            {"results": {}},
            {"results": {"unknown": "EXACT test"}},
            {"results": {"board": "PASS test"}},
            {"results": {"board": "MEASURED"}},
            {"waiver": True},
            {"evidence": "#empty"},
            {"evidence": "case.md#wrong"},
            {"evidence": "../case.md"},
            {"evidence": "/etc/passwd"},
            {"test": "test.rs#helper"},
            {"test": "m68k:../test.rs#at_edge"},
            {"issues": ["http://example.org"]},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                f.validate(self.root, self.row | change, self.catalog)
        del self.row["next"]
        with self.assertRaisesRegex(ValueError, "missing next"):
            f.validate(self.root, self.row, self.catalog)

    def test_closure_requires_regression_and_retains_history(self):
        self.row.update(status="resolved", resolution="Hold IRQ")
        with self.assertRaisesRegex(ValueError, "regression"):
            f.validate(self.root, self.row, self.catalog)
        self.row.update(test="test.rs#at_edge")
        f.validate(self.root, self.row, self.catalog)
        self.row.update(status="verified")
        with self.assertRaisesRegex(ValueError, "pending"):
            f.validate(self.root, self.row, self.catalog)
        del self.row["next"]
        f.validate(self.root, self.row, self.catalog)
        self.assertIn("## Verified (1)", f.render(self.records))
        del self.row["resolution"]
        with self.assertRaisesRegex(ValueError, "resolution"):
            f.validate(self.root, self.row, self.catalog)

    def test_file_identity(self):
        path = self.folder / "CIA-001.toml"
        other = self.folder / "CIA-002.toml"
        other.write_bytes(path.read_bytes())
        with self.assertRaisesRegex(ValueError, "duplicate"):
            f.load(self.root)
        path.unlink()
        with self.assertRaisesRegex(ValueError, "filename"):
            f.load(self.root)

    def test_related_finding_must_exist_and_be_distinct(self):
        path = self.folder / "CIA-001.toml"
        original = path.read_text()
        for other in ("CIA-001", "CIA-099"):
            path.write_text(f'related = ["{other}"]\n' + original)
            with self.assertRaisesRegex(ValueError, "related"):
                f.load(self.root)

    def test_no_silent_removal(self):
        with patch.object(
            f.subprocess, "check_output", return_value=f"{f.FOLDER}/CIA-001.toml\n"
        ):
            f.check_history(self.records, "0" * 40)
            with self.assertRaisesRegex(ValueError, "removed"):
                f.check_history({}, "0" * 40)
            with self.assertRaisesRegex(ValueError, "base commit"):
                f.check_history(self.records, "HEAD")

    def test_body_declarations(self):
        for body in ("Docs", "Findings: none", "DIFFERENT\nFindings: CIA-001"):
            f.check_pr(body, self.records)
        for body in (
            "Findings:",
            "Findings: CIA-002",
            "UNOBSERVED",
            "DIFFERENT\nFindings:none",
            "Findings: CIA-001, CIA-001",
            "Findings: none\nFindings: CIA-001",
        ):
            with self.subTest(body=body), self.assertRaises(ValueError):
                f.check_pr(body, self.records)

    def test_cpu_source_is_checked_offline(self):
        import json

        package = {"name": "m68k", "manifest_path": str(self.root / "Cargo.toml")}
        (self.root / "tests").mkdir()
        (self.root / "test.rs").rename(self.root / "tests/edge.rs")
        with patch.object(
            f.subprocess,
            "check_output",
            return_value=json.dumps({"packages": [package]}),
        ):
            self.row["test"] = "m68k:tests/edge.rs#at_edge"
            f.check_cpu_tests(self.records)
            self.row["test"] = "m68k:tests/edge.rs#removed"
            with self.assertRaisesRegex(ValueError, "missing Rust test"):
                f.check_cpu_tests(self.records)


if __name__ == "__main__":
    unittest.main()
