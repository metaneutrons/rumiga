"""Shared cold PAL DMA comparison for chip bus fixtures."""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import disk
import winuae


def capture(run, tmp, prog, binary):
    record = run.record
    with tempfile.TemporaryDirectory(dir=tmp) as path:
        root = Path(path)
        machine, adf = winuae.media(root, run.A500, prog, b"", record.ADF_SIZE)
        replay = record.Replay(None, 2, "")
        if binary:
            run.BINARY = binary
            trace = run.capture(
                root,
                root,
                machine,
                adf,
                replay,
                False,
                run.Extra(synchronous_denise=True),
            )
            hook = root / "winuae.log"
        else:
            hook = root / "dma.log"
            previous = os.environ.get("RUMIGA_DMA_LOG")
            os.environ["RUMIGA_DMA_LOG"] = str(hook)
            try:
                record.record(root, machine, adf, replay)
            finally:
                if previous is None:
                    del os.environ["RUMIGA_DMA_LOG"]
                else:
                    os.environ["RUMIGA_DMA_LOG"] = previous
            trace = root / record.reference_name(False)
        log = hook.read_text(errors="replace") if hook.exists() else ""
        return trace.read_bytes(), [
            l[4:] for l in log.splitlines() if l.startswith("DMA ")
        ]


def measure(run, tmp, probe, fs=None):
    run.verify_build()
    base = run.BINARY
    winuae.instrument(Path(run.OUT), tmp, probe.observe, probe.UNITS)
    print(
        "WinUAE baseline/observer",
        run.record.digest(base),
        run.record.digest(tmp / "winuae"),
    )
    if fs:
        for folder in (fs / "plain", fs):
            run.record.OUT = folder
            print("FS-UAE binary", run.record.digest(run.record.reference_binary()))
    for name, prog in probe.programs():
        for ref in ["WinUAE", "FS-UAE"] if fs else ["WinUAE"]:
            if ref == "WinUAE":
                original, _ = capture(run, tmp, prog, base)
                repeat, bus = capture(run, tmp, prog, tmp / "winuae")
            else:
                run.record.OUT = fs / "plain"
                original, _ = capture(run, tmp, prog, None)
                run.record.OUT = fs
                repeat, bus = capture(run, tmp, prog, None)
            if original != repeat:
                raise ValueError(f"{ref} {name}: observer changed CPU trace")
            rows = list(disk.dispatches(run.record, original))
            terminal = int(rows[-1].split()[0])
            yield name, ref, rows, [r for r in bus if int(r.split()[0]) <= terminal]


def compare(run, tmp, probe, fs=None, extra=None):
    raw = subprocess.check_output(
        ["cargo", "run", "--locked", "--quiet", "--example", probe.EXAMPLE],
        text=True,
        cwd=HERE.parents[2],
    )
    cases = {}
    for line in raw.splitlines():
        name, row = line.split(" ", 1)
        cpu, bus = cases.setdefault(name, ([], []))
        (cpu if " pc " in row else bus).append(row)
    different = False
    frozen = []
    for name, ref, rows, bus in measure(run, tmp, probe, fs):
        cpu, events = cases[name]
        if ref == "WinUAE":
            frozen.extend([name, *disk.compact(rows), *bus])
        else:
            detail = [row for row in bus if row.split()[1] in probe.FS_DETAIL]
            if detail:
                print(name, "FS-UAE detail", *detail, flush=True)
                bus = [row for row in bus if row.split()[1] not in probe.FS_DETAIL]
            events = [row for row in events if row.split()[1] == probe.FS_EVENT]
        different |= disk.verdict(name, ref + " CPU", rows, cpu)
        if extra:
            different |= extra(name, ref, rows, cpu)
        label = "fetches" if probe.FS_EVENT == "fetch" else "writes"
        different |= disk.verdict(
            name, ref + (" bus" if ref == "WinUAE" else f" {label}"), bus, events
        )
        if ref == "FS-UAE" and (events or bus):
            # Separate timing-only differences without relaxing the verdict.
            disk.verdict(
                name,
                "FS-UAE values",
                [r.split()[2:] for r in bus],
                [r.split()[2:] for r in events],
            )
    if (
        frozen
        != (HERE.parent / f"cases/{probe.EXAMPLE}/windows.txt").read_text().splitlines()
    ):
        raise ValueError("WinUAE measurements changed")
    return int(different)


def main(probe, check=compare):
    parser = argparse.ArgumentParser(description=probe.__doc__)
    parser.add_argument("ref", type=Path)
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as path:
        tmp = Path(path)
        if args.archive:
            import fsuae

            fsuae.compile_reference(
                sys.modules["build"], args.archive, tmp, probe.observe_fs
            )
        return check(run, tmp, probe, tmp if args.archive else None)
