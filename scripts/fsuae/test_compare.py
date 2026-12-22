# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the private comparison protocol without a ROM or either emulator."""
import argparse
import io
import os
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest.mock import patch

import compare
import record


def trace(path, *changes):
    rows = [[0] * len(compare.FIELDS) for _ in range(5)]
    for i, row in enumerate(rows):
        row[0] = int(i == 4)
        row[1] = i
        row[5] = i * 10
    for index, field, value in changes:
        rows[index][compare.FIELDS.index(field)] = value
    path.write_bytes(b"".join(compare.ROW.pack(*row) for row in rows))


class BootProfile(unittest.TestCase):
    def test_workbench_requires_a_dd_image_and_keeps_empty_traces_separate(self):
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "boot.adf"
            with patch.object(record, "ADF", disk), patch("sys.argv", ["record.py"]):
                _, empty = record.profile(argparse.ArgumentParser())
                self.assertEqual(empty, record.OUT)
                with patch("sys.argv", ["record.py", "--workbench"]):
                    for invalid in (None, b"short"):
                        if invalid is not None:
                            disk.write_bytes(invalid)
                        with redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                            record.profile(argparse.ArgumentParser())
                    disk.write_bytes(bytes(901120))
                    _, boot = record.profile(argparse.ArgumentParser())
                    self.assertEqual(boot, empty / "workbench13")

    def test_reference_binary_must_be_a_local_file(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory).resolve()
            program = output / f"fs-uae-{record.VERSION}" / "fs-uae"
            program.parent.mkdir()
            with patch.object(record, "OUT", output):
                with self.assertRaisesRegex(ValueError, "local FS-UAE"):
                    record.reference_binary()
                program.symlink_to(record.MOUSE_INPUT)
                with self.assertRaisesRegex(ValueError, "local FS-UAE"):
                    record.reference_binary()
                program.unlink()
                program.touch()
                self.assertEqual(record.reference_binary(), program)

    def test_interactive_boot_has_its_own_reference_and_input(self):
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "boot.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            with patch.object(record, "ADF", disk), patch("sys.argv", ["record.py", "--interactive"]):
                args, out = record.profile(argparse.ArgumentParser())
            self.assertTrue(args.workbench)
            self.assertEqual(out, record.OUT / "workbench13-mouse")
        with patch.dict(os.environ, RUMIGA_MOUSE_INPUT="other", RUMIGA_FIELDS="9"):
            self.assertNotIn("RUMIGA_MOUSE_INPUT", record.trace_env(False))
            self.assertEqual(record.trace_env(False)["RUMIGA_FIELDS"], "1200")
            env = record.trace_env(True)
            self.assertEqual(env["RUMIGA_MOUSE_INPUT"], str(record.MOUSE_INPUT))
            self.assertEqual(env["RUMIGA_FIELDS"], "4000")

    def test_changed_inputs_stop_comparison_before_launch(self):
        for mouse, message in [(False, "different disk images"), (True, "different mouse input")]:
            with self.subTest(mouse=mouse), tempfile.TemporaryDirectory() as directory:
                out = Path(directory)
                disk = out / "boot.adf"
                disk.write_bytes(bytes(record.ADF_SIZE))
                (out / "adf.sha256").write_text(record.digest(disk))
                trace(out / "fsuae-full.bin")
                if mouse:
                    (out / "input.sha256").write_text("different")
                else:
                    disk.write_bytes(b"X" + bytes(record.ADF_SIZE - 1))
                options = argparse.Namespace(workbench=True, interactive=mouse, check=False)
                error = io.StringIO()
                with (patch.object(compare, "ADF", disk),
                      patch.object(compare, "profile", return_value=(options, out)),
                      patch.object(compare.subprocess, "run") as run,
                      redirect_stderr(error), self.assertRaises(SystemExit)):
                    compare.main()
                self.assertIn(message, error.getvalue())
                run.assert_not_called()


class Comparison(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.left = Path(directory.name) / "reference"
        self.right = Path(directory.name) / "candidate"
        trace(self.left)
        self.output = io.StringIO()

    def compare(self, *, check_fields=False):
        with redirect_stdout(self.output):
            return compare.compare(self.left, self.right, fields=1, check_fields=check_fields)

    def test_clock_origin_is_relative(self):
        trace(self.right, *((i, "clocks", i * 10 + 8) for i in range(5)))
        self.assertEqual(self.compare(check_fields=True), {})
        self.assertIn("Matching field lengths: 1/1. Final Rumiga drift: +0", self.output.getvalue())
        self.assertRegex(self.output.getvalue(), r"relative clocks\s+-\s+1/1")

    def test_no_reset_exceptions(self):
        for field, a, b in (("opcode", 0x4e71, compare.MISSING), ("SR", 0x2700, 0x2704)):
            with self.subTest(field=field):
                trace(self.left, (0, field, a))
                trace(self.right, (0, field, b))
                with self.assertRaisesRegex(SystemExit, f"{field} differs at dispatch 0"):
                    self.compare(check_fields=True)

    def test_rejects_a_transient_difference_even_if_the_field_matches(self):
        for field in compare.FIELDS[2:]:
            with self.subTest(field=field):
                trace(self.right, (3, field, 1))
                with self.assertRaisesRegex(SystemExit, "differs at dispatch 3"):
                    self.compare(check_fields=True)

    def test_reports_first_differences_up_to_pc_split(self):
        trace(self.right, (1, "clocks", 18), (2, "D0", 8), (2, "A7", 9),
              (2, "SR", 4), (2, "opcode", compare.MISSING), (3, "PC", 42))
        differences = self.compare()
        self.assertEqual({name: row[0] for name, row in differences.items()}, {
            "relative clocks": 1, "D0": 2, "A7": 2, "SR": 2, "opcode": 2, "PC": 3,
        })

    def test_checks_field_samples_independently_of_instructions(self):
        for field in ("clocks", "INTENA", "INTREQ", "Copper PC", "COP1LC", "COP2LC", "DMACON"):
            with self.subTest(field=field):
                trace(self.right, (4, field, 1))
                self.assertEqual(self.compare(), {})
                with self.assertRaisesRegex(SystemExit, "field"):
                    self.compare(check_fields=True)

    def test_cached_blitter_status_is_reported_separately_from_dma_control(self):
        trace(self.left, (1, "DMACON", 0x6000), (4, "DMACON", 0x6000))
        trace(self.right)
        self.assertEqual(self.compare(check_fields=True), {"DMACON": (1, 0x6000, 0)})
        self.assertRegex(self.output.getvalue(), r"DMACON\s+1\s+0/1")
        self.assertIn("Matching DMA control bits: 1/1", self.output.getvalue())
        trace(self.right, (1, "DMACON", 0x100))
        with self.assertRaisesRegex(SystemExit, "DMA control differs at dispatch 1"):
            self.compare(check_fields=True)

    def test_only_the_two_blitter_bits_can_be_ignored(self):
        for bit in (0x0800, 0x1000, 0x8000):
            with self.subTest(bit=bit):
                trace(self.right, (2, "DMACON", bit))
                with self.assertRaisesRegex(SystemExit, "DMA control differs at dispatch 2"):
                    self.compare(check_fields=True)

    def test_invalid_field_count_is_not_an_instruction_difference(self):
        trace(self.right, (4, "dispatches", 42))
        with self.assertRaisesRegex(ValueError, "wrong dispatch count"):
            self.compare()

    def test_matching_short_traces_fail_the_selected_profile(self):
        trace(self.right)
        with self.assertRaisesRegex(ValueError, "incomplete trace"):
            compare.compare(self.left, self.right, fields=4000, check_fields=True)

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
