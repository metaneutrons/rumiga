# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the WinUAE runner without emulators or private media."""
from contextlib import redirect_stdout
import io
import os
from pathlib import Path
import subprocess  # nosec B404
import tempfile
import unittest
from unittest.mock import patch

import build_reference as build
import collisions
import hdf
import run
import record


class WinUAE(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()

    def test_build_rejects_missing_or_ambiguous_hooks(self):
        source = self.root / "source.cpp"
        for text in ("other", "anchor twice anchor"):
            source.write_text(text)
            with self.assertRaises(ValueError):
                build.insert(source, "anchor", "hook")
            self.assertEqual(source.read_text(), text)

    def test_stale_binary_and_probe_require_rebuild(self):
        with (patch.object(build, "BINARY", self.root / "winuae"),
              patch.object(build, "STAMP", self.root / "stamp"),
              patch.object(build, "COMMON", self.root / "probe.inc")):
            build.BINARY.write_bytes(b"binary")
            build.COMMON.write_bytes(b"probe")
            build.STAMP.write_text(build.fingerprint())
            build.verify_build()
            for path in (build.BINARY, build.COMMON):
                old = path.read_bytes()
                path.write_bytes(b"changed")
                with self.assertRaisesRegex(ValueError, "stale"):
                    build.verify_build()
                path.write_bytes(old)

    def test_hdf_reports_written_sectors_and_rejects_a_new_size(self):
        before, after = self.root / "before.hdf", self.root / "after.hdf"
        data = bytearray(hdf.CHUNK + 2 * hdf.SECTOR)
        before.write_bytes(data)
        data[hdf.SECTOR] = data[-1] = 1
        after.write_bytes(data)
        self.assertEqual(list(hdf.changed_sectors(before, after)),
                         [1, len(data) // hdf.SECTOR - 1])
        after.write_bytes(data + bytes(hdf.SECTOR))
        with self.assertRaisesRegex(ValueError, "size"):
            hdf.changed_sectors(before, after)

    def test_prefix_excludes_terminal_events_and_future_swaps(self):
        level = run.GAME_LEVELS["stardust"]
        for invalid in (0, -1, level.fields + 1):
            with self.assertRaises(ValueError):
                run.prefix(level, invalid, self.root)
        self.assertIsNone(run.prefix(level, 500, self.root).path)
        replay = run.prefix(level, 1364, self.root)
        self.assertEqual(replay.path.read_text().splitlines()[1:],
                         ["500 buttons 1 0", "620 buttons 0 0"])
        self.assertEqual(replay.swaps, ((1300, 0),))
        self.assertEqual(record.swap_images(replay, self.root / "disk1.adf", self.root),
                         {"RUMIGA_DF0_AT_1300": ""})
        self.assertIsNone(replay.checkpoint)
        self.assertIsNone(replay.first_level_action)
        self.assertEqual(run.prefix(level, 1365, self.root).swaps[-1], (1364, 6))
        self.assertIs(run.prefix(level, level.fields, self.root), level)

    def test_machine_profiles_and_reset_delay(self):
        for machine, model, size in ((run.A500, "A500", 1), (run.A1200, "A1200", 4)):
            options = dict(item.split("=", 1) for item in run.settings(machine, self.root))
            self.assertEqual(options["chipset_compatible"], model)
            self.assertEqual(int(options["chipmem_size"]), size)
            self.assertEqual(options["floppy1type"], "-1")
            self.assertEqual(options["cpu_cycle_exact"], "true")
            self.assertEqual(options["memory_pattern"], "false")
            self.assertEqual(options["gfx_overscanmode"], "broadcast")
            seed = int(options["rndseed"])
            self.assertNotEqual(seed, 0)
            x = (seed ^ (seed << 13)) & 0xffffffff
            x ^= x >> 17
            self.assertEqual((x ^ (x << 5)) & 0x7fff, 0)

    def test_collision_reads_compare_values_only_at_the_same_clock(self):
        path = self.root / "trace.bin"
        rows = []
        for opcode, clock, d0 in ((0x3010, 100, 0), (0x3010, 108, 0x8201), (0x4e71, 116, 0x8000)):
            row = [0] * 29
            row[3], row[5], row[13] = opcode, clock, d0
            rows.append(record.ROW.pack(*row))
        path.write_bytes(b"".join(rows))
        reference = collisions.reads(path)
        self.assertEqual(reference, [(100, 0x8201), (108, 0x8000)])
        candidate = [(548, 0x8001), (600, 0xffff)]
        self.assertEqual(collisions.differences(reference, candidate, (447, 448)),
                         (1, [(0, 0x8201, 0x8001)]))
        for invalid in ([], candidate[:1], [(0, 0), (0, 0)]):
            with self.assertRaises(ValueError):
                collisions.differences(reference, invalid, (447, 448))

    def test_never_accept_old_partial_or_failed_capture(self):
        disk = self.root / "input.adf"
        disk.write_bytes(b"private")
        old = self.root / "winuae-rgb565.bin"
        old.write_bytes(b"old")
        replay = run.prefix(record.TURRICAN_LEVEL, 1, self.root)
        for failure in ("missing", "partial", "crash"):
            work = self.root / failure
            work.mkdir()

            def fake_winuae(command, *, cwd, env, **kwargs):
                self.assertEqual(cwd, work)
                self.assertEqual(env["HOME"], str(work))
                self.assertEqual(env["SDL_VIDEO_DRIVER"], "dummy")
                self.assertIn(f"floppy0={work / 'boot.adf'}", command)
                self.assertNotIn(str(disk), command)
                if failure != "missing":
                    Path(env["RUMIGA_TRACE"]).write_bytes(b"short")
                if failure == "crash":
                    raise subprocess.CalledProcessError(1, command)

            with patch.object(run.subprocess, "run", fake_winuae), self.assertRaises(ValueError):
                run.capture(work, self.root, run.A500, disk, replay, True)
            self.assertEqual(old.read_bytes(), b"old")

    def test_strict_comparison_fails_on_first_dispatch_and_identifies_reference(self):
        reference, candidate = self.root / "ref", self.root / "candidate"
        for path, vpos in ((reference, 1), (candidate, 0)):
            row = [0] * 29
            row[6] = vpos
            boundary = [1, 1] + [0] * 27
            path.write_bytes(record.ROW.pack(*row) + record.ROW.pack(*boundary))
        log = io.StringIO()
        with redirect_stdout(log), self.assertRaisesRegex(SystemExit, "VPOS differs at dispatch 0"):
            run.compare(reference, candidate, fields=1, check_fields=True, reference_label="WinUAE")
        self.assertIn("WinUAE / Rumiga", log.getvalue())
        self.assertNotIn("FS-UAE", log.getvalue())


@unittest.skipUnless(os.environ.get("RUMIGA_TEST_WINUAE") == "1",
                     "requires the pinned WinUAE build, private Kickstarts and game ADFs")
class PrivateCaptures(unittest.TestCase):
    def test_reference_prefixes(self):
        # Pin the independent reference, allowing Rumiga to evolve.
        build.verify_build()
        expected = {
            "turrican2": (
                "aae7b2cc4c10425f7c0eac63484c200b0a251a2254f0a56e2f817d791f06c301",
                "d658c8cd1cfe57a8fdb13e1f76cad32827cad18c401737e0b7793ec1135ad73a",
            ),
            "stardust": (
                "6d782244d057bbed375f8086f0508ede04641528aa66b0b92e00b46c5cf72fdc",
                "b370b4a3d5380510c1a0936fc94fbe2b7cddbdec57204108828beefab2661d70",
            ),
        }
        for game, (cpu, raster) in expected.items():
            machine, disk = run.game_media(game)
            for pixels, fields, sha in ((False, 32, cpu), (True, 65, raster)):
                with self.subTest(game=game, fields=fields), tempfile.TemporaryDirectory(dir=run.OUT) as tmp:
                    work = Path(tmp)
                    replay = run.prefix(run.GAME_LEVELS[game], fields, work)
                    trace = run.capture(work, run.OUT, machine, disk, replay, pixels)
                    self.assertEqual(record.digest(trace), sha)


if __name__ == "__main__":
    unittest.main()
