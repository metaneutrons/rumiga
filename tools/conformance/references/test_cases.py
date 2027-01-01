"""Offline checks for media, inputs and the two reserved workloads."""

import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cold


class CaseTests(unittest.TestCase):
    def test_public_manifests(self):
        matrix, holdouts = cold.definitions()
        self.assertEqual(len(matrix["case"]), 7)
        self.assertEqual(set(holdouts), {"reserve000", "reserve020"})
        self.assertEqual(matrix["case"]["stardust"]["checkpoints"][-1], 8100)

    def test_corruption(self):
        for file, old, new in [
            ("matrix.toml", "[1364,6]", "[1364,0]"),
            ("matrix.toml", "[1, 33, 500", "[1, 33, 33"),
            ("holdouts.toml", 'disk = "install314"', 'disk = "wb13"'),
            ("inputs/stardust-level.input", "7950", "7951"),
        ]:
            with self.subTest(file=file), tempfile.TemporaryDirectory() as root:
                cases = Path(root) / "cases"
                shutil.copytree(cold.CASES, cases)
                path = cases / file
                path.write_text(path.read_text().replace(old, new))
                with patch.object(cold, "CASES", cases), self.assertRaises(ValueError):
                    cold.definitions()

    def test_required_media(self):
        matrix, _ = cold.definitions()
        case = matrix["case"]["stock"]
        with patch.dict(os.environ, {}, clear=True):
            with self.assertRaises(FileNotFoundError):
                cold.resolve(matrix, case)
            os.environ["RUMIGA_MEDIA_A500"] = __file__
            with self.assertRaises(ValueError):
                cold.resolve(matrix, case)

    def test_reserve_cannot_be_sampled(self):
        args = [
            "cold.py",
            "reserve000",
            "--engine",
            "win",
            "--ref",
            ".",
            "--prefix",
            "1",
            "--qualification",
        ]
        with (
            patch.object(sys, "argv", args),
            patch.object(cold, "resolve", return_value={}),
            patch("sys.stderr"),
            self.assertRaises(SystemExit) as error,
        ):
            cold.main()
        self.assertEqual(error.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
