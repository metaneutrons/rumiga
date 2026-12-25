# SPDX-License-Identifier: GPL-3.0-only
"""Compare Paula's converter levels between UAE and Rumiga.

Without --game or --workbench a ROM writes random values to random audio
registers. That needs vasmm68k_mot but no private media.
"""
from array import array
import argparse
from collections import Counter
from dataclasses import replace
from pathlib import Path
import shutil
import subprocess  # nosec B404
import sys
import tempfile

from build_reference import HERE, OUT, verify_build
from run import A500, A1200, capture
from record import ROOT, Replay, profile, record, trace_env

SEEDS = (0x1234, 0x4321, 0xBEEF)
FIELDS = 300
LEVELS = {"sample": 0xff, "AUDxVOL": 0xff00, "volume in effect": 0xff0000}


def assemble(seed, attach, rom):
    defines = {"ROM": 0x1000000 - A500.rom_size, "SIZE": A500.rom_size,
               "SEED": seed, "ATTACH": attach}
    # Constant arguments and a private output path, no shell.
    # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit
    subprocess.run(["vasmm68k_mot", "-quiet", "-Fbin", "-m68000",  # nosec B603 B607
                    *(f"-D{key}={value}" for key, value in defines.items()),
                    "-o", rom, HERE.parent / "uae/audio.s"], check=True)


def candidate(machine, disk, replay, path):
    env = trace_env(replay, disk)
    env["RUMIGA_AUDIO"] = str(path)
    # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit
    subprocess.run(["cargo", "run", "--release", "--locked", "-p",  # nosec B603 B607
                    "rumiga-desktop", "--no-default-features", "--example", "uae_trace",
                    "--", *(["--a1200"] if machine.cpu == A1200.cpu else []), machine.rom,
                    *([disk] if disk else [])],
                   cwd=ROOT, env=env, stdout=subprocess.DEVNULL, check=True)


def edges(path, channel, mask):
    """Clock and value whenever the masked level of a channel changes."""
    rows = array("I")
    with path.open("rb") as stream:
        rows.frombytes(stream.read())
    result, last = [], 0
    for clock, level in zip(rows[::2], rows[1::2]):
        value = level >> 8 & mask
        if level & 0xff == channel and value != last:
            result.append((clock, value))
            last = value
    return result


def matching(reference, actual):
    """Length of the common prefix and how far apart its clocks are."""
    same = next((i for i, (a, b) in enumerate(zip(reference, actual)) if a[1] != b[1]),
                min(len(reference), len(actual)))
    return same, Counter(b[0] - a[0] for a, b in zip(reference[:same], actual))


def report(label, reference, actual, names, channels=range(4)):
    equal = True
    print(label, flush=True)
    total = 0
    for name in names:
        for channel in channels:
            a, b = (edges(path, channel, LEVELS[name]) for path in (reference, actual))
            same, offsets = matching(a, b)
            total += len(a)
            passed = same == len(a) == len(b)
            equal &= passed
            print(f"  channel {channel} {name}: {same:,} of {len(a):,} changes equal, "
                  f"clock offsets {dict(offsets.most_common(3))}")
    if not total:
        raise ValueError("The reference made no sound")
    return equal


def random_programs(temp):
    verify_build()
    disk = temp / "blank.adf"
    disk.write_bytes(bytes(901120))
    replay = Replay(None, FIELDS, "")
    results = []
    for seed in SEEDS:
        # Period attachment is left out here. FS-UAE repeats the interrupt of
        # the last word at the end of that word, WinUAE 07491870 does not.
        for attach in (0x0f, 0xff):
            rom, actual, reference = (temp / name for name in ("rom", "actual", "reference"))
            assemble(seed, attach, rom)
            machine = replace(A500, rom=rom)
            candidate(machine, None, replay, actual)
            record(temp / "fsuae", machine, None, replay, audio=reference)
            equal = report(f"FS-UAE, seed {seed:04X}, ADKCON {attach:02X}",
                           reference, actual, ("sample", "AUDxVOL"))
            if attach == 0x0f:
                results.append(equal)
        # WinUAE delays audio DMA differently, so only registers that no
        # DMA transfer touches stay comparable: those of channel 0.
        candidate(machine, disk, replay, actual)
        capture(temp, temp, machine, disk, replay, False, audio=reference)
        results.append(report(f"WinUAE, seed {seed:04X}", reference, actual,
                              ("AUDxVOL", "volume in effect"), (0,)))
    return all(results)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail on any difference")
    media = len(sys.argv) > 1 and sys.argv[1:] != ["--check"]
    args, _ = profile(parser) if media else (parser.parse_args(), None)
    try:
        output = OUT / "paula"
        output.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=output) as temp:
            temp = Path(temp)
            if media:
                reference, actual = temp / "reference", temp / "actual"
                record(temp / "fsuae", args.machine, args.disk, args.replay, audio=reference)
                candidate(args.machine, args.disk, args.replay, actual)
                equal = report("FS-UAE", reference, actual, ("sample", "AUDxVOL"))
            else:
                if shutil.which("vasmm68k_mot") is None:
                    raise ValueError("Install vasmm68k_mot first")
                equal = random_programs(temp)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    sys.exit(args.check and not equal)


if __name__ == "__main__":
    main()
