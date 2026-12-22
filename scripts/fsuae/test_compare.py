# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the private comparison protocol without a ROM or either emulator."""
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import patch

import compare


def trace(path, *changes):
    rows = [[0] * len(compare.FIELDS) for _ in range(5)]
    for i, row in enumerate(rows):
        row[0] = int(i == 4)
        row[1] = i
        row[5] = i * 10
    for index, field, value in changes:
        rows[index][compare.FIELDS.index(field)] = value
    path.write_bytes(b"".join(compare.ROW.pack(*row) for row in rows))


class Comparison(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.left = Path(directory.name) / "reference"
        self.right = Path(directory.name) / "candidate"
        trace(self.left)
        self.output = io.StringIO()

    def compare(self):
        with patch.multiple(compare, DISPATCHES=4, FRAMES=1), redirect_stdout(self.output):
            return compare.compare(self.left, self.right)

    def test_reset_and_clock_origin(self):
        trace(self.left, (0, "SR", 0x2700), (1, "SR", 0x2700))
        trace(self.right, (0, "opcode", compare.MISSING), (0, "SR", 0x2704), (1, "SR", 0x2704),
              *((i, "clocks", i * 10 + 8) for i in range(5)))
        self.assertEqual(self.compare(), (4, 4, 4))
        self.assertIn("Matching field lengths: 1/1. Final Rumiga drift: +0", self.output.getvalue())
        self.assertRegex(self.output.getvalue(), r"relative clocks\s+-\s+1/1")

    def test_unrelated_reset_flag_differences_count(self):
        trace(self.right, (1, "SR", 0x2000))
        self.assertEqual(self.compare(), (1, 4, 4))

    def test_cpu_and_timing_prefixes_are_independent(self):
        for field, value in (("D0", 8), ("A7", 9), ("SR", 4), ("opcode", compare.MISSING)):
            with self.subTest(field=field):
                trace(self.right, (1, "clocks", 18), (2, field, value), (3, "PC", 42))
                self.assertEqual(self.compare(), (2, 3, 1))

    def test_incomplete_or_reordered_capture_fails(self):
        trace(self.right)
        self.right.write_bytes(self.right.read_bytes()[:-1])
        with self.assertRaisesRegex(ValueError, "trace size"):
            self.compare()
        for change in ((3, "dispatches", 2), (4, "frame", 2)):
            trace(self.right, change)
            with self.assertRaisesRegex(ValueError, "nonconsecutive"):
                self.compare()


if __name__ == "__main__":
    unittest.main()
