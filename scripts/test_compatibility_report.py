"""CLI tests for local measurements. All fixtures are synthetic."""

from contextlib import redirect_stderr, redirect_stdout
import hashlib
from io import StringIO
import json
from pathlib import Path
import runpy
import struct
import tempfile
import unittest
import zlib


ROOT = Path(__file__).resolve().parents[1]
REPORT = runpy.run_path(str(ROOT / "scripts/generate-compatibility-report.py"))["main"]
SCENARIO = "a500-kick13-insert-screen"


def png_fixture():
    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))

    header = struct.pack(">IIBBBBB", 2, 1, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
            + chunk(b"IDAT", zlib.compress(b"\0\xff\0\0\0\0\xff")) + chunk(b"IEND", b""))


class ReportTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.directory = self.root / SCENARIO
        self.directory.mkdir()
        self.image = self.directory / "rumiga.png"
        self.image.write_bytes(png_fixture())
        self.manifest = self.directory / "rumiga.json"
        self.data = {
            "schema": {"id": "rumiga.capture.v1", "version": 1},
            "producer": {"name": "rumiga-desktop", "git_sha": "123456789abc", "git_dirty": False},
            "model": "a500", "cpu": "M68000", "video_standard": "pal",
            "image": "rumiga.png", "image_sha256": hashlib.sha256(png_fixture()).hexdigest(),
            "run": {"frames": 2, "total_cycles": 300000, "stopped": False},
            "replay": {"frames_run": 2},
            "digests": dict.fromkeys(("state", "frame", "media"), "0x0123456789abcdef"),
            "media": {"rom": {"sha256": "a" * 64, "bytes": 262144}},
            "framebuffer": {"distinct_colors": 2, "non_zero_rgb565_pixels": 2},
            "viewport": {"output_width": 2, "output_height": 1},
            "presentation": {"capture_kind": "native-framebuffer"},
            "edge_integrity": {
                "sampled_lines": 1, "mirrored_non_background_pixels": 0,
                "right_edge_wrapped_to_left_pixels": 0, "left_edge_wrapped_to_right_pixels": 0,
                "left_non_background_pixels": 0, "right_non_background_pixels": 1,
            },
            "boot_workarounds": {"forced_cia_timer_start": False,
                                 "forced_cia_timer_start_count": 0, "rom_drive_step_patch": False},
            "network": {"enabled": False}, "gayle_ide": {"disk_inserted": False},
        }

    def run_report(self, *options):
        output = self.root / "report.md"
        diagnostics = StringIO()
        with redirect_stdout(diagnostics), redirect_stderr(diagnostics):
            code = REPORT([
                "--scenario-catalog", str(ROOT / "evidence/scenarios.json"),
                "--evidence-root", str(self.root), "--output", str(output), *options,
            ])
        return code, diagnostics.getvalue(), output.read_text()

    def check_report(self, status, code, *options):
        actual, diagnostics, report = self.run_report("--strict", *options)
        self.assertEqual(actual, code, diagnostics)
        self.assertIn(f"| {SCENARIO} | {status} |", report)

    def test_measurement_is_not_a_compatibility_verdict(self):
        self.manifest.write_text(json.dumps(self.data))
        self.check_report("measured", 0)

    def test_schema_alone_and_malformed_inputs_fail(self):
        for data in ({"schema": self.data["schema"]}, [], None, {"run": True}):
            with self.subTest(data=data):
                self.manifest.write_text(json.dumps(data))
                self.check_report("fail", 4, "--current-git-only")

    def test_missing_and_invalid_measurements_fail(self):
        for field, value in (("run.frames", 0), ("run.total_cycles", True),
                             ("schema.version", True), ("framebuffer.non_zero_rgb565_pixels", False),
                             ("edge_integrity.left_non_background_pixels", False),
                             ("boot_workarounds.forced_cia_timer_start_count", False),
                             ("media.rom", None), ("digests.state", ""),
                             ("edge_integrity.sampled_lines", 0),
                             ("edge_integrity.left_edge_wrapped_to_right_pixels", 2),
                             ("viewport.output_width", 3), ("boot_workarounds.forced_cia_timer_start", True)):
            with self.subTest(field=field):
                data = json.loads(json.dumps(self.data))
                section, key = field.split(".")
                data[section][key] = value
                self.manifest.write_text(json.dumps(data))
                self.check_report("fail", 4)

    def test_stale_or_missing_image_fails(self):
        self.manifest.write_text(json.dumps(self.data))
        self.image.write_bytes(png_fixture().replace(b"IDAT", b"IDATx"))
        self.check_report("fail", 4)
        self.image.unlink()
        self.check_report("fail", 4)

    def test_default_command_also_rejects_empty_reports(self):
        code, diagnostics, _ = self.run_report()
        self.assertEqual(code, 3)
        self.assertIn("no validated emulator capture", diagnostics)

    def test_no_measurements_never_pass_strict_mode(self):
        self.check_report("skipped-missing-assets", 3)
        self.manifest.write_text(json.dumps(self.data))
        self.check_report("skipped-missing-assets", 3, "--git-sha", "bbbbbbbbbbbb")


if __name__ == "__main__":
    unittest.main()
