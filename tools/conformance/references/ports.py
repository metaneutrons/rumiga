"""PAL A500 controller inputs, POT lines and keyboard handshake."""

import argparse
import hashlib
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import itertools

import disk
import fsuae
import winuae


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
        program = " ".join(
            "4e71 " * int(word[1:]) if word.startswith("*") else word for word in words
        )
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
                if original != repeat:
                    raise ValueError(f"{name}: unstable {label}")
                yield name, label, list(disk.dispatches(run.record, repeat))


def reads(program, rows):
    """Absolute long MOVE.B/W to D0/D1, sampled on the next dispatch."""
    words = program.split()
    samples = []
    for before, after in itertools.pairwise(rows):
        pc = before.split()[2]
        op = words[(int(pc, 16) - 0xFC0008) // 2]
        # ANDI.W exercises a read-modify-write. Its flags are in
        # the CPU stream, not a separate D0/D1 read sample.
        if op in ("4e71", "13fc", "33fc", "0279"):
            continue
        if op not in ("1039", "1239", "3039", "3239"):
            raise ValueError(f"{pc} unexpected opcode {op}")
        reg = 6 + int(op[1] == "2")
        mask = 0xFF if op.startswith("1") else 0xFFFF
        samples.append(f"{pc} {int(after.split()[reg], 16) & mask:x}")
    if not samples:
        raise ValueError("Missing input reads")
    return samples


def candidate(*args):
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
    cases = {}
    for line in output.splitlines():
        name, row = line.split(" ", 1)
        cases.setdefault(name, []).append(row)
    return cases


def sync_measure(run, tmp, fs):
    run.verify_build()
    for name, prog, events, _ in programs("sync"):
        for label, folder in [("WinUAE", None), ("FS-UAE", fs)]:
            if label == "FS-UAE" and not folder:
                continue
            trace = capture(run, tmp, prog, events, folder, fields=2)
            if trace != capture(run, tmp, prog, events, folder, fields=2):
                raise ValueError(f"{name}: unstable {label}")
            yield name, label, list(disk.dispatches(run.record, trace))


# The continuous-clock TOD build changes four compact rows. Pin the
# complete ordered suite independently without duplicating all the rows.
CONTINUOUS_TOD = "984875027c38d332261809b58fafce53306f1a61"
CONTINUOUS_SHA256 = "24d6500503a4f31191a577ec7dd6bed4155339d4f3933637b7f1bfba9ebc13f8"


def verify_windows(revision, suite, rows):
    if revision == winuae.REVISION:
        valid = (
            rows
            == (HERE.parent / f"cases/{suite}/windows.txt").read_text().splitlines()
        )
    elif suite == "sync" and revision == CONTINUOUS_TOD:
        data = ("\n".join(rows) + "\n").encode()
        valid = hashlib.sha256(data).hexdigest() == CONTINUOUS_SHA256
    else:
        raise ValueError(f"Unverified WinUAE revision {revision} for {suite}")
    if not valid:
        raise ValueError(
            f"WinUAE {revision} does not reproduce the frozen {suite} windows"
        )


def compare(run, tmp, fs, *, sync=False, polled=False):
    suite = "sync" if sync else "ports"
    mode = ["--polled-keyboard"] if polled else []
    cases = candidate("--sync") if sync else candidate(*mode)
    print("Keyboard", "polled" if polled else "wire")
    floating = None if sync else candidate(*mode, "--floating")
    programs_by_name = {name: program for name, program, _, _ in programs(suite)}
    if list(cases) != list(programs_by_name):
        raise ValueError("Missing or reordered cases")
    frozen = []
    different = False
    observations = sync_measure if sync else measure
    for name, label, expected in observations(run, tmp, fs):
        if label == "WinUAE":
            frozen.extend([name, *disk.compact(expected)])
        actual = cases[name]
        program = programs_by_name[name]
        different |= disk.verdict(name, label + " CPU", expected, actual)
        different |= disk.verdict(
            name, label + " reads", reads(program, expected), reads(program, actual)
        )
        # Secondary sensitivity run. Never replace a primary verdict.
        if floating is not None:
            disk.verdict(
                name,
                label + " floating",
                reads(program, expected),
                reads(program, floating[name]),
            )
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
