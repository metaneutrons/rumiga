"""PAL A500 controller inputs, POT lines and keyboard handshake."""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import fsuae
import winuae
from uae import call, repeat as verify_repeat


def inject(body, win):
    key = "static void check_keyboard(void)\n{"
    if body.count(key) != 1:
        raise ValueError("Unexpected keyboard entry point")
    # Use the normal input queue. No writes to the CIA or its interrupt flags.
    arg = ", true" if win else ""
    return body.replace(
        key,
        key
        + """
    static bool posted = false;
    if (!posted && getenv("RUMIGA_KEYPAIR")) {
        posted = true;
        if (!record_key_direct(0x40ARG) || !record_key_direct(0x41ARG)) abort();
    }
""".replace("ARG", arg),
    )


def observe_fs(src):
    unit = src / "cia.cpp"
    unit.write_text(inject(unit.read_text(), False))


def programs(suite="ports"):
    for line in (HERE.parent / f"roms/{suite}.txt").read_text().splitlines():
        name, kind, x, y, buttons, *words = line.split()
        program = winuae.expand(words)
        events = []
        if kind == "mouse":
            events = [
                f"mouse {x} {y}",
                f"buttons {int(buttons) & 1} {int(buttons) >> 1}",
            ]
        elif kind == "stick":
            events = [f"stick {x} {buttons}"]
        elif kind not in ("keys", "none"):
            raise ValueError(kind)
        yield name, program, events, kind == "keys"


def capture(run, tmp, prog, events, fs, *, fields=1):
    rec = run.record
    with tempfile.TemporaryDirectory(dir=tmp) as dr:
        root = Path(dr)
        machine, adf = winuae.media(root, run.A500, prog, b"", rec.ADF_SIZE)
        path = None
        if events:
            path = root / "input.txt"
            path.write_text(
                "rumiga.input-recording.v1\n"
                + "".join(f"1 {s}\n" for s in events)
                + "2 mouse 0 0\n"
            )
        replay = rec.Replay(path, 3 if events else fields, "")
        if fs:
            rec.OUT = fs
            rec.record(root, machine, adf, replay)
            trace = root / rec.reference_name(False)
        else:
            trace = run.capture(
                root,
                root,
                machine,
                adf,
                replay,
                False,
                run.Extra(synchronous_denise=True),
            )
        return trace.read_bytes()


def measure(run, tmp, fs):
    run.verify_build()
    winuae.instrument(Path(run.OUT), tmp, lambda _, s: inject(s, True), ("cia",))
    print("WinUAE", run.record.digest(run.BINARY), run.record.digest(tmp / "winuae"))
    if fs:
        for folder in (fs / "plain", fs):
            run.record.OUT = folder
            print("FS-UAE", run.record.digest(run.record.reference_binary()))
    for name, prog, events, keys in programs():
        for label, folder in [("WinUAE", None), ("FS-UAE", fs)]:
            if label == "FS-UAE" and not folder:
                continue
            with patch.dict(os.environ):
                os.environ.pop("RUMIGA_KEYPAIR", None)
                if keys:
                    os.environ["RUMIGA_KEYPAIR"] = "1"
                with patch.object(
                    run, "BINARY", tmp / "winuae" if keys else run.BINARY
                ):
                    original = capture(
                        run,
                        tmp,
                        prog,
                        events,
                        folder / "plain" if folder and not keys else folder,
                    )
                with patch.object(run, "BINARY", tmp / "winuae"):
                    repeat = capture(run, tmp, prog, events, folder)
                verify_repeat(original, repeat, f"{name}: unstable {label}")
                yield name, label, repeat


def reads(program, rows):
    return call("inputs.reads", program=program, rows=rows)


def candidate(names, *args):
    output = subprocess.check_output(
        [
            "cargo",
            "run",
            "--release",
            "--locked",
            "--quiet",
            "--example",
            "ports",
            "--",
            *args,
        ],
        cwd=HERE.parents[2],
        text=True,
    )
    return call("inputs.candidate", output=output, programs=names)


def sync_measure(run, tmp, fs):
    run.verify_build()
    for name, prog, events, _ in programs("sync"):
        for label, folder in [("WinUAE", None), ("FS-UAE", fs)]:
            if label == "FS-UAE" and not folder:
                continue
            trace = capture(run, tmp, prog, events, folder, fields=2)
            verify_repeat(
                trace,
                capture(run, tmp, prog, events, folder, fields=2),
                f"{name}: unstable {label}",
            )
            yield name, label, trace


CONTINUOUS_TOD = winuae.CONTINUOUS_TOD


def verify_windows(revision, suite, rows):
    call(
        "inputs.verify",
        revision=revision,
        suite=suite,
        rows=rows,
        baseline=winuae.REVISION,
        continuous=CONTINUOUS_TOD,
        fixture=(HERE.parent / f"cases/{suite}/windows.txt").read_text(),
    )


def compare(run, tmp, fs, *, sync=False, polled=False):
    suite = "sync" if sync else "ports"
    mode = ["--polled-keyboard"] if polled else []
    programs_by_name = {name: program for name, program, _, _ in programs(suite)}
    names = list(programs_by_name)
    cases = candidate(names, "--sync") if sync else candidate(names, *mode)
    print("Keyboard", "polled" if polled else "wire")
    floating = None if sync else candidate(names, *mode, "--floating")
    frozen = []
    different = False
    observations = sync_measure if sync else measure
    for name, label, trace in observations(run, tmp, fs):
        result = call(
            "inputs.capture",
            name=name,
            label=label,
            cpu=trace,
            program=programs_by_name[name],
            actual=cases[name],
            floating=None if floating is None else floating[name],
        )
        frozen.extend(result["window"])
        different |= result["different"]
    verify_windows(run.REVISION, suite, frozen)
    return int(different)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ref", type=Path)
    parser.add_argument("--archive", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--sync", action="store_true")
    mode.add_argument("--polled-keyboard", action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as work:
        root = Path(work)
        if args.archive:
            fsuae.compile_reference(
                sys.modules["build"],
                args.archive,
                root,
                None if args.sync else observe_fs,
            )
        return compare(
            run,
            root,
            root if args.archive else None,
            sync=args.sync,
            polled=args.polled_keyboard,
        )


if __name__ == "__main__":
    sys.exit(main())
