"""Replay the same CIA and Paula stimuli against verified Minimig RTL."""

import argparse
import hashlib
import re
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from itertools import groupby
from pathlib import Path

CASES = Path(__file__).resolve().parents[1] / "cases/rtl"
ROOT = CASES.parents[3]
TARGET = ROOT / "target/rtl"
REV = "0173cfa67cb8f59e8bc6a2e51c78b99d80cb4bd3"
URL = f"https://raw.githubusercontent.com/MiSTer-devel/Minimig-AGA_MiSTer/{REV}/rtl"
SOURCES = {
    "cia_int.v": "44394be7f576a6322ee2e72de030461e1cbbba13b07cd10391c58b0a843547b2",
    "cia_timerd.v": "13d4276df5f594c89f5a85224504b6f573e5e4e1e55258cefad6389f16e482e0",
    "paula_intcontroller.v": "48d06cfcd0e5ba93158a57eec1905ed4166b24b830974e77e9090ec17f24e2f7",
}
VECTORS = "48edb259c23cb1313f4d6646493c1190da2842e4bd10929c1b95bf8885ba76ed"
CAPTURE = "c09e5f6e9da323a970e90ac82a2596f319cdbe593b571a42a789ee10648867ce"
STIMULUS = re.compile(r"[0-9]+ [01] [0-3] [01] [0-9]+ [0-9]+ (?:0|154|156) [0-9]+")
PINS = re.compile(
    r"[0-9a-f]{2} [0-9a-f]{6} [0-9a-f]{2} [01] [0-9a-f]{4} [0-9a-f]{4} [0-6]"
)
SIGNALS = ["read", "TOD", "ICR", "IRQ", "INTENA", "INTREQ", "IPL"]


def verify(label, data, expected):
    digest = hashlib.sha256(data).hexdigest()
    if digest != expected:
        raise ValueError(f"{label} SHA-256 {digest}, expected {expected}")


def stage(work, source, fetch):
    for name, digest in SOURCES.items():
        path = source / name
        if fetch:
            data = subprocess.check_output(
                [
                    "curl",
                    "-qfsS",
                    "--proto",
                    "=https",
                    "--max-time",
                    "30",
                    "--max-filesize",
                    "65536",
                    f"{URL}/{name}",
                ],
                timeout=35,
            )
        elif path.is_file():
            data = path.read_bytes()
        else:
            raise ValueError(f"missing {path}, use --fetch or --source DIR")
        verify(name, data, digest)
        (work / name).write_bytes(data)
        if fetch:
            source.mkdir(parents=True, exist_ok=True)
            with tempfile.NamedTemporaryFile(dir=source, delete=False) as tmp:
                tmp.write(data)
            Path(tmp.name).replace(path)


@dataclass(frozen=True)
class Edge:
    name: str
    checkpoint: bool
    tick: int
    stimulus: str
    pins: str


def candidate(text):
    rows = []
    seen = set()
    for line in text.splitlines():
        name, mark, *values = line.split()
        stimulus = " ".join(values[:8])
        pins = " ".join(values[8:])
        if (
            mark not in ("0", "1")
            or not STIMULUS.fullmatch(stimulus)
            or not PINS.fullmatch(pins)
        ):
            raise ValueError(f"invalid candidate row {line}")
        tick = int(values[0])
        if not rows or rows[-1].name != name:
            if name in seen or tick != 4 or (rows and not rows[-1].checkpoint):
                raise ValueError(f"invalid reset at {name} {tick}")
            seen.add(name)
        elif tick != rows[-1].tick + 4:
            raise ValueError(f"missing or repeated edge at {name} {tick}")
        rows.append(Edge(name, mark == "1", tick, stimulus, pins))
    if not rows or not rows[-1].checkpoint:
        raise ValueError("incomplete candidate")
    return rows


def reference(rows, text):
    pins = []
    for row, line in zip(rows, text.splitlines(), strict=True):
        tick, _, sample = line.partition(" ")
        if tick != str(row.tick) or not PINS.fullmatch(sample):
            raise ValueError(f"bad RTL output at {row.name} {row.tick}: {line}")
        pins.append(sample)
    return pins


def checkpoints(rows, pins):
    start = None
    for row, sample in zip(rows, pins, strict=True):
        if start is None:
            start = row.stimulus
        if row.checkpoint:
            yield f"{row.name} {start} {row.tick} {sample}\n"
            start = None


