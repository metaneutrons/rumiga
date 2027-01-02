"""Offline checks for media, inputs, holdouts and raw video comparison."""

import io
import os
import shutil
import struct
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import blocks
import boot
import cold
import denise
import interrupts
import keyboard_mcu
import ports
import rtl
import sprites
import stop
import tod
import tod_ack


class IntreqTests(unittest.TestCase):
    def test_external_edge_is_checked_independently_of_readback(self):
        def dispatch(opcode, d0):
            row = [0] * 29
            row[3], row[13] = opcode, d0
            return struct.pack("<29I", *row)

        cpu = dispatch(0x3039, 0) + dispatch(0x1239, 0x2008)
        cpu += dispatch(0x3039, 0x2008) + dispatch(0x60FE, 0)
        log = """M3 10424 irq 8
M3 10432 ext 8
M3 10784 irq 2000
M3 10792 ext 2000
M3 11008 bus dff01e
M3 11384 bus dff01e"""

        def check(text, value=0):
            events = [line.split() for line in text.splitlines()]
            interrupts.check_intreq(cpu, events, 11384, value)

        check(log)
        with self.assertRaisesRegex(ValueError, "edges"):
            check(log.replace("10432", "10428"))
        with self.assertRaisesRegex(ValueError, "cycle-accurate"):
            check("M3 104 bus 0\n" + log)
        with self.assertRaisesRegex(ValueError, "strobes"):
            check(log, 0x2008)


