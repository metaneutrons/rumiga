"""Private PAL A500 Kickstart 1.3 cold start with empty DF0."""

import argparse
import dataclasses
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import cold
import denise
import fsuae
import interrupts
import winuae


def observe(name, source):
    if name == "cia":
        # Observe both physical inputs and the reference keyboard shortcut.
        for anchor, kind, expr in [
            (
                "static void CIA_tod_handler(int hoffset, int num, bool delayedevent)\n{",
                "sync",
                "num",
            ),
            ("cia[num].sdr = code;", "key", "code"),
            (
                "safe_interrupt_set(IRQ_SOURCE_CIA, 0, (data & 0x2000) != 0);",
                "irq",
                "cia[0].icr1",
            ),
        ]:
            if source.count(anchor) != 1:
                raise ValueError(f"Unexpected WinUAE {kind} hook")
            source = source.replace(
                anchor,
                anchor
                + '\n fprintf(stderr,"BOOT %llu '
                + kind
                + ' %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)('
                + expr
                + "));",
            )
    return source


def capture_win(run, root, machine, replay, video):
    run.verify_build()
    probe = (run.OUT / "src/rumiga.inc").read_text()
    key = "(field == 1 && disk_empty(0))"
    if probe.count(key) != 1:
        raise ValueError("Unexpected WinUAE DF0 guard")
    (root / "rumiga.inc").write_text(probe.replace(key, "!disk_empty(0)"))
    winuae.instrument(run.OUT, root, observe, ("newcpu", "cia"))
    # capture copies this path before applying the final empty-drive setting.
    blank = root / "blank"
    blank.touch()
    options = run.Extra(settings=("floppy0=",), synchronous_denise=True)
    with patch.object(run, "BINARY", root / "winuae"):
        trace = run.capture(root, root, machine, blank, replay, False, options)
    seen = {}
    with (root / "winuae.log").open(errors="replace") as log:
        for line in log:
            if line.startswith("BOOT "):
                _, at, kind, value = line.split()
                group = kind + value if kind == "sync" else kind
                if seen.get(group, 0) < 12:
                    print("WinUAE", at, kind, value)
                seen[group] = seen.get(group, 0) + 1
    if video:
        with patch.object(run, "BINARY", root / "winuae"):
            pixels = run.capture(root, root, machine, blank, replay, True, options)
    return trace, pixels if video else None


def end_tick(record, path, fields, label):
    record.check_trace(path, fields, label)
    with path.open("rb") as stream:
        stream.seek(-record.ROW.size, os.SEEK_END)
        row = record.ROW.unpack(stream.read())
    print(label, "MEASURED", fields, "markers", row[1], "starts", cold.digest(path))
    return row[5] * 4


def compare(rows, candidate, limit, label):
    """Compare dispatches up to the reference's exclusive last marker."""
    previous = None
    count = field = 0
    for row in rows:
        if row[0]:
            if row[0] != field + 1 or row[1] != count:
                raise ValueError("Lost or reordered field")
            field = row[0]
            continue
        expected = interrupts.dispatch(row)
        actual = next(candidate, "").strip()
        if expected != actual:
            print(
                label,
                "DIFFERENT after",
                count,
                "starts in field",
                field,
                "previous",
                previous,
                "reference",
                expected,
                "candidate",
                actual or "END",
            )
            return True
        previous = actual
        count += 1
    extra = next(candidate, "").strip()
    if extra and int(extra.split()[0]) < limit:
        print(label, "DIFFERENT after", count, "starts, extra candidate", extra)
        return True
    print(label, "EXACT", count, "starts")
    return False


def compare_video(output, paths, fields):
    data = output.read_bytes()
    number = int.from_bytes(data[:8], "little")
    if number != fields or len(data) != 8 + denise.FIELD:
        print("Video DIFFERENT, expected complete window", fields, "got", number)
        return True
    dots = data[8:]
    pitch = denise.PITCH
    actual = b"".join(dots[i : i + pitch] * 2 for i in range(0, len(dots), pitch))
    different = False
    for name, path in paths.items():
        with path.open("rb") as stream:
            stream.seek(-4 - denise.FIELD * 2, os.SEEK_END)
            if int.from_bytes(stream.read(4), "little") != fields:
                raise ValueError(f"{name} missing or interlaced field")
            different |= bool(
                denise.verdict(f"RGB565 field {number}", name, stream.read(), actual)
            )
    return different


def measure(run, rom, fields, archive, root, video):
    record = run.record
    machine = dataclasses.replace(run.A500, rom=rom)
    replay = record.Replay(None, fields, "")
    trace, pixels = capture_win(run, root, machine, replay, video)
    traces = {"WinUAE": trace}
    windows = {"WinUAE": pixels}
    if archive:
        fsuae.compile_reference(
            sys.modules["build"], archive, root, denise.video if video else None
        )
        record.OUT = root / "plain" if video else root
        record.record(root, machine, None, replay)
        traces["FS-UAE"] = root / record.reference_name(False)
        if video:
            record.OUT = root
            tapped = root / "tapped"
            record.record(tapped, machine, None, replay)
            if cold.digest(tapped / record.reference_name(False)) != cold.digest(
                traces["FS-UAE"]
            ):
                raise ValueError("Video observer changed FS-UAE dispatches")
            record.record(root, machine, None, replay, pixels=True)
            windows["FS-UAE"] = root / record.reference_name(True)
    limits = {
        name: end_tick(record, path, fields, name) for name, path in traces.items()
    }
    limit = max(limits.values())
    output = root / "dispatch.txt"
    with output.open("wb") as stream:
        result = subprocess.run(
            [
                "cargo",
                "run",
                "--locked",
                "--release",
                "--quiet",
                "--example",
                "boot",
                "--",
                rom,
                str(limit),
                *([root / "window.bin"] if video else []),
            ],
            cwd=HERE.parents[2],
            stdout=stream,
            check=False,
        )
    different = False
    for name, path in traces.items():
        with path.open("rb") as ref, output.open() as actual:
            rows = (
                row
                for data in iter(lambda: ref.read(record.ROW.size * 4096), b"")
                for row in record.ROW.iter_unpack(data)
            )
            different |= compare(rows, actual, limits[name], name)
    if video and not result.returncode:
        different |= compare_video(root / "window.bin", windows, fields)
    return result.returncode or int(different)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ref", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--fields", type=int, default=256)
    parser.add_argument(
        "--video", action="store_true", help="also compare the final active PAL window"
    )
    args = parser.parse_args()
    if not 1 <= args.fields <= 256 or ((args.archive or args.video) and not args.ref):
        parser.error("Use 1..256 fields and --ref with --archive")
    matrix, _ = cold.definitions()
    try:
        rom = cold.resolve_media(matrix, {"a500"})["a500"]
    except FileNotFoundError as e:
        if args.ref:
            parser.error(str(e))
        print("a500 SKIP", e)
        return 0
    if not args.ref:
        print("a500 VERIFIED")
        return 0
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    cold.TARGET.mkdir(exist_ok=True)
    if shutil.disk_usage(cold.TARGET).free < args.fields * 16 * 1024**2 + 1024**3:
        raise ValueError("Insufficient space for full CPU recording")
    with tempfile.TemporaryDirectory(dir=cold.TARGET) as tmp:
        return measure(run, rom, args.fields, args.archive, Path(tmp), args.video)


if __name__ == "__main__":
    sys.exit(main())
