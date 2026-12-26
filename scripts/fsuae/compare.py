# SPDX-License-Identifier: GPL-3.0-only
"""Compare PAL execution or RGB565 output from two isolated runs."""
import argparse
from collections import deque
import csv
import subprocess
from itertools import zip_longest

from record import (A1200, GAMES, PIXEL_HEIGHT, PIXEL_WIDTH, ROOT, ROW,
                    digest, field_count, profile, reference_name, trace_env)

REFERENCE_SHA256 = "fc1402bb3a91372f3c408f1b469892e4965672dd4d2e9df0b5c4bc939ff5d125"
WORKBENCH_SHA256 = "b528233bd289b2e34b599f7ed91de8f45b2f71390eb93da89a154dcb34aae103"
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
    print(f"Matching field lengths: {matches}/{fields}. Final Rumiga drift: {drift:+} base clocks.")
    if check_fields and (matches != fields or drift):
        raise SystemExit(f"field timing differs: {matches}/{fields} matching lengths, drift {drift:+}")


def compare_samples(frames_a, frames_b, origin_a, origin_b, check_fields, reference_label):
    fields = len(frames_a)
    print(f"Frame samples: first difference, matching count, final {reference_label} / Rumiga")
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


def checkpoint_field(path, sequence, fields):
    """Locate a PC sequence independently of the other machine's dispatch count."""
    frames = []
    recent = deque(maxlen=len(sequence))
    for row in dispatches(path, frames, fields):
        recent.append((row[2], len(frames) + 1))
        if row[2] == sequence[-1] and tuple(pc for pc, _ in recent) == sequence:
            return recent[0][1]
    return None


def compare(reference, candidate, *, fields, check_fields=False, checkpoint=None,
            reference_label="FS-UAE"):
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
        if "PC" in first:
            print(f"PC split at field {len(frames_a) + 1} line {a[6]} / "
                  f"field {len(frames_b) + 1} line {b[6]} ({reference_label} / Rumiga).")
        else:
            matched += 1
    print(f"Matching PCs: {matched:,}. Unavailable opcodes: {unknown}.")
    print(f"First differences by dispatch (zero-based), {reference_label} / Rumiga")
    for field, (index, x, y) in first.items():
        print(f"  {field:<24} {index:>9}  {x:08x} / {y:08x}")
    if checkpoint:
        a, b = (checkpoint_field(path, checkpoint, fields) for path in (reference, candidate))
        print(f"PC sequence at ${checkpoint[0]:06X}, first field ({reference_label} / Rumiga): "
              f"{a or 'missing'} / {b or 'missing'}")
        if check_fields and (a is None or b is None):
            raise SystemExit("missing game checkpoint")
    compare_timing(frames_a, frames_b, origin_a, origin_b, check_fields)
    compare_samples(frames_a, frames_b, origin_a, origin_b, check_fields, reference_label)
    compare_dma(frames_a, frames_b, check_fields)
    if check_fields:
        check_execution(first)
        print(f"Execution matched at all {matched:,} dispatches across {fields:,} fields.")
    return first


def reference_profile(args):
    if args.replay:
        game = f" --game {args.game}" if args.game else ""
        flag = f"{game} {args.replay.flag}"
        if args.pixels:
            if args.fetch_control:
                return f"{flag} --pixels --fetch-control", args.replay.fetch_control_sha256
            return f"{flag} --pixels", args.replay.pixel_sha256
        return flag, args.replay.trace_sha256
    if args.game:
        return f" --game {args.game}", GAMES[args.game].trace_sha256
    if args.workbench:
        return " --workbench", WORKBENCH_SHA256
    return "", REFERENCE_SHA256


