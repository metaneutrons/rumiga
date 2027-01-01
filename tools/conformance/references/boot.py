"""Private PAL A500 cold start with empty DF0 or the stock Workbench replay."""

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
import blocks
import cold
import denise
import fsuae
import interrupts
import stop
import winuae


def observe(name, source):
    if name == "newcpu":
        return stop.instrument(source)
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
    stop.save(root)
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
    print(label, "MEASURED", fields, "markers", row[1], "records", cold.digest(path))
    return row[5] * 4


def compare(rows, candidate, limit, label, edges=None):
    """Compare dispatches up to the reference's exclusive last marker."""
    previous = None
    count = field = recorded = polls = 0
    bad_starts = bad_polls = 0
    if label == "WinUAE" and edges is None:
        raise ValueError("Missing WinUAE STOP observations")
    candidate = stop.expand(candidate, include_polls=edges is not None)
    changes = iter(edges or ())
    if edges is not None and next(changes, None) != 0:
        raise ValueError("Missing running state at reset")
    change = next(changes, None)
    stopped = False
    last = None
    for row in rows:
        if row[0]:
            if row[0] != field + 1 or row[1] != recorded:
                raise ValueError("Lost or reordered field")
            field = row[0]
            continue
        # WinUAE can emit a dispatch on the tick of the closing marker.
        # It counts towards that marker, outside the interval under test.
        if change == recorded:
            stopped = not stopped
            change = next(changes, None)
        recorded += 1
        if row[5] * 4 >= limit:
            continue
        expected = interrupts.dispatch(row)
        if stopped:
            if (
                last is None
                or row[3] != 0x4E72
                or last[2:4] != row[2:4]
                or row[5] - last[5] != 4
            ):
                raise ValueError(f"{label} invalid STOP poll at row {recorded - 1}")
            expected = expected.replace(" pc ", " poll ", 1)
        last = row
        actual = next(candidate, "")
        if expected != actual:
            # Stay at the declared origin. Retain the first mismatch.
            # Register differences can be counted only while the same
            # tick, event kind and PC continue to pair one-to-one.
            aligned = expected.split(maxsplit=3)[:3] == actual.split(maxsplit=3)[:3]
            if not (bad_starts or bad_polls) or not aligned:
                print(
                    label,
                    "timeline diverged after"
                    if bad_starts or bad_polls
                    else "DIFFERENT after",
                    count,
                    "starts",
                    f"and {polls} STOP polls"
                    if edges is not None
                    else "(STOP polls unobserved)",
                    "in field",
                    field,
                    "previous",
                    previous,
                    "reference",
                    expected,
                    "candidate",
                    actual or "END",
                )
            if not aligned:
                return True
            if stopped:
                bad_polls += 1
            else:
                bad_starts += 1
        previous = actual
        if stopped:
            polls += 1
        else:
            count += 1
    if change is not None:
        raise ValueError(f"{label} STOP transition outside CPU recording")
    extra = next(candidate, "")
    if extra and int(extra.split()[0]) < limit:
        print(label, "DIFFERENT after", count, "starts, extra candidate", extra)
        return True
    if bad_starts or bad_polls:
        print(
            label,
            "DIFFERENT register rows",
            bad_starts,
            "of",
            count,
            "starts,",
            f"{bad_polls} of {polls} STOP polls"
            if edges is not None
            else "STOP polls unobserved",
        )
        return True
    print(
        label,
        "EXACT",
        count,
        "starts",
        f"and {polls} STOP polls" if edges is not None else "(STOP polls unobserved)",
    )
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
            stream.seek((fields - 1) * (4 + denise.FIELD * 2))
            if int.from_bytes(stream.read(4), "little") != fields:
                raise ValueError(f"{name} missing or interlaced field")
            different |= bool(
                denise.verdict(
                    f"RGB565 field {number}",
                    name,
                    stream.read(denise.FIELD * 2),
                    actual,
                )
            )
    return different


def check_pins(label, pc, d0):
    # After MOVE.B CIAA_PRA,D0 at $FC0036. Track zero, not ready,
    # no change pending and writable. Do not infer this from a config file.
    if pc != 0xFC003C or d0 & 0x3C != 0x2C:
        raise ValueError(f"{label} unexpected DF0 status at {pc:x}: {d0:x}")


