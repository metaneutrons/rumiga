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

    def compare(self, *, check_fields=False):
        with patch.multiple(compare, DISPATCHES=4, FRAMES=1), redirect_stdout(self.output):
            return compare.compare(self.left, self.right, check_fields=check_fields)

    def test_reset_and_clock_origin(self):
        trace(self.left, (0, "SR", 0x2700), (1, "SR", 0x2700))
        trace(self.right, (0, "opcode", compare.MISSING), (0, "SR", 0x2704), (1, "SR", 0x2704),
              *((i, "clocks", i * 10 + 8) for i in range(5)))
        self.assertEqual(self.compare(check_fields=True), dict.fromkeys(compare.PREFIXES, 4))
        self.assertIn("Matching field lengths: 1/1. Final Rumiga drift: +0", self.output.getvalue())
        self.assertRegex(self.output.getvalue(), r"relative clocks\s+-\s+1/1")

    def test_checks_field_samples_independently_of_instruction_prefixes(self):
        for field, failure in (
            ("clocks", "field timing"),
            ("dispatches", "dispatch count differs"),
            ("Copper PC", "Copper PC differs"),
        ):
            with self.subTest(field=field):
                trace(self.right, (4, field, 42))
                self.assertEqual(self.compare(), dict.fromkeys(compare.PREFIXES, 4))
                with self.assertRaisesRegex(SystemExit, failure):
                    self.compare(check_fields=True)

    def test_dma_control_and_cached_blitter_status_are_distinct(self):
        for value, matches in ((0x6000, 1), (0x6100, 0)):
            with self.subTest(value=value):
                self.output = io.StringIO()
                trace(self.left, (4, "DMACON", value))
                trace(self.right)
                self.compare()
                self.assertRegex(self.output.getvalue(), r"DMACON\s+1\s+0/1")
                self.assertIn(f"Matching DMA control bits: {matches}/1", self.output.getvalue())

    def test_unrelated_reset_flag_differences_count(self):
        trace(self.right, (1, "SR", 0x2000))
        self.assertEqual(self.compare()['CPU'], 1)

    def test_cpu_and_timing_prefixes_are_independent(self):
        for field, value in (("D0", 8), ("A7", 9), ("SR", 4), ("opcode", compare.MISSING)):
            with self.subTest(field=field):
                trace(self.right, (1, "clocks", 18), (2, field, value), (3, "PC", 42))
                self.assertEqual(self.compare(), {
                    "CPU": 2, "PC": 3, "relative clocks": 1, "VPOS": 3, "INTREQ": 3, "Copper PC": 3,
                })

    def test_irq_and_beam_are_checked_even_when_cpu_matches(self):
        trace(self.right, (1, "INTREQ", 8), (2, "VPOS", 1), (3, "Copper PC", 12))
        self.assertEqual(self.compare(), {
            "CPU": 4, "PC": 4, "relative clocks": 4, "VPOS": 2, "INTREQ": 1, "Copper PC": 3,
        })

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