def differences(pairs):
    count = 0
    first = ""
    for row, pins in pairs:
        if row.pins != pins:
            if not count:
                diff = " ".join(
                    f"{key}={actual}/{expected}"
                    for key, actual, expected in zip(
                        SIGNALS, row.pins.split(), pins.split(), strict=True
                    )
                    if actual != expected
                )
                first = f" first@{row.tick} {diff}"
            count += 1
    return count, first


def compare(rows, pins):
    edges = points = failed = 0
    for name, group in groupby(zip(rows, pins, strict=True), lambda pair: pair[0].name):
        pairs = list(group)
        settled = [pair for pair in pairs if pair[0].checkpoint]
        raw, first = differences(pairs)
        wrong, detail = differences(settled)
        print(
            f"{name}: edges {raw}/{len(pairs)}{first}, checkpoints {wrong}/{len(settled)}{detail}"
        )
        edges += raw
        points += len(settled)
        failed += wrong
    print(
        f"Differences: {edges}/{len(rows)} edges, {failed}/{points} checkpoints (Rumiga/RTL)"
    )
    return edges, failed


def repeat(work, command, filename):
    output = subprocess.check_output(command, cwd=work, timeout=120)
    (work / filename).write_bytes(output)
    if output != subprocess.check_output(command, cwd=work, timeout=120):
        raise ValueError(f"non-repeatable {filename}")
    return output


def check_reset(work, rows, pins):
    # A reset must flush the preceding case even when its final state changes.
    groups = [
        list(group)
        for _, group in groupby(zip(rows, pins, strict=True), lambda pair: pair[0].name)
    ]
    reverse = [pair for group in reversed(groups) for pair in group]
    vectors = "".join(f"{r.stimulus}\n" for r, _ in reverse).encode("ascii")
    expected = "".join(f"{r.tick} {sample}\n" for r, sample in reverse).encode("ascii")
    with tempfile.TemporaryDirectory(dir=work) as folder:
        (Path(folder) / "vectors.txt").write_bytes(vectors)
        actual = subprocess.check_output(
            ["vvp", str(work / "sim")], cwd=folder, timeout=120
        )
    if actual != expected:
        raise ValueError("RTL output depends on case order")


def run(work, args):
    print(f"Minimig {REV}")
    stage(work, args.source or TARGET / REV, args.fetch)
    for tool in ("iverilog", "vvp"):
        version = subprocess.check_output(
            [tool, "-V"], stderr=subprocess.STDOUT, timeout=10
        )
        print(version.decode().splitlines()[0])
    cargo = [
        "cargo",
        "run",
        "--manifest-path",
        str(ROOT / "Cargo.toml"),
        "--locked",
        "--quiet",
        "--offline",
        "--example",
        "rtl",
    ]
    rows = candidate(repeat(work, cargo, "rumiga.txt").decode("ascii"))
    vectors = "".join(f"{r.stimulus}\n" for r in rows).encode("ascii")
    (work / "vectors.txt").write_bytes(vectors)
    subprocess.run(
        [
            "iverilog",
            "-g2012",
            "-s",
            "bench",
            "-o",
            "sim",
            str(CASES / "bench.sv"),
            *SOURCES,
        ],
        cwd=work,
        check=True,
        timeout=30,
    )
    raw = repeat(work, ["vvp", "sim"], "minimig.txt")
    pins = reference(rows, raw.decode("ascii"))
    check_reset(work, rows, pins)
    frozen = "".join(checkpoints(rows, pins))
    (work / "checkpoints.txt").write_text(frozen)
    edges, failed = compare(rows, pins)
    verify("vectors", vectors, VECTORS)
    verify("RTL capture", raw, CAPTURE)
    if frozen != (CASES / "checkpoints.txt").read_text():
        raise ValueError("live RTL differs from the frozen checkpoint fixture")
    return int(bool(failed if args.checkpoints_only else edges))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group()
    source.add_argument(
        "--source", type=Path, help="directory with the three pinned Verilog files"
    )
    source.add_argument(
        "--fetch", action="store_true", help="download and cache verified RTL"
    )
    parser.add_argument(
        "--keep", action="store_true", help="retain the run under target/rtl"
    )
    parser.add_argument(
        "--checkpoints-only",
        action="store_true",
        help="report all differences, gate only on fixed command boundaries",
    )
    args = parser.parse_args()
    TARGET.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(dir=TARGET))
    try:
        return run(work, args)
    finally:
        if args.keep:
            print(f"Run directory: {work}")
        else:
            shutil.rmtree(work)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        print(f"RTL comparison failed: {error}", file=sys.stderr)
        sys.exit(2)
