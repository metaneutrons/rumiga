# SPDX-License-Identifier: GPL-3.0-only
"""Boot an A1200 from a hard disk image in WinUAE and Rumiga.

IDE timing differs, so this compares the final screen and the written sectors.
Both emulators only receive copies of the image."""
import argparse
import csv
from dataclasses import replace
from pathlib import Path
import shutil
import subprocess  # nosec B404
import tempfile

from build_reference import OUT, REVISION, verify_build
from run import capture
from compare import run_candidate
from record import A1200, ADF_SIZE, Replay, trace_env

SECTOR = 512
CHUNK = SECTOR * 8192


def changed_sectors(before, after):
    if before.stat().st_size != after.stat().st_size:
        raise ValueError(f"{after.name} changed its size")
    changed = {}
    with before.open("rb") as old, after.open("rb") as new:
        base = 0
        while expected := old.read(CHUNK):
            actual = new.read(CHUNK)
            if expected != actual:
                for start in range(0, len(expected), SECTOR):
                    sector = actual[start:start + SECTOR]
                    if expected[start:start + SECTOR] != sector:
                        changed[base + start // SECTOR] = sector
            base += CHUNK // SECTOR
    return changed


def last_difference(path, fields):
    with path.open(newline="") as stream:
        rows = list(csv.DictReader(stream))
    if len(rows) != fields:
        raise ValueError(f"Incomplete pixel comparison ({len(rows)}/{fields} fields)")
    return int(rows[-1]["differing_pixels"])


def run_comparison(hdf, rom, fields, check):
    verify_build()
    machine = replace(A1200, rom=rom)
    replay = Replay(None, fields, "")
    output = OUT / "hdf"
    output.mkdir(parents=True, exist_ok=True)
    print(f"WinUAE {REVISION} / Rumiga, A1200 PAL, {rom.name}, {hdf.name}, {fields} fields",
          flush=True)
    with tempfile.TemporaryDirectory(dir=output) as temp:
        run = Path(temp)
        # The probe expects a disk in DF0 at the first field. Eject it there.
        blank = run / "blank.adf"
        blank.write_bytes(bytes(ADF_SIZE))
        eject = {"RUMIGA_DF0_AT_1": ""}
        reference_disk, candidate_disk = run / "winuae.hdf", run / "rumiga.hdf"
        shutil.copyfile(hdf, reference_disk)
        reference = capture(run, output, machine, blank, replay, True, env_extra=eject, extra=(
            f"hardfile2=rw,:{reference_disk},0,0,0,{SECTOR},0,,ide0_mainboard,0",))
        candidate = output / "pixel-differences.csv"
        env = {**trace_env(replay), **eject, "RUMIGA_HDF": str(hdf),
               "RUMIGA_HDF_RESULT": str(candidate_disk)}
        run_candidate(candidate, machine, blank, env, reference)
        written = [changed_sectors(hdf, disk) for disk in (reference_disk, candidate_disk)]
    pixels = last_difference(candidate, fields)
    differing = [n for n in written[0].keys() & written[1].keys() if written[0][n] != written[1][n]]
    print(f"Final screen: {pixels:,} differing pixels")
    print(f"Written sectors: WinUAE {sorted(written[0])}, Rumiga {sorted(written[1])}, "
          f"different contents in {sorted(differing)}")
    if check and (pixels or written[0].keys() != written[1].keys()):
        raise SystemExit("The boots differ")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hdf", type=Path, required=True)
    parser.add_argument("--rom", type=Path, default=A1200.rom)
    parser.add_argument("--fields", type=int, default=1200)
    parser.add_argument("--check", action="store_true", help="fail on differences")
    args = parser.parse_args()
    try:
        run_comparison(args.hdf.resolve(strict=True), args.rom.resolve(strict=True),
                       args.fields, args.check)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
