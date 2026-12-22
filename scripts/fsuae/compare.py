# SPDX-License-Identifier: GPL-3.0-only
"""Compare A500 PAL dispatches and frame boundaries from two isolated runs."""
import argparse
import subprocess
from itertools import zip_longest

from record import (ADF, MOUSE_INPUT, ROM, ROOT, ROW, digest, field_count,
                    profile, trace_env)

REFERENCE_SHA256 = "f23001269799a9bf2d424e8e13c2d7d0b4fdc844c2fee2c930c19f2911e308fe"
WORKBENCH_SHA256 = "7055bfa4599c571daeb4c268891f5396f32bf386c697bc2a1827b1d8aa2403f1"
INTERACTIVE_SHA256 = "1855ed38de55ecb972a14d20848ad42390b586ea4dd92f536a5163f30b2d21e9"
MISSING = 0xffffffff
# FS-UAE caches BBUSY and BZERO on DMACONR reads. All other bits must agree.
CACHED_BLITTER = 0x6000
FIELDS = ("frame", "dispatches", "PC", "opcode", "SR", "clocks", "VPOS",
          "INTENA", "INTREQ", "DMACON", "COP1LC", "COP2LC", "Copper PC",
          *(f"D{i}" for i in range(8)), *(f"A{i}" for i in range(8)))


def dispatches(path, frames, expected_fields):
    if path.stat().st_size % ROW.size:
        raise ValueError(f"{path}: incorrect trace size")
    count = 0
    with path.open("rb") as stream:
        while block := stream.read(ROW.size * 4096):
            for row in ROW.iter_unpack(block):
                if row[1] != count:
                    raise ValueError(f"{path}: nonconsecutive trace, wrong dispatch count at {count}")
                if row[0]:
                    if row[0] != len(frames) + 1:
                        raise ValueError(f"{path}: nonconsecutive frame")
                    frames.append(row)
                else:
                    count += 1
                    yield row
    if not count or len(frames) != expected_fields or frames[-1][1] != count:
        raise ValueError(f"{path}: incomplete trace")


def periods(frames, origin):
    for row in frames:
        yield row[5] - origin
        origin = row[5]


def compare_timing(frames_a, frames_b, origin_a, origin_b, check_fields):
    fields = len(frames_a)
    durations = zip(periods(frames_a, origin_a), periods(frames_b, origin_b), strict=True)
    matches = sum(a == b for a, b in durations)
    drift = (frames_b[-1][5] - origin_b) - (frames_a[-1][5] - origin_a)
    print(f"Matching field lengths: {matches}/{fields}. Final Rumiga drift: {drift:+} CPU clocks.")
    if check_fields and (matches != fields or drift):
        raise SystemExit(f"field timing differs: {matches}/{fields} matching lengths, drift {drift:+}")


def compare_samples(frames_a, frames_b, origin_a, origin_b, check_fields):
    fields = len(frames_a)
    print("Frame samples: first difference, matching count, final FS-UAE / Rumiga")
    for k in (1, 5, 7, 8, 9, 10, 11, 12):
        offset_a, offset_b = (origin_a, origin_b) if k == 5 else (0, 0)
        mismatches = [a[0] for a, b in zip(frames_a, frames_b, strict=True)
                      if a[k] - offset_a != b[k] - offset_b]
        label = "relative clocks" if k == 5 else FIELDS[k]
        print(f"  {label:<16} {next(iter(mismatches), '-'):>4} "
              f"{fields - len(mismatches):>4}/{fields}  "
              f"{frames_a[-1][k] - offset_a:08x} / {frames_b[-1][k] - offset_b:08x}")
        if check_fields and k not in (5, 9) and mismatches:
            metric = "dispatch count" if label == "dispatches" else label
            raise SystemExit(f"{metric} differs at field {mismatches[0]}")


def compare_dma(frames_a, frames_b, check_fields):
    fields = len(frames_a)
    # FS-UAE custom.cpp DMACONR caches the last blitter status in dmacon.
    # Preserve the raw comparison above and isolate the writable bits here.
    dma = FIELDS.index("DMACON")
    controls = [a[0] for a, b in zip(frames_a, frames_b, strict=True)
                if (a[dma] ^ b[dma]) & ~CACHED_BLITTER]
    print(f"Matching DMA control bits: {fields - len(controls)}/{fields}. "
          f"First differing field: {next(iter(controls), '-')}.")
    if check_fields and controls:
        raise SystemExit(f"DMA control differs at field {controls[0]}")


