"""Decode the vAmigaTS PAL todtim bars in unfiltered RGB565 captures."""

import argparse
import dataclasses
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cold
import denise
import fsuae
import uae

# A500 ECS photograph, deterministic Rumiga OCS field 460, original disk SHA-256.
CASES = {
    "todcntA1": (
        0x05CF,
        0x05CF,
        "03192d140006e5d53a3a8ec2aa3681a1950ff889d1a0ae463414ceda874f74c0",
    ),
    "todcntB1": (
        0x0571,
        0x0570,
        "fd11f7c607c5ecc1850b0907f1cae1ef6e7f0f09e011344db921ebcdeb60d5a1",
    ),
    "todirqA1": (
        0x0658,
        0x0659,
        "4f0e153b3aae30a70d4a49217c4b33c02c9fed8de4dc20968e21542a43b70ce0",
    ),
    "todirqB1": (
        0x0669,
        0x0669,
        "07e0cf6e017d286dfb09e028879d2c202585cd900be156aee8d415597068320f",
    ),
}
FIELDS = range(200, 461)


def bars(data, *, doubled=False):
    return uae.call("video.bars", data=data, doubled=doubled)


def sample(path, field):
    return uae.call("video.sample", data=path, field=field)


def candidate(root, rom, disk):
    events = root / "empty.input"
    events.write_text("rumiga.input-recording.v1\n")
    result = subprocess.run(
        [
            "cargo",
            "run",
            "--quiet",
            "--release",
            "--locked",
            "--example",
            "boot",
            "--",
            rom,
            "262500000",
            root / "window.bin",
            disk,
            events,
            ",".join(map(str, FIELDS)),
        ],
        cwd=cold.TARGET.parent,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
        check=False,
        timeout=600,
    )
    if result.returncode:
        raise ValueError(f"{disk.stem} boot failed: {result.stderr[-1000:]}")
    return uae.call(
        "video.tod_samples",
        samples=[
            {"path": root / f"window.{field}.bin", "field": field} for field in FIELDS
        ],
    )


def reference(path):
    return uae.call("video.reference", path=path, start=FIELDS[0], count=len(FIELDS))


def compare(name, label, values, observed, photo):
    return uae.call(
        "video.compare_tod",
        name=name,
        label=label,
        values=values,
        observed=observed,
        photo=photo,
        first_field=FIELDS[0],
    )


def references(run, root, build, rom, disk):
    machine = dataclasses.replace(run.A500, rom=rom)
    record = run.record
    replay = record.Replay(None, FIELDS[-1], "")
    path = run.capture(
        root, root, machine, disk, replay, True, run.Extra(synchronous_denise=True)
    )
    yield "WinUAE", reference(path)
    if build:
        traces = []
        for output in (build / "plain", build):
            record.OUT = output
            record.record(root, machine, disk, replay)
            trace = root / record.reference_name(False)
            traces.append(cold.digest(trace))
            trace.unlink()
        uae.call(
            "control.identity",
            first=traces[0],
            second=traces[1],
            reason="Video observer changed FS-UAE dispatches",
        )
        record.record(root, machine, disk, replay, pixels=True)
        yield "FS-UAE", reference(root / record.reference_name(True))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disks", type=Path, help="vAmigaTS CIA/TOD/todtim directory")
    parser.add_argument("--ref", type=Path, help="Unix WinUAE builder checkout")
    parser.add_argument("--archive", type=Path, help="FS-UAE 3.2.35 tarball")
    args = parser.parse_args()
    if args.archive and not args.ref:
        parser.error("--archive requires --ref")
    if not args.disks:
        if args.ref:
            parser.error("--ref requires --disks")
        print("todtim SKIP supply --disks and RUMIGA_MEDIA_A500")
        return 0
    try:
        rom = cold.resolve_media(cold.definitions()[0], {"a500"})["a500"]
        disks = {name: args.disks.resolve() / name / (name + ".adf") for name in CASES}
        for name, disk in disks.items():
            if cold.digest(disk) != CASES[name][2]:
                parser.error(f"{disk}: unexpected SHA-256")
    except (OSError, ValueError) as error:
        parser.error(str(error))

    cold.TARGET.mkdir(exist_ok=True)
    if shutil.disk_usage(cold.TARGET).free < (10 if args.ref else 1) * 1024**3:
        parser.error("Insufficient space for captures")
    failed = False
    with tempfile.TemporaryDirectory(dir=cold.TARGET) as tmp:
        build = Path(tmp) if args.archive else None
        if args.ref:
            sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
            import run

            run.verify_build()
            if build:
                fsuae.compile_reference(
                    sys.modules["build"], args.archive, build, denise.video
                )
        for name, disk in disks.items():
            with tempfile.TemporaryDirectory(dir=tmp) as case:
                root = Path(case)
                photo, expected, _ = CASES[name]
                values = candidate(root, rom, disk)
                failed |= uae.call(
                    "video.tod_regression",
                    name=name,
                    values=values,
                    photo=photo,
                    expected=expected,
                    first_field=FIELDS[0],
                )
                if args.ref:
                    for label, observed in references(run, root, build, rom, disk):
                        failed |= compare(name, label, values, observed, photo)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
