"""Shared cold PAL DMA reference captures and comparisons."""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import winuae
from uae import call


def capture(run, tmp, prog, binary, *, drive=False, replay=None):
    """Retain the native trace in the suite's temporary directory, not in RAM."""
    record = run.record
    with tempfile.TemporaryDirectory(dir=tmp) as path:
        root = Path(path)
        machine, adf = winuae.media(root, run.A500, prog, b"", record.ADF_SIZE)
        if replay is None:
            replay = record.Replay(None, 2, "")
        if binary:
            with patch.object(run, "BINARY", binary):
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
            hook = root / ("disk.log" if drive else "dma.log")
            variable = "RUMIGA_DISK_LOG" if drive else "RUMIGA_DMA_LOG"
            with patch.dict(os.environ, {variable: str(hook)}):
                record.record(root, machine, adf, replay)
            trace = root / record.reference_name(False)
        log = hook.read_text(errors="replace") if hook.exists() else ""
        with tempfile.NamedTemporaryFile(dir=tmp, delete=False) as saved:
            destination = Path(saved.name)
        return trace.replace(destination), log


def compare(run, tmp, probe, fs=None, *, collisions=False):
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
    candidate = subprocess.check_output(
        ["cargo", "run", "--locked", "--quiet", "--example", probe.EXAMPLE],
        text=True,
        cwd=HERE.parents[2],
    )
    observations = []
    for case, prog in probe.programs():
        for reference in ("WinUAE", "FS-UAE") if fs else ("WinUAE",):
            if reference == "WinUAE":
                original, _ = capture(run, tmp, prog, base)
                repeat, log = capture(run, tmp, prog, tmp / "winuae")
            else:
                run.record.OUT = fs / "plain"
                original, _ = capture(run, tmp, prog, None)
                run.record.OUT = fs
                repeat, log = capture(run, tmp, prog, None)
            observations.append(
                {
                    "name": case,
                    "reference": reference,
                    "baseline": original,
                    "repeat": repeat,
                    "log": log,
                }
            )
    result = call(
        "disk.dma.compare",
        candidate=candidate,
        observations=observations,
        fs_detail=sorted(probe.FS_DETAIL),
        fs_event=probe.FS_EVENT,
        frozen=(HERE.parent / f"cases/{probe.EXAMPLE}/windows.txt")
        .read_text()
        .splitlines(),
        collisions=collisions,
        fs=fs is not None,
    )
    return int(bool(result))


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