def compare_dispatch(i, a, b, origin_a, origin_b, first):
    if a[5] - origin_a != b[5] - origin_b:
        first.setdefault("relative clocks", (i, a[5] - origin_a, b[5] - origin_b))
    if a[9] != b[9]:
        first.setdefault("DMACON", (i, a[9], b[9]))
        if (a[9] ^ b[9]) & ~CACHED_BLITTER:
            first.setdefault("DMA control", (i, a[9] & ~CACHED_BLITTER, b[9] & ~CACHED_BLITTER))
    if a[2:5] != b[2:5] or a[6:9] != b[6:9] or a[10:] != b[10:]:
        for k in range(2, len(a)):
            if k not in (5, 9) and a[k] != b[k]:
                first.setdefault(FIELDS[k], (i, a[k], b[k]))


def check_execution(first):
    # Only the cached blitter flags have no counterpart in the
    # control latch. Every CPU sample, including reset, must match.
    failures = [(row[0], key) for key, row in first.items() if key != "DMACON"]
    if failures:
        index, key = min(failures)
        raise SystemExit(f"{key} differs at dispatch {index}")


def compare(reference, candidate, *, fields, check_fields=False):
    frames_a, frames_b = [], []
    left, right = dispatches(reference, frames_a, fields), dispatches(candidate, frames_b, fields)
    first = {}
    matched = 0
    unknown = 0
    for i, (a, b) in enumerate(zip_longest(left, right)):
        if a is None or b is None or "PC" in first:
            continue  # Still consume the field samples from both captures.
        if not i:
            origin_a, origin_b = a[5], b[5]
        if b[3] == MISSING:
            unknown += 1
        compare_dispatch(i, a, b, origin_a, origin_b, first)
        if "PC" not in first:
            matched += 1
    print(f"Matching PCs: {matched:,}. Unavailable opcodes: {unknown}.")
    print("First differences by dispatch (zero-based), FS-UAE / Rumiga")
    for field, (index, x, y) in first.items():
        print(f"  {field:<24} {index:>9}  {x:08x} / {y:08x}")
    compare_timing(frames_a, frames_b, origin_a, origin_b, check_fields)
    compare_samples(frames_a, frames_b, origin_a, origin_b, check_fields)
    compare_dma(frames_a, frames_b, check_fields)
    if check_fields:
        check_execution(first)
        print(f"Execution matched at all {matched:,} dispatches across {fields:,} fields.")
    return first


def reference_profile(args):
    if args.interactive:
        return " --interactive", INTERACTIVE_SHA256
    if args.workbench:
        return " --workbench", WORKBENCH_SHA256
    return "", REFERENCE_SHA256


def check_reference(parser, args, output):
    flag, expected = reference_profile(args)
    reference = output / "fsuae-full.bin"
    if not reference.is_file():
        parser.error(f"run scripts/fsuae/record.py{flag} first")
    if args.workbench and digest(ADF) != (output / "adf.sha256").read_text().strip():
        parser.error("different disk images, record a matching reference")
    if args.interactive and digest(MOUSE_INPUT) != (output / "input.sha256").read_text().strip():
        parser.error("different mouse input, record a matching reference")
    if args.check and digest(reference) != expected:
        parser.error("reference differs from the pinned KS 1.3 run, omit --check for diagnosis")
    if digest(ROM) != (output / "rom.sha256").read_text().strip():
        parser.error("different ROMs, record a matching reference")
    return reference


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="require exact KS 1.3 execution and field timing")
    args, output = profile(parser)
    reference = check_reference(parser, args, output)
    candidate = output / "rumiga-full.bin"
    with candidate.open("wb") as stream:
        subprocess.run(["cargo", "run", "--release", "--locked", "-p", "rumiga-desktop",
                        "--no-default-features", "--example", "uae_trace", "--", ROM,
                        *([ADF] if args.workbench else [])],
                       cwd=ROOT, stdout=stream, check=True, env=trace_env(args.interactive))
    compare(reference, candidate, check_fields=args.check,
            fields=field_count(args.interactive))


if __name__ == "__main__":
    main()
