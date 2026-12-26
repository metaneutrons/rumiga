# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the private comparison protocol without a ROM or either emulator."""
import argparse
import io
import os
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

import build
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

    def test_game_profiles_require_the_first_disk_and_isolate_recordings(self):
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory).resolve() / "boot.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            for name, machine in (("turrican2", record.A500), ("stardust", record.A1200)):
                game = record.GAMES[name]
                argv = ["record.py", "--game", name]
                with (self.subTest(name=name), patch.dict(os.environ, {game.disk_env: str(disk)}),
                      patch("sys.argv", argv), redirect_stderr(io.StringIO())):
                    with self.assertRaises(SystemExit):
                        record.profile(argparse.ArgumentParser())
                    with patch.object(record, "digest", return_value=game.disk_sha256):
                        args, output = record.profile(argparse.ArgumentParser())
                        self.assertEqual(args.machine, machine)
                        self.assertEqual(args.disk, disk)
                        self.assertEqual(output, record.OUT / "game-boots" / name)
                        self.assertEqual(compare.reference_profile(args)[1], game.trace_sha256)
                        if name == "turrican2":
                            with patch("sys.argv", argv + ["--interactive"]):
                                run, dest = record.profile(argparse.ArgumentParser())
                            self.assertEqual(dest, output / "mouse")
                            self.assertEqual(run.disk, args.disk)
                            self.assertEqual(run.replay, record.TURRICAN_REPLAY)
                            self.assertEqual(record.trace_env(run.replay)["RUMIGA_FIELDS"], "2500")
                            self.assertEqual(compare.reference_profile(run),
                                             (" --game turrican2 --interactive", run.replay.trace_sha256))
                        for flag in (["--workbench", "--interactive"] if name == "stardust" else ["--workbench"]):
                            with patch("sys.argv", argv + [flag]), self.assertRaises(SystemExit):
                                record.profile(argparse.ArgumentParser())

    def test_slow_ram_is_a_separate_a500_recording(self):
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory).resolve() / "boot.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            environment = {game.disk_env: str(disk) for game in record.GAMES.values()}
            with (patch.dict(os.environ, environment), patch.object(record, "ADF", disk),
                  patch.object(record, "game_disk", return_value=disk)):
                for flag, sha in compare.SLOW_RAM_SHA256.items():
                    with patch("sys.argv", ["record.py", *flag.split()]):
                        stock, plain = record.profile(argparse.ArgumentParser())
                    with patch("sys.argv", ["record.py", *flag.split(), "--slow-ram"]):
                        args, output = record.profile(argparse.ArgumentParser())
                    self.assertEqual(args.machine, replace(record.A500, slow_kib=512))
                    self.assertEqual(output, record.OUT / "slow-ram" / plain.relative_to(record.OUT))
                    self.assertEqual(compare.reference_profile(args), (f"{flag} --slow-ram", sha))
                    self.assertEqual(len(bytes.fromhex(sha)), 32)
                    self.assertNotEqual(sha, compare.reference_profile(stock)[1])
                with (patch("sys.argv", ["record.py", "--game", "stardust", "--slow-ram"]),
                      redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                    record.profile(argparse.ArgumentParser())

    def test_ntsc_is_a_separate_a500_recording(self):
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory).resolve() / "boot.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            environment = {game.disk_env: str(disk) for game in record.GAMES.values()}
            with (patch.dict(os.environ, environment), patch.object(record, "ADF", disk),
                  patch.object(record, "game_disk", return_value=disk)):
                for flag, sha in compare.NTSC_SHA256.items():
                    with patch("sys.argv", ["record.py", *flag.split(), "--ntsc"]):
                        args, output = record.profile(argparse.ArgumentParser())
                    self.assertEqual(args.machine, replace(record.A500, ntsc=True))
                    self.assertEqual(output.relative_to(record.OUT).parts[0], "ntsc")
                    self.assertEqual(compare.reference_profile(args), (f"{flag} --ntsc", sha))
                    self.assertEqual(len(bytes.fromhex(sha)), 32)
                self.assertEqual(len(set(compare.NTSC_SHA256.values())), len(compare.NTSC_SHA256))
                for flags in (["--game", "stardust"], ["--slow-ram"]):
                    with (patch("sys.argv", ["record.py", "--ntsc", *flags]),
                          redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                        record.profile(argparse.ArgumentParser())

    def test_level_run_needs_the_game_disk_and_uses_a_separate_trace(self):
        for flags in ([], ["--game", "turrican2", "--interactive"]):
            with (patch("sys.argv", ["record.py", "--level", *flags]),
                  redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                record.profile(argparse.ArgumentParser())
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "game.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            game = record.GAMES["turrican2"]
            with (patch.dict(os.environ, {game.disk_env: str(disk)}),
                  patch.object(record, "digest", return_value=game.disk_sha256),
                  patch("sys.argv", ["record.py", "--game", "turrican2", "--level"])):
                args, output = record.profile(argparse.ArgumentParser())
            self.assertEqual(output, record.OUT / "game-boots/turrican2/level")
            self.assertEqual(record.field_count(args.replay), 4250)
            self.assertEqual(compare.reference_profile(args),
                             (" --game turrican2 --level", record.TURRICAN_LEVEL.trace_sha256))

    def test_stardust_level_uses_the_same_private_disks_on_both_hosts(self):
        with (tempfile.TemporaryDirectory() as directory,
              patch.dict(os.environ, {}, clear=True)):
            root = Path(directory).resolve()
            disk = root / "disk1.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            os.environ["RUMIGA_SUPER_STARDUST_ADF"] = str(disk)
            os.environ["RUMIGA_DF0_AT_42"] = "stray"
            with (patch("sys.argv", ["record.py", "--game", "stardust", "--level"]),
                  patch.object(record, "digest",
                               return_value=record.GAMES["stardust"].disk_sha256)):
                args, output = record.profile(argparse.ArgumentParser())
            self.assertEqual(output, record.OUT / "game-boots/stardust/level")
            self.assertEqual(record.field_count(args.replay), 8100)
            self.assertNotIn("RUMIGA_DF0_AT_42", record.trace_env(None))
            # Missing media must leave an earlier capture untouched.
            candidate = root / "rumiga-full.bin"
            candidate.write_bytes(b"previous")
            with (patch.object(compare, "profile", return_value=(args, root)),
                  patch.object(compare, "check_reference") as check,
                  redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                compare.main()
            check.assert_not_called()
            self.assertEqual(candidate.read_bytes(), b"previous")
            with self.assertRaisesRegex(ValueError, "DISK2_ADF"):
                record.trace_env(args.replay, disk)
            for n in (2, 6):
                (root / f"disk{n}.adf").write_bytes(bytes([n]) * record.ADF_SIZE)
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                record.trace_env(args.replay, disk)
            run = root / "run"
            run.mkdir()
            (run / "boot.adf").write_bytes(disk.read_bytes())
            hashes = {n: record.digest(root / f"disk{n}.adf") for n in (2, 6)}
            with patch.object(record, "STARDUST_DISKS", hashes):
                ref = record.trace_env(args.replay, disk, run)
                host = record.trace_env(args.replay, disk)
            for field, number in args.replay.swaps:
                key = f"RUMIGA_DF0_AT_{field}"
                if number == 0:
                    self.assertEqual((ref[key], host[key]), ("", ""))
                else:
                    self.assertEqual(Path(host[key]), root / f"disk{number}.adf")
                    self.assertEqual((run / ref[key]).read_bytes(),
                                     Path(host[key]).read_bytes())

    def test_extended_stardust_keeps_the_cold_boot_and_uses_no_input(self):
        for flags in ([], ["--game", "turrican2"], ["--game", "stardust", "--interactive"]):
            with (patch("sys.argv", ["record.py", "--extended", *flags]),
                  redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                record.profile(argparse.ArgumentParser())
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "game.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            game = record.GAMES["stardust"]
            with (patch.dict(os.environ, {game.disk_env: str(disk), "RUMIGA_MOUSE_INPUT": "other"}),
                  patch.object(record, "digest", return_value=game.disk_sha256),
                  patch("sys.argv", ["record.py", "--game", "stardust", "--extended"])):
                args, output = record.profile(argparse.ArgumentParser())
                env = record.trace_env(args.replay)
            self.assertEqual(output, record.OUT / "game-boots/stardust/extended")
            self.assertEqual(env["RUMIGA_FIELDS"], "2400")
            self.assertNotIn("RUMIGA_MOUSE_INPUT", env)
            self.assertEqual(compare.reference_profile(args),
                             (" --game stardust --extended", record.STARDUST_EXTENDED.trace_sha256))
            self.assertNotEqual(args.replay.trace_sha256, game.trace_sha256)

    def test_a1200_config_and_effective_settings_must_agree(self):
        with tempfile.TemporaryDirectory() as directory:
            run = Path(directory)
            config = record.write_config(run, "boot.adf", record.A1200).read_text().splitlines()
            for item in ("amiga_model = A1200", "chip_memory = 2048", "uae_chipset = aga"):
                self.assertIn(item, config)
            settings = run / "logs/debug.uae"
            settings.parent.mkdir()
            values = ["floppy0=boot.adf", "chipmem_size=4", "bogomem_size=0", "fastmem_size=0",
                      "ntsc=false", "chipset=aga", "cpu_model=68020", "cpu_cycle_exact=true",
                      "cpu_24bit_addressing=true", "cpu_speed=real", "blitter_cycle_exact=true",
                      "nr_floppies=1", "floppy_speed=100", f"kickstart_rom_file={record.A1200.rom}"]
            settings.write_text("\n".join(values))
            record.check_settings(run, run, "boot.adf", record.A1200)
            settings.write_text(settings.read_text().replace("68020", "68000"))
            with self.assertRaisesRegex(ValueError, "cpu_model"):
                record.check_settings(run, run, "boot.adf", record.A1200)

    def test_reference_binary_must_be_a_local_file(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory).resolve()
            program = output / f"fs-uae-{record.VERSION}" / "fs-uae"
            program.parent.mkdir()
            with patch.object(record, "OUT", output):
                with self.assertRaisesRegex(ValueError, "local FS-UAE"):
                    record.reference_binary()
                program.symlink_to(record.WORKBENCH_REPLAY.path)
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
            self.assertNotIn("RUMIGA_MOUSE_INPUT", record.trace_env(None))
            self.assertEqual(record.trace_env(None)["RUMIGA_FIELDS"], "1200")
            env = record.trace_env(record.WORKBENCH_REPLAY)
            self.assertEqual(env["RUMIGA_MOUSE_INPUT"], str(record.WORKBENCH_REPLAY.path))
            self.assertEqual(env["RUMIGA_FIELDS"], "4000")

    def test_changed_inputs_stop_comparison_before_launch(self):
        for mouse, message in [(False, "different disk images"), (True, "different input recording")]:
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
                options = argparse.Namespace(workbench=True, interactive=mouse, check=False, pixels=False,
                                             replay=record.WORKBENCH_REPLAY if mouse else None,
                                             machine=record.A500, game=None, disk=disk)
                error = io.StringIO()
                with (patch.object(compare, "profile", return_value=(options, out)),
                      patch.object(compare.subprocess, "run") as run,
                      redirect_stderr(error), self.assertRaises(SystemExit)):
                    compare.main()
                self.assertIn(message, error.getvalue())
                run.assert_not_called()


class Pixels(unittest.TestCase):
    def test_only_level_replays_get_an_isolated_reference(self):
        for flags in ([], ["--game", "turrican2"], ["--game", "stardust", "--extended"]):
            with (patch("sys.argv", ["record.py", "--pixels", *flags]),
                  redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                record.profile(argparse.ArgumentParser())
        with tempfile.TemporaryDirectory() as directory:
            disk = Path(directory) / "game.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            for name, game in record.GAMES.items():
                flags = ["--game", name, "--level", "--pixels"]
                with (patch.dict(os.environ, {game.disk_env: str(disk), "RUMIGA_PIXELS": "1"}),
                      patch.object(record, "digest", return_value=game.disk_sha256),
                      patch("sys.argv", ["record.py", *flags])):
                    args, output = record.profile(argparse.ArgumentParser())
                    self.assertNotIn("RUMIGA_PIXELS", record.trace_env(None))
                self.assertEqual(output, record.OUT / "game-boots" / name / "level/pixels")
                self.assertEqual(compare.reference_profile(args),
                                 (" " + " ".join(flags), args.replay.pixel_sha256))
                self.assertEqual(len(args.replay.pixel_sha256), 64)
                self.assertNotEqual(args.replay.pixel_sha256, args.replay.trace_sha256)

    def test_open_bus_patch_only_adds_the_rom_and_autoconfig_rules(self):
        condition = ("\tif ((currprefs.cpu_model <= 68010) || (currprefs.cpu_model == 68020 && "
                     "(currprefs.chipset_mask & CSMASK_AGA) && currprefs.address_space_24)) {\n")
        with tempfile.TemporaryDirectory() as directory:
            memory, expansion = Path(directory) / "memory.cpp", Path(directory) / "expansion.cpp"
            memory.write_text(condition + "\t\tif (size == 4) {\n")
            expansion.write_text("{\n\tmap_banks(&dummy_bank, 0xe8, 1, 0);\n}\n")
            build.apply_rom_open_bus(memory, expansion)
            self.assertEqual(memory.read_text(), condition +
                             "\t\tif (get_mem_bank(m68k_getpc()).flags & ABFLAG_ROM)\n"
                             "\t\t\treturn 0;\n\t\tif (size == 4) {\n")
            self.assertEqual(expansion.read_text(),
                             "{\n\texpamem_init_clear ();\n\texpamem_bank_current = NULL;\n"
                             "\tmap_banks(currprefs.cpu_model < 68020 ? &dummy_bank : "
                             "&expamem_bank, 0xe8, 1, 0);\n}\n")
            with self.assertRaises(ValueError):
                build.apply_rom_open_bus(memory, expansion)

    def test_colour_changes_behind_hsync_use_the_previous_line_length(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "custom.cpp"
            path.write_text("int maxhpos_short = MAXHPOS_PAL;\n"
                            "\t\tlinepos = (hpos + maxhpos) * 2 + extrahpos;\n"
                            "\tmaxhpos = maxhpos_short + lol;\n")
            build.apply_long_line_edge(path)
            self.assertEqual(path.read_text(),
                             "int maxhpos_short = MAXHPOS_PAL;\n"
                             "static int maxhpos_previous = MAXHPOS_PAL;\n"
                             "\t\tlinepos = (hpos + maxhpos_previous) * 2 + extrahpos;\n"
                             "\tmaxhpos_previous = maxhpos;\n\tmaxhpos = maxhpos_short + lol;\n")
            with self.assertRaises(ValueError):
                build.apply_long_line_edge(path)

    def test_expansion_clock_patch_only_affects_the_a500(self):
        clock = ("\t\tif (p->bogomem_size || p->chipmem_size > 0x80000 || p->fastmem_size)\n"
                 "\t\t\tp->cs_rtc = 1;\n")
        rest = "\t\tp->cs_ciatodbug = true;\n\t\tbreak;\n\tcase CP_A500P:\n\t\tp->cs_rtc = 1;\n"
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "cfgfile.cpp"
            path.write_text(clock + rest)
            build.disable_expansion_clock(path)
            self.assertEqual(path.read_text(), rest)
            with self.assertRaises(ValueError):
                build.disable_expansion_clock(path)

    def test_fetch_control_only_changes_the_cycle_exact_fetch_guard(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "custom.cpp"
            path.write_text("if ((line_cyclebased || blitter_dangerous_bpl) && vpos < current_maxvpos ())\n"
                            "    decide_fetch (hpos);\n")
            build.enable_fetch_control(path)
            self.assertEqual(path.read_text(),
                             "if (vpos < current_maxvpos ())\n    decide_fetch (hpos);\n")
            with self.assertRaises(ValueError):
                build.enable_fetch_control(path)

    def test_fetch_control_requires_pixels_and_has_its_own_build_capture_and_hash(self):
        for flags in ([], ["--game", "turrican2", "--level"], ["--workbench"]):
            with (patch("sys.argv", ["record.py", "--fetch-control", *flags]),
                  redirect_stderr(io.StringIO()), self.assertRaises(SystemExit)):
                record.profile(argparse.ArgumentParser())
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            disk = root / "boot.adf"
            disk.write_bytes(bytes(record.ADF_SIZE))
            with patch.object(record, "OUT", root):
                stock = root / f"fs-uae-{record.VERSION}" / "fs-uae"
                stock.parent.mkdir()
                stock.touch()
                self.assertEqual(record.reference_binary(), stock)
                with self.assertRaisesRegex(ValueError, "local FS-UAE"):
                    record.reference_binary(fetch_control=True)
            for name, game in record.GAMES.items():
                flags = ["--game", name, "--level", "--pixels", "--fetch-control"]
                with (patch.dict(os.environ, {game.disk_env: str(disk)}),
                      patch.object(record, "digest", return_value=game.disk_sha256),
                      patch("sys.argv", ["record.py", *flags])):
                    args, output = record.profile(argparse.ArgumentParser())
                self.assertEqual(output, record.OUT / "game-boots" / name / "level/pixels-fetch-control")
                flag, sha = compare.reference_profile(args)
                self.assertEqual(flag, " " + " ".join(flags))
                self.assertEqual(len(bytes.fromhex(sha)), 32)
                self.assertNotEqual(sha, args.replay.pixel_sha256)

    def test_strict_pixels_reject_swapped_captures_before_starting_rumiga(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            reference = output / record.reference_name(True)
            reference.write_bytes(b"default")
            stock = record.digest(reference)
            reference.write_bytes(b"control")
            replay = replace(record.TURRICAN_LEVEL, pixel_sha256=stock,
                             fetch_control_sha256=record.digest(reference))
            (output / "input.sha256").write_text(record.digest(replay.path))
            for control in (False, True):
                reference.write_bytes(b"default" if control else b"control")
                args = argparse.Namespace(game="turrican2", replay=replay, disk=None, pixels=True,
                                          fetch_control=control, check=True, machine=record.A500)
                error = io.StringIO()
                with (self.subTest(control=control),
                      patch.object(compare, "profile", return_value=(args, output)),
                      patch.object(compare.subprocess, "run") as run,
                      redirect_stderr(error), self.assertRaises(SystemExit)):
                    compare.main()
                self.assertIn("reference differs from the pinned run", error.getvalue())
                run.assert_not_called()

    def test_reference_requires_complete_ordered_fields(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "pixels"
            block = bytes(record.PIXEL_FIELD_BYTES - 4)
            first = (1).to_bytes(4, "little") + block
            second = (2).to_bytes(4, "little") + block
            path.write_bytes(first + second)
            record.check_pixels(path, 2)
            for invalid in (second + first, first + first, first + second[:-1], first + second + b"x"):
                path.write_bytes(invalid)
                with self.assertRaises(ValueError):
                    record.check_pixels(path, 2)

    def test_a_small_nonzero_delta_is_never_printed_as_zero(self):
        with redirect_stdout(io.StringIO()) as log:
            compare.report_pixels("Replay", [1] + [0] * 8099)
        self.assertIn("1/3,484,166,400", log.getvalue())
        self.assertIn("(<0.01%)", log.getvalue())

    def test_strict_check_reports_a_single_changed_pixel_and_requires_all_fields(self):
        with tempfile.TemporaryDirectory() as directory, redirect_stdout(io.StringIO()) as log:
            path = Path(directory) / "diff.csv"
            first = ("field,differing_pixels,first_x,first_y,vpos,reference_rgb565,rumiga_rgb565\n"
                     "1,0,,,,,\n")
            path.write_text(first)
            compare.pixel_summary(path, 1, True)
            with self.assertRaisesRegex(ValueError, "Incomplete"):
                compare.pixel_summary(path, 2, False)
            path.write_text(first + "2,1,751,571,311,8000,8001\n")
            compare.pixel_summary(path, 2, False, first_action=2)
            self.assertIn("Identical fields: 0/1", log.getvalue())
            with self.assertRaisesRegex(SystemExit, "RGB565 differs in 1"):
                compare.pixel_summary(path, 2, True)
            self.assertIn("field 2, x=751, y=571, VPOS=311", log.getvalue())
            self.assertIn("FS-UAE 8000 / Rumiga 8001", log.getvalue())
            path.write_text(first + "1,0,,,,,\n")
            with self.assertRaisesRegex(ValueError, "Invalid"):
                compare.pixel_summary(path, 2, False)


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

    def test_checkpoint_counts_fields_without_matching_boundary_pcs(self):
        trace(self.left, (1, "PC", 42), (2, "PC", 44), (4, "PC", 46))
        self.assertEqual(compare.checkpoint_field(self.left, (42, 44), 1), 1)
        self.assertIsNone(compare.checkpoint_field(self.left, (46,), 1))
        with self.left.open("ab") as stream:
            stream.write(compare.ROW.pack(0, 4, 48, *([0] * 26)))
            stream.write(compare.ROW.pack(2, 5, 0, *([0] * 26)))
        self.assertEqual(compare.checkpoint_field(self.left, (48,), 2), 2)
        self.assertEqual(compare.checkpoint_field(self.left, (0, 48), 2), 1)

    def test_clock_origin_is_relative(self):
        trace(self.right, *((i, "clocks", i * 10 + 8) for i in range(5)))
        self.assertEqual(self.compare(check_fields=True), {})
        self.assertIn("Matching field lengths: 1/1. Final Rumiga drift: +0", self.output.getvalue())
        self.assertRegex(self.output.getvalue(), r"relative clocks\s+-\s+1/1")

    def test_copper_mask_ignores_only_bits_that_agnus_cannot_address(self):
        trace(self.left, (1, "COP2LC", 0xC00276))
        trace(self.right, (1, "COP2LC", 0x276))
        with redirect_stdout(io.StringIO()):
            with self.assertRaises(SystemExit):
                compare.compare(self.left, self.right, fields=1, check_fields=True)
            compare.compare(self.left, self.right, fields=1, check_fields=True, copper_mask=0x7FFFF)
            trace(self.right, (1, "COP2LC", 0x278))
            with self.assertRaises(SystemExit):
                compare.compare(self.left, self.right, fields=1, check_fields=True,
                                copper_mask=0x7FFFF)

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