def check_reference(parser, args, output):
    flag, expected = reference_profile(args)
    reference = output / reference_name(args.pixels)
    if not reference.is_file():
        parser.error(f"run scripts/fsuae/record.py{flag} first")
    if args.disk and digest(args.disk) != (output / "adf.sha256").read_text().strip():
        parser.error("different disk images, record a matching reference")
    if (args.replay and args.replay.path
            and digest(args.replay.path) != (output / "input.sha256").read_text().strip()):
        parser.error("different input recording, record a matching reference")
    if args.check and digest(reference) != expected:
        parser.error("reference differs from the pinned run, omit --check for diagnosis")
    if not args.machine.rom.is_file():
        parser.error(f"Expected a private {args.machine.model} ROM at {args.machine.rom}")
    if digest(args.machine.rom) != (output / "rom.sha256").read_text().strip():
        parser.error("different ROMs, record a matching reference")
    return reference


def report_pixels(label, deltas):
    total = len(deltas) * PIXEL_WIDTH * PIXEL_HEIGHT
    changes = sum(deltas)
    share = "<0.01%" if 0 < changes * 10_000 < total else f"{changes / total:.2%}"
    print(f"{label}. Identical fields: {deltas.count(0):,}/{len(deltas):,}. "
          f"Differing pixels: {changes:,}/{total:,} ({share}).")


def pixel_summary(path, fields, check, first_action=None, reference_label="FS-UAE"):
    deltas = []
    first = None
    with path.open(newline="") as stream:
        for index, row in enumerate(csv.DictReader(stream), 1):
            delta = int(row["differing_pixels"])
            if int(row["field"]) != index or not 0 <= delta <= PIXEL_WIDTH * PIXEL_HEIGHT:
                raise ValueError(f"Invalid pixel result at field {index}")
            if delta and first is None:
                first = row
            deltas.append(delta)
    if not deltas or len(deltas) != fields:
        raise ValueError(f"Incomplete pixel comparison ({len(deltas)}/{fields} fields)")
    if first:
        print(f"First RGB565 difference at field {first['field']}, "
              f"x={first['first_x']}, y={first['first_y']}, VPOS={first['vpos']}. "
              f"{reference_label} {first['reference_rgb565']} / Rumiga {first['rumiga_rgb565']}.")
    report_pixels("Cold boot through end of replay", deltas)
    if first_action is not None:
        report_pixels(f"Level input through end (fields {first_action}–{fields})",
                      deltas[first_action - 1:])
    print(f"Details: {path}")
    if check and first:
        raise SystemExit(f"RGB565 differs in {fields - deltas.count(0):,} fields")


def run_candidate(candidate, machine, disk, env, pixel_reference):
    with candidate.open("wb") as stream:
        subprocess.run(["cargo", "run", "--release", "--locked", "-p", "rumiga-desktop",
                        "--no-default-features", "--example", "uae_trace", "--",
                        *(["--pixels", pixel_reference] if pixel_reference else []),
                        *(["--a1200"] if machine.model == A1200.model else []), machine.rom,
                        *([disk] if disk else [])],
                       cwd=ROOT, stdout=stream, check=True, env=env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true",
                        help="require exact execution or exact pixels in pixel mode")
    args, output = profile(parser)
    try:
        env = trace_env(args.replay, args.disk)
    except ValueError as error:
        parser.error(str(error))
    reference = check_reference(parser, args, output)
    candidate = output / ("pixel-differences.csv" if args.pixels else "rumiga-full.bin")
    run_candidate(candidate, args.machine, args.disk, env, reference if args.pixels else None)
    if args.pixels:
        if args.fetch_control:
            print("FS-UAE fetch control (per-cycle bitplane updates)")
        pixel_summary(candidate, field_count(args.replay), args.check, args.replay.first_level_action)
        return
    checkpoint = GAMES[args.game].checkpoint if args.game else None
    if args.replay and args.replay.checkpoint:
        checkpoint = args.replay.checkpoint
    compare(reference, candidate, check_fields=args.check,
            fields=field_count(args.replay),
            checkpoint=checkpoint)


if __name__ == "__main__":
    main()
