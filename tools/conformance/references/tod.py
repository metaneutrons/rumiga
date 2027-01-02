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
    rows = 2 if doubled else 1
    if len(data) != rows * denise.FIELD:
        raise ValueError("Expected a complete PAL RGB565 field")
    word = 0
    for start in (50, 98):
        for line in range(start, start + 32, 4):
            offset = (line - 26) * rows * denise.PITCH + 360 * 2
            pixel = int.from_bytes(data[offset : offset + 2], "little")
            if pixel not in (0x3186, 0xCE79):
                raise ValueError(f"Unexpected bar colour {pixel:04x} at VPOS {line}")
            word = (word << 1) | (pixel == 0xCE79)
    return word


def sample(path, field):
    data = path.read_bytes()
    if int.from_bytes(data[:8], "little") != field:
        raise ValueError(f"Expected field {field} in {path}")
    return bars(data[8:])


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
    return [sample(root / f"window.{n}.bin", n) for n in FIELDS]


def reference(path):
    words = []
    size = 2 * denise.FIELD
    with path.open("rb") as stream:
        stream.seek((FIELDS[0] - 1) * (4 + size))
        for field in FIELDS:
            if stream.read(4) != field.to_bytes(4, "little"):
                raise ValueError(f"Expected reference marker {field} in {path}")
            words.append(bars(stream.read(size), doubled=True))
    return words


def compare(name, label, values, observed, photo):
    differences = [
        (field, actual, expected)
        for field, actual, expected in zip(FIELDS, values, observed, strict=True)
        if actual != expected
    ]
    first = ""
    if differences:
        field, actual, expected = differences[0]
        first = f", first {field} (Rumiga {actual:04X}, {label} {expected:04X})"
    print(
        name,
        label,
        "DIFFERENT" if differences else "EXACT",
        f"{len(differences)}/{len(FIELDS)} different{first}",
        f"photo hits {observed.count(photo)}, final {observed[-1]:04X}",
    )
    return bool(differences)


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
        if traces[0] != traces[1]:
            raise ValueError("Video observer changed FS-UAE dispatches")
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
                hit = FIELDS[values.index(photo)] if photo in values else None
                print(
                    name,
                    f"photo {photo:04X} first seen {hit}, hits {values.count(photo)}",
                    f"range {min(values):04X}..{max(values):04X} final {values[-1]:04X}",
                )
                failed |= hit is None or any(v >> 8 != photo >> 8 for v in values)
                if values[-1] != expected:
                    print(name, f"Rumiga regression, expected {expected:04X}")
                    failed = True
                if args.ref:
                    for label, observed in references(run, root, build, rom, disk):
                        failed |= compare(name, label, values, observed, photo)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
