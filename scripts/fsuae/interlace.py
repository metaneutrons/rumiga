# SPDX-License-Identifier: GPL-3.0-only
"""Compare interlaced fields and raster switches between FS-UAE and Rumiga.

Needs vasmm68k_mot and both FS-UAE builds, no private media."""
import argparse
from dataclasses import replace
from pathlib import Path
import shutil
import subprocess  # nosec B404
import sys
import tempfile

from compare import compare, pixel_summary, run_candidate
from record import A500, A1200, OUT, ROOT, Replay, record, reference_name, trace_env

FIELDS = 100
SOURCE = ROOT / "scripts/fsuae/interlace.s"
PROFILES = {
    "a500-pal": (A500, False),
    "a500-ntsc": (replace(A500, ntsc=True), False),
    "a1200-pal": (A1200, False),
    "a1200-ntsc": (replace(A1200, ntsc=True), False),
    "a1200-pal-switch": (A1200, True),
    "a1200-ntsc-switch": (replace(A1200, ntsc=True), True),
}


def assemble(machine, switch, rom):
    defines = {"ROM": 0x1000000 - machine.rom_size, "SIZE": machine.rom_size,
               "AGA": int(machine.model == A1200.model), "SWITCH": int(switch)}
    # Constant arguments and a private output path, no shell.
    # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit
    subprocess.run(["vasmm68k_mot", "-quiet", "-Fbin", "-m68000",  # nosec B603 B607
                    *(f"-D{key}={value}" for key, value in defines.items()),
                    "-o", rom, SOURCE], check=True)


def run(name, *, pixels, check):
    machine, switch = PROFILES[name]
    replay = Replay(None, FIELDS, "")
    print(f"{name}, {'pixels' if pixels else 'execution'}", flush=True)
    output = OUT / "interlace" / name
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as directory:
        rom = Path(directory) / "probe.rom"
        assemble(machine, switch, rom)
        machine = replace(machine, rom=rom)
        record(output, machine, None, replay, pixels=pixels, fetch_control=pixels)
        reference = output / reference_name(pixels)
        candidate = output / ("pixel-differences.csv" if pixels else "rumiga-full.bin")
        run_candidate(candidate, machine, None, trace_env(replay), reference if pixels else None)
    if pixels:
        pixel_summary(candidate, FIELDS, check)
    else:
        compare(reference, candidate, fields=FIELDS, check_fields=check)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profiles", nargs="*", metavar="profile",
                        help=f"default: all of {', '.join(PROFILES)}")
    parser.add_argument("--pixels", action="store_true", help="compare RGB565 output")
    parser.add_argument("--check", action="store_true", help="fail on any difference")
    args = parser.parse_args()
    if unknown := set(args.profiles) - set(PROFILES):
        parser.error(f"Unknown profile {', '.join(sorted(unknown))}")
    try:
        if shutil.which("vasmm68k_mot") is None:
            raise ValueError("Install vasmm68k_mot first")
        for name in args.profiles or PROFILES:
            run(name, pixels=args.pixels, check=args.check)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    sys.exit(main())
