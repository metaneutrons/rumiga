"""Raw PAL RGB565 field comparison. No centering, scaling or clock realignment."""

import argparse
import io
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bitplanes
import fsuae
import winuae

WIDTH, LINES = 752, 286
PITCH = WIDTH * 2
FIELD = PITCH * LINES


def video(src):
    # The field marker precedes redraw. Observe the completed field before
    # framewait exchanges host buffers. No changes to the drawing path.
    sys.modules["build"].insert(
        src / "custom.cpp",
        "bool frameok = framewait ();",
        "extern void rumiga_pixels(unsigned int);\n    rumiga_pixels(g_uae_vsync_counter);\n    ",
    )


def capture(run, root, program, fs=None, pixels=True):
    with tempfile.TemporaryDirectory(dir=root) as work:
        tmp = Path(work)
        rec = run.record
        machine, adf = winuae.media(tmp, run.A500, program, b"", rec.ADF_SIZE)
        replay = rec.Replay(None, 1, "")
        if fs:
            rec.OUT = fs
            rec.record(tmp, machine, adf, replay, pixels=pixels)
            path = tmp / rec.reference_name(pixels)
        else:
            path = run.capture(
                tmp,
                tmp,
                machine,
                adf,
                replay,
                pixels,
                run.Extra(synchronous_denise=True),
            )
        data = path.read_bytes()
        if not pixels:
            return data
        if data[:4] != bytes([1, 0, 0, 0]):
            raise ValueError("Expected first non-interlaced field")
        return data[4:]


def measure(run, root, fs, suite):
    run.verify_build()
    print("WinUAE", run.record.digest(run.BINARY))
    if fs:
        for folder in (fs / "plain", fs):
            run.record.OUT = folder
            print("FS-UAE", run.record.digest(run.record.reference_binary()))
    for name, prog in bitplanes.programs(suite):
        for label, folder in [("WinUAE", None), ("FS-UAE", fs)]:
            if label == "FS-UAE" and not folder:
                continue
            if folder and capture(run, root, prog, folder / "plain", False) != capture(
                run, root, prog, folder, False
            ):
                raise ValueError(f"{name}: video tap changed FS-UAE dispatches")
            rgb = capture(run, root, prog, folder)
            if rgb != capture(run, root, prog, folder):
                raise ValueError(f"{name}: unstable {label} pixels")
            yield name, label, rgb


def candidate(data, suite="denise"):
    stream = io.BytesIO(data)
    for name, _ in bitplanes.programs(suite):
        if stream.readline() != f"{name}\n".encode():
            raise ValueError(f"{name}: invalid candidate order")
        buf = stream.read(FIELD)
        if len(buf) != FIELD:
            raise ValueError(f"{name}: truncated candidate")
        yield name, b"".join(buf[i : i + PITCH] * 2 for i in range(0, FIELD, PITCH))
    if stream.read(1):
        raise ValueError("Unexpected candidate data")


def verdict(name, label, rgb, actual):
    if len(rgb) != FIELD * 2 or len(actual) != len(rgb):
        raise ValueError(f"{name}: wrong field size")
    if rgb == actual:
        print(name, label, "EXACT", flush=True)
        return 0
    count = 0
    for i in range(0, len(rgb), 2):
        if rgb[i : i + 2] != actual[i : i + 2]:
            if not count:
                y, x = divmod(i // 2, WIDTH)
                previous = rgb[i - 2 : i][::-1].hex() if i else "none"
                first = f"previous={previous} x={x} y={y} VPOS={26 + y // 2} expected={rgb[i : i + 2][::-1].hex()} actual={actual[i : i + 2][::-1].hex()}"
            count += 1
    print(name, label, "DIFFERENT", count, first, flush=True)
    return count


def compare(run, root, fs, suite="denise"):
    raw = subprocess.check_output(
        [
            "cargo",
            "run",
            "--locked",
            "--release",
            "--quiet",
            "--example",
            "denise",
            "--",
            suite,
        ],
        cwd=HERE.parents[2],
    )
    different = 0
    inputs = iter(candidate(raw, suite))
    observations = iter(measure(run, root, fs, suite))
    for case, actual in inputs:
        for reference in ["WinUAE", "FS-UAE"] if fs else ["WinUAE"]:
            if (observation := next(observations, None)) is None or observation[:2] != (
                case,
                reference,
            ):
                raise ValueError(f"{case}: missing or unordered {reference} field")
            different += verdict(case, reference, observation[2], actual)
    if next(observations, None) is not None:
        raise ValueError("Extra observation")
    return int(different != 0)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ref", type=Path)
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as work:
        root = Path(work)
        if args.archive:
            fsuae.compile_reference(sys.modules["build"], args.archive, root, video)
        return compare(run, root, root if args.archive else None)


if __name__ == "__main__":
    sys.exit(main())
