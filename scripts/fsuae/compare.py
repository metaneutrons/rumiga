# SPDX-License-Identifier: GPL-3.0-only
"""Compare A500 PAL dispatches and frame boundaries from two isolated runs."""
import argparse
import subprocess

from record import DISPATCHES, FRAMES, OUT, REFERENCE, ROM, ROOT, ROW, digest

# Measured prefix for the documented private KS 1.3 fixture. Never passed to the guest.
PREFIXES = {
    "CPU": 1_268_863,
    "PC": 1_283_827,
    "relative clocks": 1_283_535,
    "VPOS": 1_283_576,
    "INTREQ": 1_283_826,
    "Copper PC": 1_281_060,
}
REFERENCE_SHA256 = "e1ba18e0ff0b90b9278edb8951a9548dfa7117ff0380b3a00f4c2103e2b15e3d"
MISSING = 0xffffffff
FIELDS = ("frame", "dispatches", "PC", "opcode", "SR", "clocks", "VPOS",
          "INTENA", "INTREQ", "DMACON", "COP1LC", "COP2LC", "Copper PC",
          *(f"D{i}" for i in range(8)), *(f"A{i}" for i in range(8)))


def dispatches(path, frames):
    if path.stat().st_size != (DISPATCHES + FRAMES) * ROW.size:
        raise ValueError(f"{path}: incorrect trace size")
    count = 0
    with path.open("rb") as stream:
        while block := stream.read(ROW.size * 4096):
            for row in ROW.iter_unpack(block):
                if row[0]:
                    if row[0] != len(frames) + 1:
                        raise ValueError(f"{path}: nonconsecutive frame")
                    frames.append(row)
                else:
                    if row[1] != count:
                        raise ValueError(f"{path}: nonconsecutive CPU trace")
                    count += 1
                    yield row
    if count != DISPATCHES or len(frames) != FRAMES:
        raise ValueError(f"{path}: incomplete trace")


def compare(reference, candidate, *, check_fields=False):
    frames_a, frames_b = [], []
    left, right = dispatches(reference, frames_a), dispatches(candidate, frames_b)
    first = {}
    split = DISPATCHES
    prefix = DISPATCHES
    unknown = 0
    for a, b in zip(left, right, strict=True):
        i = a[1]
        if i > split:
            continue  # Dispatch indices no longer denote the same instruction.
        if not i:
            origin_a, origin_b = a[5], b[5]
        if a[2] != b[2]:
            split = i
        if b[3] == MISSING:
            unknown += 1
        cold_start = i == 0 and b[3] == MISSING
        reset_flags = i < 2 and a[4] == 0x2700 and b[4] == 0x2704
        if (a[2] != b[2] or (a[3] != b[3] and not cold_start) or a[13:] != b[13:]
                or (a[4] != b[4] and not reset_flags)):
            prefix = min(prefix, i)
        if i >= 2 and a[4] != b[4]:
            first.setdefault("SR after initialization", (i, a[4], b[4]))
        if a[5] - origin_a != b[5] - origin_b:
            first.setdefault("relative clocks", (i, a[5] - origin_a, b[5] - origin_b))
        for k in (2, 3, 4, 6, 7, 8, 9, 10, 11, 12):
            if a[k] != b[k] and not (k == 3 and cold_start):
                first.setdefault(FIELDS[k], (i, a[k], b[k]))
        if a[13:] != b[13:]:
            for k in range(13, len(a)):
                if a[k] != b[k]:
                    first.setdefault(FIELDS[k], (i, a[k], b[k]))
    print(f"Matching PCs: {split:,}. CPU prefix: {prefix:,}. Unavailable opcodes: {unknown}.")
    print("First differences by dispatch (zero-based), FS-UAE / Rumiga")
    for field, (index, x, y) in first.items():
        print(f"  {field:<24} {index:>9}  {x:08x} / {y:08x}")
    # Compare field lengths independently of accumulated clock drift.
    def periods(frames, origin):
        for row in frames:
            yield row[5] - origin
            origin = row[5]

    durations = zip(periods(frames_a, origin_a), periods(frames_b, origin_b), strict=True)
    matches = sum(a == b for a, b in durations)
    drift = (frames_b[-1][5] - origin_b) - (frames_a[-1][5] - origin_a)
    print(f"Matching field lengths: {matches}/{FRAMES}. Final Rumiga drift: {drift:+} CPU clocks.")
    print("Frame samples: first difference, matching count, final FS-UAE / Rumiga")
    for k in (1, 5, 7, 8, 9, 10, 11, 12):
        offset_a, offset_b = (origin_a, origin_b) if k == 5 else (0, 0)
        mismatches = [a[0] for a, b in zip(frames_a, frames_b, strict=True)
                      if a[k] - offset_a != b[k] - offset_b]
        label = "relative clocks" if k == 5 else FIELDS[k]
        print(f"  {label:<16} {next(iter(mismatches), '-'):>4} "
              f"{FRAMES - len(mismatches):>4}/{FRAMES}  "
              f"{frames_a[-1][k] - offset_a:08x} / {frames_b[-1][k] - offset_b:08x}")
        if check_fields and label in ("dispatches", "Copper PC") and mismatches:
            metric = "dispatch count" if label == "dispatches" else label
            raise SystemExit(f"{metric} differs at field {mismatches[0]}")
    if check_fields and (matches != FRAMES or drift):
        raise SystemExit(f"field timing differs: {matches}/{FRAMES} matching lengths, drift {drift:+}")
    # FS-UAE custom.cpp DMACONR caches the last blitter status in dmacon.
    # Preserve the raw comparison above and isolate the writable bits here.
    dma = FIELDS.index("DMACON")
    controls = [a[0] for a, b in zip(frames_a, frames_b, strict=True)
                if (a[dma] ^ b[dma]) & 0x07ff]
    print(f"Matching DMA control bits: {FRAMES - len(controls)}/{FRAMES}. "
          f"First differing field: {next(iter(controls), '-')}.")
    # A missing difference only establishes agreement up to the PC split.
    prefixes = {field: first.get(field, (split,))[0] for field in PREFIXES}
    prefixes["CPU"] = prefix
    return prefixes


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="check KS 1.3 prefixes, field timing, dispatch counts and Copper PC")
    args = parser.parse_args()
    if not REFERENCE.is_file():
        parser.error("run scripts/fsuae/record.py first")
    if args.check and digest(REFERENCE) != REFERENCE_SHA256:
        parser.error("reference differs from the pinned KS 1.3 run, omit --check for diagnosis")
    if digest(ROM) != (OUT / "rom.sha256").read_text().strip():
        parser.error("different ROMs, record a matching reference")
    candidate = OUT / "rumiga.bin"
    with candidate.open("wb") as stream:
        subprocess.run(["cargo", "run", "--release", "--locked", "-p", "rumiga-desktop",
                        "--no-default-features", "--example", "uae_trace", "--", ROM],
                       cwd=ROOT, stdout=stream, check=True)
    prefixes = compare(REFERENCE, candidate, check_fields=args.check)
    if args.check:
        for field, minimum in PREFIXES.items():
            if prefixes[field] < minimum:
                raise SystemExit(f"{field} prefix shorter than {minimum:,} dispatches")


if __name__ == "__main__":
    main()