def verify_drive(run, root, extra=None):
    record = run.record
    with tempfile.TemporaryDirectory(dir=root) as folder:
        path = Path(folder)
        machine, disk = winuae.media(
            path, run.A500, winuae.words("df0-status"), b"", record.ADF_SIZE
        )
        replay = record.Replay(None, 1, "")
        if extra is None:
            label = "FS-UAE"
            record.record(path, machine, disk, replay)
            trace = path / record.reference_name(False)
        else:
            label = "WinUAE"
            trace = run.capture(path, path, machine, disk, replay, False, extra)
        with trace.open("rb") as stream:
            stream.seek(7 * record.ROW.size)
            row = record.ROW.unpack(stream.read(record.ROW.size))
        check_pins(label, row[2], row[13])


def first_read(log):
    # WinUAE 877cde8b DISK_start, stock case. Preserve the verdict
    # independently of the earlier CPU and later video comparisons.
    expected = (
        "disk 1 tick 97757880 field 172 Some(Read) words 7358 address 6b14 track 0"
    )
    actual = next((s for s in log.splitlines() if s.startswith("disk ")), None)
    if actual != expected:
        print(
            "WinUAE first DMA start DIFFERENT", expected, "candidate", actual or "END"
        )
        return True
    print("WinUAE first DMA start EXACT", actual)
    return False


def first_words(stream):
    _, words = next(blocks.reads(stream), (None, []))
    return [f"RAM {tick} {address:x} {word:04x}" for tick, address, word in words]


def compare_read(expected, actual):
    def split(rows):
        bus, values = [], []
        for line in rows:
            tag, tick, address, word = line.split()
            if tag != "RAM" or len(word) != 4 or not 0 <= int(word, 16) <= 0xFFFF:
                raise ValueError(f"Bad DMA sample {line}")
            bus.append(f"RAM {tick} {address}")
            values.append(word)
        return bus, values

    want_bus, want_data = split(expected)
    got_bus, got_data = split(actual)
    bus_diff = compare_column("RAM", want_bus, got_bus)
    data_diff = compare_column("data", want_data, got_data)
    if data_diff and len(want_data) == len(got_data) >= 2:
        # Diagnostic only. Check both directions across word boundaries,
        # without altering the strict comparison or accepting a short read.
        ref = "".join(f"{int(word, 16):016b}" for word in want_data)
        got = "".join(f"{int(word, 16):016b}" for word in got_data)
        for label, left, right in (("candidate", got, ref), ("reference", ref, got)):
            if left[1:] == right[:-1]:
                print(
                    f"{label} leads with one extra bit, {len(ref) - 1} overlapping bits match"
                )
    return bus_diff or data_diff


def compare_column(label, expected, actual):
    common = min(len(expected), len(actual))
    differences = [i for i in range(common) if expected[i] != actual[i]]
    if not differences and len(expected) == len(actual):
        print(f"WinUAE first DMA {label} EXACT", common)
        return False
    i = differences[0] if differences else common
    print(
        f"WinUAE first DMA {label} DIFFERENT word",
        i + 1,
        expected[i] if i < len(expected) else "END",
        "candidate",
        actual[i] if i < len(actual) else "END",
        "mismatched pairs",
        len(differences),
        "of",
        common,
        "lengths",
        len(expected),
        len(actual),
    )
    return True


