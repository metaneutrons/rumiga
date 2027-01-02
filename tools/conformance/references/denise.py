"""Raw PAL RGB565 field comparison. No centering, scaling or clock realignment."""

import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bitplanes
import fsuae
import uae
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
        return path.read_bytes()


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
            if folder:
                plain = capture(run, root, prog, folder / "plain", False)
                tapped = capture(run, root, prog, folder, False)
                uae.repeat(
                    plain, tapped, f"{name}: video tap changed FS-UAE dispatches"
                )
            rgb = capture(run, root, prog, folder)
            repeated = capture(run, root, prog, folder)
            uae.repeat(rgb, repeated, f"{name}: unstable {label} pixels")
            yield name, label, rgb


def verdict(name, label, rgb, actual):
    return uae.call(
        "video.verdict", name=name, label=label, expected=rgb, actual=actual
    )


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
    return compare_fields(raw, suite, fs, measure(run, root, fs, suite))


def compare_fields(raw, suite, fs, observations):
    labels = ["WinUAE", "FS-UAE"] if fs else ["WinUAE"]
    names = [name for name, _ in bitplanes.programs(suite)]
    return uae.call(
        "video.compare_fields",
        candidate=raw,
        names=names,
        labels=labels,
        observations=[
            {"case": name, "label": label, "pixels": rgb}
            for name, label, rgb in observations
        ],
    )


def compare_video(output, paths, fields):
    """Compare a boot checkpoint with one or more complete PAL references."""
    return uae.call(
        "video.boot_compare",
        output=output,
        paths=[{"label": label, "path": path} for label, path in paths.items()],
        fields=fields,
    )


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