class RtlTests(unittest.TestCase):
    pins = "00 000000 00 0 0000 0000 0"
    start = f"flag 0 4 0 3 0 0 0 0 0 {pins}\n"
    end = f"flag 1 8 0 0 0 0 0 0 0 {pins}\n"

    def test_timing_mismatch_survives_reconvergence(self):
        rows = rtl.candidate(self.start + self.end)
        first = "00 000000 00 0 0000 0008 2"
        pins = rtl.reference(rows, f"4 {first}\n8 {self.pins}\n")
        with patch("sys.stdout", new_callable=io.StringIO) as log:
            self.assertEqual(rtl.compare(rows, pins), (1, 0))
            self.assertIn("first@4 INTREQ=0000/0008 IPL=0/2", log.getvalue())
            self.assertEqual(rtl.compare(rows, [first, first]), (2, 1))
            self.assertEqual(rtl.compare(rows, [self.pins] * 2), (0, 0))
        self.assertEqual(
            list(rtl.checkpoints(rows, [first, first])),
            [f"flag 4 0 3 0 0 0 0 0 8 {first}\n"],
        )

    def test_reject_bad_streams(self):
        rows = rtl.candidate(self.start + self.end)
        a, b = f"4 {self.pins}\n", f"8 {self.pins}\n"
        for text in ("", a, a + a, b + a, a + b + b, a + b.replace("00", "xz")):
            with self.assertRaises(ValueError):
                rtl.reference(rows, text)
        for text in (
            "",
            self.start,
            self.start * 2 + self.end,
            self.end,
            (self.start + self.end) * 2,
            self.start + self.end.replace(" 8 ", " 12 "),
        ):
            with self.assertRaises(ValueError):
                rtl.candidate(text)

    def test_unverified_source_never_reaches_simulator(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            name = next(iter(rtl.SOURCES))
            with self.assertRaisesRegex(ValueError, "missing"):
                rtl.stage(root / "sim", root, False)
            (root / name).write_bytes(b"modified")
            with self.assertRaisesRegex(ValueError, "SHA-256"):
                rtl.stage(root / "sim", root, False)
            self.assertFalse((root / "sim" / name).exists())


class KeyboardTests(unittest.TestCase):
    def test_control_cannot_pass_as_original(self):
        with tempfile.TemporaryDirectory() as folder:
            rom = Path(folder) / "keyboard.rom"
            for startup in (False, True):
                data = keyboard_mcu.firmware(startup)
                self.assertEqual(len(data), 2048)
                self.assertEqual(data[-4:-2], bytes.fromhex("00 08"))
                rom.write_bytes(data)
                with self.assertRaisesRegex(ValueError, "6570-036"):
                    keyboard_mcu.original(rom)

    def test_mcu_load_and_clock_are_required(self):
        load = "KT 0 load 1"
        pair = ["KT 128 edge 0", "KT 128 edge 2"]
        self.assertEqual(
            keyboard_mcu.events([load, *pair]), ["128 edge 0", "128 edge 2"]
        )
        for bad in (
            pair,
            [load, "KT 128 sdr 4"],
            ["KT 0 load 2", *pair],
            [load, *pair, load],
        ):
            with self.assertRaises(ValueError):
                keyboard_mcu.events(bad)


class BootTests(unittest.TestCase):
    def test_workbench_observer_must_match_its_own_baseline(self):
        old = "e943a4361c4b21003eb2e2030ca2960443a367de696a77664253cf6e53bc814d"
        new = "94aa9d2e5e2ac0ca117d8f76d435d24a6a58995e67cb5eb0814a39a26fbef55d"
        blocks.verify_dispatches(blocks.winuae.REVISION, old)
        blocks.verify_dispatches(blocks.winuae.CONTINUOUS_TOD, new)
        for revision in (blocks.winuae.REVISION, "unknown"):
            with self.assertRaises(ValueError):
                blocks.verify_dispatches(revision, new)

    def test_later_reads_keep_ordinal_and_actual_length(self):
        # Both programmed lengths are two. The last word can be dropped
        # on an empty FIFO, so do not infer boundaries from DSKLEN.
        first = ["START 10 0 2 1000", "RAM 20 1000 aaaa"]
        second = ["START 30 1 2 1000", "RAM 40 1000 aaaa", "RAM 50 1002 5555"]
        ref = first + second
        with patch("sys.stdout", new_callable=io.StringIO) as out:
            self.assertFalse(blocks.compare("test", ref, ref))
            self.assertEqual(boot.first_words(ref), first[1:])
            for candidate in (first, ref[:-1], second + first, ref + second):
                self.assertTrue(blocks.compare("test", ref, candidate))
            for change in ("RAM 51 1002 5555", "RAM 50 1004 5555", "RAM 50 1002 5554"):
                self.assertTrue(blocks.compare("test", ref, [*ref[:-1], change]))
            self.assertIn("block 2 data 1", out.getvalue())
            self.assertTrue(
                blocks.compare("test", ref, first + ["START 31 1 2 1000", *second[1:]])
            )
            for invalid in ([], first[1:], first + ["RAM 21 1002 12345"]):
                with self.assertRaises(ValueError):
                    blocks.compare("test", invalid, invalid)

    def test_compare_orders_markers_and_respects_end_tick(self):
        row = [0] * 29
        row[5] = 8
        marker = [1, 1]
        one = "32 pc 0 0 0 0 0 0 0"
        with patch("sys.stdout", new_callable=io.StringIO) as log:

            def different(*lines):
                return boot.compare([row, marker], iter(lines), 80, "test")

            self.assertFalse(different(one))
            self.assertFalse(different(one, "80 pc 0 0 0 0 0 0 0"))
            self.assertTrue(different())
            self.assertTrue(different(one, one))
            boundary = row.copy()
            boundary[5] = 20
            self.assertFalse(
                boot.compare([row, boundary, [1, 2]], iter([one]), 80, "test")
            )
            self.assertTrue(
                boot.compare([row, boundary, [1, 2]], iter([one]), 81, "test")
            )
            self.assertTrue(different(one.replace("32", "36")))
            self.assertIn("DIFFERENT after 0 starts", log.getvalue())
            with self.assertRaises(ValueError):
                boot.compare([row, [2, 1]], iter([one]), 80, "test")
            with self.assertRaises(ValueError):
                boot.compare([row, [1, 2]], iter([one]), 80, "test")

    def test_stop_polls_are_ordered_even_across_a_field(self):
        def row(tick, pc, ir=0):
            r = [0] * 29
            r[2:4] = pc, 0x4E72 if pc == 8 else 0x4E71
            r[5], r[8] = tick // 4, ir
            return r

        rows = [
            row(32, 8),
            row(48, 8),
            [1, 2],
            row(64, 8),
            row(80, 8, 8),
            row(280, 10, 8),
            [2, 5],
        ]
        start = "32 pc 8 0 0 0 0 0 0"
        wait = "48 poll 2 8 0 0 0 0 0 0"
        irq = "80 poll 1 8 0 0 8 0 0 0"
        wake = "280 pc a 0 0 8 0 0 0"
        edges = stop.transitions(["POLL 0 0", "POLL 1 1", "POLL 4 0"])
        with patch("sys.stdout", new_callable=io.StringIO) as log:

            def different(*lines):
                return boot.compare(rows, iter(lines), 300, "WinUAE", edges)

            self.assertFalse(different(start, wait, irq, wake))
            self.assertIn("2 starts and 3 STOP polls", log.getvalue())
            self.assertTrue(different(start, wake))
            self.assertTrue(different(start, wait, wait, irq, wake))
            self.assertTrue(different(start, wait, irq.replace("80", "81"), wake))
            self.assertTrue(
                different(start, wait, irq.replace(" 8 0 0 0", " 0 0 0 0"), wake)
            )
            self.assertTrue(different(start, wait, irq, wake.replace("280", "281")))
            self.assertFalse(
                boot.compare(rows[:3], iter([start, wait]), 64, "WinUAE", [0, 1])
            )
            # FS-UAE has no dispatch row inside the STOP loop.
            self.assertFalse(
                boot.compare(
                    [rows[0], rows[5]], iter([start, wait, irq, wake]), 300, "FS-UAE"
                )
            )
            self.assertIn(
                "FS-UAE EXACT 2 starts (STOP polls unobserved)", log.getvalue()
            )
            self.assertIn("0 of 2 starts, 1 of 3 STOP polls", log.getvalue())
            # Repeated PC and opcode alone must never reclassify a dispatch.
            self.assertTrue(
                boot.compare(rows, iter([start, wait, irq, wake]), 300, "WinUAE", [0])
            )
            with self.assertRaises(ValueError):
                boot.compare(
                    [rows[0], row(52, 8)], iter([start, wait]), 60, "WinUAE", [0, 1]
                )

    def test_stop_metadata_is_required_and_ordered(self):
        with self.assertRaises(ValueError):
            boot.compare([], iter([]), 80, "WinUAE")
        for lines in (
            [],
            ["POLL 1 0"],
            ["POLL 0 1"],
            ["POLL 0 0", "POLL 0 1"],
            ["POLL 0 0", "POLL 1 0"],
        ):
            with self.assertRaises(ValueError):
                stop.transitions(lines)
        with self.assertRaises(ValueError):
            list(stop.expand(["48 poll 0 8 0 0 0 0 0 0"], include_polls=True))

    def test_video_rejects_a_shift_and_a_stale_capture(self):
        with (
            tempfile.TemporaryDirectory() as work,
            patch("sys.stdout", new_callable=io.StringIO),
        ):
            reference = Path(work) / "reference"
            candidate = Path(work) / "candidate"
            reference.write_bytes(
                b"".join(
                    n.to_bytes(4, "little") + bytes(denise.FIELD * 2)
                    for n in range(1, 4)
                )
            )
            candidate.write_bytes((3).to_bytes(8, "little") + bytes(denise.FIELD))
            paths = {"test": reference}
            self.assertFalse(boot.compare_video(candidate, paths, 3))
            self.assertTrue(boot.compare_video(candidate, paths, 4))
            with reference.open("r+b") as output:
                output.seek(-1, os.SEEK_END)
                output.write(b"\x01")
            self.assertTrue(boot.compare_video(candidate, paths, 3))
            candidate.write_bytes((2).to_bytes(8, "little") + bytes(denise.FIELD))
            self.assertFalse(boot.compare_video(candidate, paths, 2))
            with reference.open("r+b") as output:
                output.seek(8 + denise.FIELD * 2)
                output.write(b"\x01")
            self.assertTrue(boot.compare_video(candidate, paths, 2))

    def test_cold_drive_checks_observed_pins(self):
        for pins in (0xEA, 0xE6, 0xFE, 0xCE):
            with self.assertRaisesRegex(ValueError, "DF0"):
                boot.check_pins("test", 0xFC003C, pins)
        boot.check_pins("test", 0xFC003C, 0xEE)
        with self.assertRaises(ValueError):
            boot.check_pins("test", 0xFC003E, 0xEE)

    def test_first_read_compares_every_write_without_realignment(self):
        writes = ["RAM 1234 1000 aaaa", "RAM 1250 1002 4489"]
        with patch("sys.stdout", new_callable=io.StringIO) as log:
            self.assertFalse(boot.compare_read(writes, writes))
            self.assertTrue(
                boot.compare_read(writes, [writes[0], "RAM 1266 1002 4489"])
            )
            self.assertIn(
                "word 2 RAM 1250 1002 candidate RAM 1266 1002", log.getvalue()
            )
            self.assertTrue(
                boot.compare_read(writes, [writes[0], "RAM 1250 1004 4489"])
            )
            self.assertTrue(
                boot.compare_read(writes, ["RAM 1234 1000 aaab", writes[1]])
            )
            self.assertIn("data DIFFERENT word 1 aaaa candidate aaab", log.getvalue())
            self.assertIn("RAM EXACT 2", log.getvalue())
            with self.assertRaises(ValueError):
                boot.compare_read(writes, ["RAM 1234 1000"])
            self.assertTrue(boot.compare_read(writes, writes[:1]))
            self.assertTrue(boot.compare_read(writes[:1], writes))
            self.assertTrue(boot.compare_read(writes, []))

    def test_phase_diagnostic_does_not_accept_a_shifted_stream(self):
        want = ["RAM 1234 1000 8001", "RAM 1250 1002 4489"]
        got = ["RAM 1234 1000 c000", "RAM 1266 1002 a244"]
        with patch("sys.stdout", new_callable=io.StringIO) as log:
            self.assertTrue(boot.compare_read(want, got))
            self.assertIn("31 overlapping bits", log.getvalue())
        with patch("sys.stdout", new_callable=io.StringIO) as log:
            self.assertTrue(boot.compare_read(got, want))
            self.assertIn("31 overlapping bits", log.getvalue())
        with patch("sys.stdout", new_callable=io.StringIO) as log:
            self.assertTrue(boot.compare_read(want, [got[0], "RAM 1266 1002 2244"]))
            self.assertNotIn("overlapping bits", log.getvalue())

    def test_first_read_requires_the_complete_event(self):
        line = (
            "disk 1 tick 97757880 field 172 Some(Read) words 7358 address 6b14 track 0"
        )
        with patch("sys.stdout", new_callable=io.StringIO):
            self.assertFalse(boot.first_read("field 1 complete\n" + line))
            self.assertTrue(boot.first_read(""))
            self.assertTrue(boot.first_read(line.replace("97757880", "97735600")))
            self.assertTrue(boot.first_read(line.replace("Read", "Write")))
            self.assertTrue(boot.first_read(line.replace("7358", "7357")))

    def test_buffered_needs_a_disk_case(self):
        with (
            patch.object(sys, "argv", ["boot.py", "--buffered"]),
            patch("sys.stderr", new_callable=io.StringIO) as error,
            self.assertRaises(SystemExit),
        ):
            boot.main()
        self.assertIn("--buffered requires --workbench", error.getvalue())

    def test_workbench_requires_the_disk_and_all_checkpoints(self):
        matrix = cold.definitions()
        with (
            tempfile.TemporaryDirectory() as work,
            patch.dict(os.environ, {}, clear=True),
            patch.object(cold, "definitions", return_value=matrix),
            patch("sys.stdout", new_callable=io.StringIO) as log,
        ):
            rom = Path(work) / "rom"
            rom.touch()
            matrix[0]["media"]["a500"] = cold.digest(rom)
            os.environ["RUMIGA_MEDIA_A500"] = str(rom)
            command = ["boot.py", "--workbench"]
            with patch.object(sys, "argv", command):
                self.assertEqual(boot.main(), 0)
                self.assertIn("SKIP", log.getvalue())
                self.assertIn("RUMIGA_MEDIA_WB13", log.getvalue())
            for options, message in [
                (["--ref", "."], "RUMIGA_MEDIA_WB13"),
                (["--fields", "1"], "empty DF0 only"),
            ]:
                with (
                    patch.object(sys, "argv", command + options),
                    patch("sys.stderr", new_callable=io.StringIO) as error,
                    self.assertRaises(SystemExit),
                ):
                    boot.main()
                self.assertIn(message, error.getvalue())

    def test_missing_rom_skips_only_discovery(self):
        with (
            patch.dict(os.environ, {}, clear=True),
            patch("sys.stdout", new_callable=io.StringIO) as log,
        ):
            with patch.object(sys, "argv", ["boot.py"]):
                self.assertEqual(boot.main(), 0)
                self.assertIn("SKIP", log.getvalue())
            with (
                patch.object(sys, "argv", ["boot.py", "--ref", "."]),
                patch("sys.stderr"),
                self.assertRaises(SystemExit) as error,
            ):
                boot.main()
            self.assertEqual(error.exception.code, 2)


class PortTests(unittest.TestCase):
    def test_windows_are_bound_to_the_reference_and_suite(self):
        rows = (ports.HERE.parent / "cases/sync/windows.txt").read_text().splitlines()
        ports.verify_windows(ports.winuae.REVISION, "sync", rows)
        for revision, suite, sample in [
            (ports.winuae.REVISION, "sync", rows[:-1]),
            (ports.CONTINUOUS_TOD, "sync", rows),
            (ports.CONTINUOUS_TOD, "ports", rows),
            ("unknown", "sync", rows),
        ]:
            with self.assertRaises(ValueError):
                ports.verify_windows(revision, suite, sample)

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

    def test_rmw_flags_are_not_move_samples(self):
        rows = [
            "320 pc fc0008 2700 0 0 0 126 4000",
            "416 pc fc0010 2704 0 0 0 126 4000",
            "480 pc fc0016 2700 0 0 0 13a 4000",
        ]
        program = "0279 0001 00df f004 3239 00df f006"
        self.assertEqual(ports.reads(program, rows), ["fc0010 13a"])


class TodAckTests(unittest.TestCase):
    def test_return_must_follow_all_entries_in_the_first_field(self):
        record = SimpleNamespace(ROW=struct.Struct("<29I"))

        def row(pc):
            return record.ROW.pack(0, 0, pc, *([0] * 26))

        handler = row(0xFC033A)
        end = row(0xFC0338)
        trace = handler + handler + end + end
        pcs = [line.split()[2] for line in tod_ack.entries(record, trace)]
        self.assertEqual(pcs, ["fc033a", "fc033a", "fc0338"])
        marker = record.ROW.pack(1, *([0] * 28))
        with self.assertRaisesRegex(ValueError, "terminal"):
            tod_ack.entries(record, handler + marker + end)

    def test_allocator_control_rejects_an_ambiguous_patch(self):
        source = "event2max = 2; event2next = 0;"
        self.assertEqual(
            tod_ack.rotate("events", source), "event2max = 2; event2next = 1;"
        )
        with self.assertRaisesRegex(ValueError, "allocator"):
            tod_ack.rotate("events", source * 2)


class TodTests(unittest.TestCase):
    def test_reference_checks_every_marker_and_doubled_row(self):
        image = bytearray(2 * denise.FIELD)
        for start in (50, 98):
            for line in range(start, start + 32, 4):
                offset = (line - 26) * 2 * denise.PITCH + 720
                image[offset : offset + 2] = bytes.fromhex("8631")
        cold.TARGET.mkdir(exist_ok=True)
        with (
            tempfile.TemporaryDirectory(dir=cold.TARGET) as tmp,
            patch.object(tod, "FIELDS", range(2, 4)),
        ):
            path = Path(tmp) / "reference.bin"
            prefix = bytes(4 + len(image))
            second = (2).to_bytes(4, "little") + image
            image[offset : offset + 2] = bytes.fromhex("79ce")
            third = (3).to_bytes(4, "little") + image
            path.write_bytes(prefix + second + third)
            self.assertEqual(tod.reference(path), [0, 1])
            path.write_bytes(prefix + third + third)
            with self.assertRaisesRegex(ValueError, "marker 2"):
                tod.reference(path)
            path.write_bytes(prefix + second + third[:-1])
            with self.assertRaisesRegex(ValueError, "complete"):
                tod.reference(path)

    def test_same_final_word_cannot_hide_a_difference(self):
        with (
            patch.object(tod, "FIELDS", range(200, 203)),
            patch("sys.stdout", new_callable=io.StringIO) as log,
        ):
            words = [1, 2, 3]
            self.assertFalse(tod.compare("probe", "ref", words, words, 3))
            self.assertTrue(tod.compare("probe", "ref", words, [1, 3, 3], 3))
            self.assertIn(
                "1/3 different, first 201 (Rumiga 0002, ref 0003)", log.getvalue()
            )
            with self.assertRaises(ValueError):
                tod.compare("probe", "ref", words, [1, 2], 3)

    def test_field_header_bar_order_and_invalid_colour(self):
        image = bytearray(denise.FIELD)
        for n, bit in enumerate("0000010111001111"):
            line = 24 + (n // 8) * 48 + (n % 8) * 4
            offset = line * denise.PITCH + 720
            colour = 0x3186 if bit == "0" else 0xCE79
            image[offset : offset + 2] = colour.to_bytes(2, "little")
        cold.TARGET.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cold.TARGET) as tmp:
            path = Path(tmp) / "field.bin"
            path.write_bytes((200).to_bytes(8, "little") + image)
            self.assertEqual(tod.sample(path, 200), 0x05CF)
            with self.assertRaisesRegex(ValueError, "Expected field"):
                tod.sample(path, 201)
        image[offset] = 0
        with self.assertRaisesRegex(ValueError, "bar colour"):
            tod.bars(image)
        with self.assertRaisesRegex(ValueError, "complete"):
            tod.bars(image[:-1])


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