def measure(
    run, files, fields, archive, root, video, stock, buffered=False, polled=False
):
    record = run.record
    rom = files["a500"]
    machine = dataclasses.replace(run.A500, rom=rom)
    disk = None
    options = []
    logs = {}
    if stock:
        run.verify_build()
        disk = files[stock["disk"]]
        events = cold.CASES / "inputs" / (stock["input"] + ".input")
        replay = record.Replay(events, fields, "")
        options = [disk, events, ",".join(map(str, stock["checkpoints"]))]
        extra = run.Extra(settings=("floppy0wp=false",), synchronous_denise=True)
        if buffered:
            options.append("--buffered")
        verify_drive(run, root, extra)
        logs["WinUAE"] = root / "win.dma"
        trace = blocks.capture_win(
            run, root, machine, disk, replay, extra, logs["WinUAE"]
        )
        pixels = run.capture(root, root, machine, disk, replay, True, extra)
    else:
        replay = record.Replay(None, fields, "")
        trace, pixels = capture_win(run, root, machine, replay, video)
    traces = {"WinUAE": trace}
    windows = {"WinUAE": pixels}
    if archive:
        fsuae.compile_reference(
            sys.modules["build"],
            archive,
            root,
            blocks.observe_fs if stock else denise.video if video else None,
        )
        record.OUT = root / "plain" if video else root
        if stock:
            verify_drive(run, root)
        record.record(root, machine, disk, replay)
        traces["FS-UAE"] = root / record.reference_name(False)
        if video:
            record.OUT = root
            tapped = root / "tapped"
            env = {}
            if stock:
                logs["FS-UAE"] = root / "fs.dma"
                env["RUMIGA_DISK_LOG"] = str(logs["FS-UAE"])
            with patch.dict(os.environ, **env):
                record.record(tapped, machine, disk, replay)
            if cold.digest(tapped / record.reference_name(False)) != cold.digest(
                traces["FS-UAE"]
            ):
                raise ValueError("Observers changed FS-UAE dispatches")
            record.record(root, machine, disk, replay, pixels=True)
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
                *(["--polled-keyboard"] if polled else []),
                rom,
                str(limit),
                *([root / "window.bin"] if video else []),
                *options,
            ],
            cwd=HERE.parents[2],
            stdout=stream,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
        )
    sys.stderr.write(result.stderr)
    dma_difference = stock is not None and first_read(result.stderr)
    if stock and not result.returncode:
        captured = root / "window.dma"
        for name, log in logs.items():
            with log.open() as expected, captured.open() as actual:
                dma_difference |= blocks.compare(name, expected, actual)
            if name == "WinUAE":
                with log.open() as expected, captured.open() as actual:
                    dma_difference |= compare_read(
                        first_words(expected), first_words(actual)
                    )
    return check(
        record, root, traces, windows, limits, fields, stock, video, result.returncode
    ) or int(dma_difference)


def check(record, root, traces, windows, limits, fields, stock, video, status):
    different = False
    output = root / "dispatch.txt"
    for name, path in traces.items():
        with path.open("rb") as ref, output.open() as actual:
            rows = (
                row
                for data in iter(lambda: ref.read(record.ROW.size * 4096), b"")
                for row in record.ROW.iter_unpack(data)
            )
            edges = None
            if name == "WinUAE":
                with (root / "stop.txt").open() as log:
                    edges = stop.transitions(log)
            different |= compare(rows, actual, limits[name], name, edges)
    if video and not status:
        window = root / "window.bin"
        if stock:
            for n in stock["checkpoints"]:
                different |= compare_video(window.with_suffix(f".{n}.bin"), windows, n)
        else:
            different |= compare_video(window, windows, fields)
    return status or int(different)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ref", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--fields", type=int)
    parser.add_argument(
        "--workbench",
        action="store_true",
        help="run the complete stock Workbench 1.3D replay including all video checkpoints",
    )
    parser.add_argument(
        "--video", action="store_true", help="also compare the final active PAL window"
    )
    parser.add_argument(
        "--buffered", action="store_true", help="use buffered DD timing for --workbench"
    )
    parser.add_argument(
        "--polled-keyboard", action="store_true", help="use line-polled keyboard bytes"
    )
    args = parser.parse_args()
    print("Keyboard", "polled" if args.polled_keyboard else "wire")
    if args.buffered and not args.workbench:
        parser.error("--buffered requires --workbench")
    matrix, _ = cold.definitions()
    stock = matrix["case"]["stock"] if args.workbench else None
    if args.fields is not None and (stock or not 1 <= args.fields <= 256):
        parser.error("--fields selects 1..256 markers for empty DF0 only")
    if (args.archive or args.video) and not args.ref:
        parser.error("Use --ref with --archive or --video")
    fields = stock["checkpoints"][-1] if stock else args.fields or 256
    profile = "stock" if stock else "a500"
    try:
        files = (
            cold.resolve(matrix, stock)
            if stock
            else cold.resolve_media(matrix, {"a500"})
        )
    except FileNotFoundError as e:
        if args.ref:
            parser.error(str(e))
        print(profile, "SKIP", e)
        return 0
    if not args.ref:
        print(profile, "VERIFIED")
        return 0
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    cold.TARGET.mkdir(exist_ok=True)
    if shutil.disk_usage(cold.TARGET).free < fields * 16 * 1024**2 + 1024**3:
        raise ValueError("Insufficient space for full CPU recording")
    with tempfile.TemporaryDirectory(dir=cold.TARGET) as tmp:
        return measure(
            run,
            files,
            fields,
            args.archive,
            Path(tmp),
            args.video or args.workbench,
            stock,
            args.buffered,
            args.polled_keyboard,
        )


if __name__ == "__main__":
    sys.exit(main())
