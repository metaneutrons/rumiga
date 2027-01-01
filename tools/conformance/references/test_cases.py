"""Offline checks for media, inputs, holdouts and raw video comparison."""

import io
import os
import shutil
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cold
import denise
import ports
import sprites


class PortTests(unittest.TestCase):
    def test_move_width_register_and_pc_are_observable(self):
        rows = [
            "32 pc fc0008 2700 0 0 0 0 4000",
            "152 pc fc000e 2708 0 0 abcd55 0 4000",
            "224 pc fc0014 2708 0 0 abcd55 12fabc 4000",
        ]
        program = "1039 00bf ec01 3239 00df f012"
        self.assertEqual(ports.reads(program, rows), ["fc0008 55", "fc000e fabc"])
        with self.assertRaises(ValueError):
            ports.reads(program.replace("3239", "4e75"), rows)


class VideoTests(unittest.TestCase):
    def test_last_dot_of_second_row_is_observed(self):
        image = bytes(denise.FIELD * 2)
        with patch("sys.stdout", new_callable=io.StringIO) as log:
            self.assertEqual(denise.verdict("case", "ref", image, image), 0)
            self.assertEqual(
                denise.verdict("case", "ref", image, image[:-1] + b"\x80"), 1
            )
            self.assertIn("x=751 y=571 VPOS=311", log.getvalue())
        with self.assertRaises(ValueError):
            denise.verdict("case", "ref", image[:-2], image)

    def test_collision_words_are_checked_even_after_a_timing_difference(self):
        expected = ["97808 pc fc2f62 2708 0 20 8023 8001 4000"]
        other = ["97800 pc fc2f62 2708 0 20 8023 8001 4000"]
        with patch("sys.stdout", new_callable=io.StringIO):
            self.assertFalse(sprites.collisions("single", "ref", expected, other))
            for value in ("8023", "8001"):
                changed = [other[0].replace(value, "8000")]
                self.assertTrue(sprites.collisions("single", "ref", expected, changed))

    def test_field_framing(self):
        field = b"probe\n" + bytes(denise.FIELD)
        for data in (field[:-1], field + b"!", b"wrong\n" + field):
            with (
                patch.object(
                    denise.bitplanes, "programs", return_value=[("probe", "")]
                ),
                self.assertRaises(ValueError),
            ):
                list(denise.candidate(data))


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
