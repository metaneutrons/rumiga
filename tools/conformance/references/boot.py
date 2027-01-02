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
import stop
import winuae
from uae import call, source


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


def end_tick(path, fields, label):
    count, tick = call("control.end", trace=path, fields=fields)
    print(label, "MEASURED", fields, "markers", count, "records", cold.digest(path))
    return tick


def compare(rows, candidate, limit, label, edges=None):
    """Compare a small synthetic CPU trace through the Rust evaluator."""
    return call(
        "boot.compare",
        rows=list(rows),
        candidate=list(candidate),
        limit=limit,
        label=label,
        edges=edges,
    )


def compare_file(trace, candidate, limit, label, edges=None):
    """Stream a recorded CPU trace and candidate dispatch file in Rust."""
    return call(
        "boot.compare_file",
        trace_path=Path(trace),
        candidate_path=Path(candidate),
        limit=limit,
        label=label,
        edges=edges,
    )


compare_video = denise.compare_video


def check_pins(label, pc, d0):
    call("boot.check_pins", label=label, pc=pc, d0=d0)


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
        call("boot.check_pins", label=label, trace=trace)


def first_read(log):
    return call("boot.first_read", log=log)


def first_words(stream):
    return call("boot.first_words", lines=source(stream))


def compare_read(expected, actual):
    return call("boot.compare_read", expected=list(expected), actual=list(actual))


def compare_first_block(expected, actual):
    return call(
        "boot.compare_first_block",
        expected=source(expected),
        actual=source(actual),
    )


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
            call(
                "control.identity",
                first=cold.digest(tapped / record.reference_name(False)),
                second=cold.digest(traces["FS-UAE"]),
                reason="Observers changed FS-UAE dispatches",
            )
            record.record(root, machine, disk, replay, pixels=True)
            windows["FS-UAE"] = root / record.reference_name(True)
    limits = {name: end_tick(path, fields, name) for name, path in traces.items()}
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
            dma_difference |= blocks.compare(name, log, captured)
            if name == "WinUAE":
                dma_difference |= compare_first_block(log, captured)
    return check(
        root, traces, windows, limits, fields, stock, video, result.returncode
    ) or int(dma_difference)


def check(root, traces, windows, limits, fields, stock, video, status):
    different = False
    output = root / "dispatch.txt"
    for name, path in traces.items():
        edges = None
        if name == "WinUAE":
            with (root / "stop.txt").open() as log:
                edges = stop.transitions(log)
        different |= compare_file(path, output, limits[name], name, edges)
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
