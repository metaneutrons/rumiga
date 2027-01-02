"""Transport for the Rust evaluator. Reference builds and captures stay external."""

import functools
import itertools
import json
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]


@functools.cache
def binary():
    # Cargo knows the target directory, profile and platform-specific suffix.
    build = subprocess.check_output(
        [
            "cargo",
            "build",
            "--locked",
            "--example",
            "uae",
            "--message-format=json-render-diagnostics",
        ],
        cwd=ROOT,
        text=True,
    )
    for line in build.splitlines():
        item = json.loads(line)
        if item.get("target", {}).get("name") == "uae" and item.get("executable"):
            return item["executable"]
    raise RuntimeError("Cargo did not produce the UAE evaluator")


def call(op, **payload):
    evaluator = binary()
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as folder:
        work = Path(folder)
        files = itertools.count()

        def encode(value):
            if isinstance(value, Path):
                return str(value.resolve())
            if isinstance(value, (bytes, bytearray, memoryview)):
                path = work / f"input-{next(files)}"
                path.write_bytes(value)
                return {"file": str(path)}
            raise TypeError(type(value).__name__)

        request = json.dumps(dict(payload, op=op), default=encode)
        result = subprocess.run(
            [evaluator], input=request, capture_output=True, text=True, encoding="utf-8"
        )
        log, _, answer = result.stdout.rstrip("\n").rpartition("\n")
        if result.returncode:
            if result.stdout:
                print(result.stdout, end="")
            raise ValueError(
                result.stderr.strip() or f"{op} failed ({result.returncode})"
            )
        if log:
            print(log, flush=True)
        return json.loads(answer)


def repeat(first, second, reason):
    call("control.repeat", first=first, second=second, reason=reason)


def source(lines):
    """Pass capture paths through unchanged, allowing inline synthetic samples."""
    return lines if isinstance(lines, Path) else list(lines)
