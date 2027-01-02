"""Measure TOD re-entry after acknowledging a held CIA-A interrupt."""

import argparse
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import fsuae
import interrupts
import winuae


def programs():
    setup, warm, arm, handler, rte = winuae.words("irq-tod").split("\n\n")
    windows = (HERE.parent / "cases/interrupts/tod-ack.txt").read_text().strip()
    released, held = windows.split("\n\n")
    for previous in (False, True):
        for clear_first in (False, True):
            first = " ".join(reversed(warm.splitlines())) if previous else warm
            ack = " ".join(reversed(handler.splitlines())) if clear_first else handler
            words = "4e71 " * 345 + f"{setup} {first} {arm} {ack} {rte}"
            name = f"prior={'Paula' if previous else 'CIA'} handler={'Paula' if clear_first else 'CIA'}"
            yield name, words, (held if clear_first else released).splitlines()


def entries(record, cpu):
    result = []
    for row in record.ROW.iter_unpack(cpu):
        if row[0]:
            break
        if row[2] in (0xFC033A, 0xFC0338):
            result.append(interrupts.dispatch(row))
        if row[2] == 0xFC0338:
            return result
    raise ValueError("Missing terminal branch after TOD handler")


def rotate(name, source):
    # Sensitivity control only. Keep both slots free and change the
    # allocator's initial search index without touching interrupt logic.
    anchor = "event2next = 0;"
    if name != "events" or source.count(anchor) != 1 or "event2max = 2;" not in source:
        raise ValueError("Unexpected event allocator initialization")
    return source.replace(anchor, "event2next = 1;")


def measure(run, root, *, fs, control):
    baseline = run.BINARY
    if control:
        winuae.instrument(run.OUT, root, rotate, ("events",))
    tail = bytes.fromhex("0018 0019 001a 001b 001c 001d 001e 001f")
    different = False
    for name, program, expected in programs():
        args = run.A500, program, tail
        cpu, _ = interrupts.capture_pair(run, root, baseline, baseline, args)
        samples = [("WinUAE", cpu)]
        if control:
            binary = root / "winuae"
            cpu, _ = interrupts.capture_pair(run, root, binary, binary, args)
            samples.append(("modified WinUAE", cpu))
        if fs:
            samples.append(
                ("FS-UAE", fsuae.repeat(run.record, root, name, program, tail))
            )
        for label, trace in samples:
            rows = entries(run.record, trace)
            match = rows == expected
            print(name, label, "EXACT" if match else "DIFFERENT", *rows, sep=" | ")
            different |= not match
    return int(different)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ref", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--control", action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    if run.REVISION not in (winuae.REVISION, winuae.CONTINUOUS_TOD):
        parser.error("Unexpected WinUAE revision")
    run.verify_build()
    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as tmp:
        root = Path(tmp)
        if args.archive:
            fsuae.compile_reference(sys.modules["build"], args.archive, root)
        with (
            patch.object(run, "BINARY", run.BINARY),
            patch.object(run.record, "OUT", root),
        ):
            return measure(run, root, fs=bool(args.archive), control=args.control)


if __name__ == "__main__":
    sys.exit(main())
