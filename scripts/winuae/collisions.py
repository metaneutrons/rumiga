# SPDX-License-Identifier: GPL-3.0-only
"""Compare CLXDAT reads between WinUAE and Rumiga. Needs vasmm68k_mot, no private media."""
from array import array
import argparse
from dataclasses import replace
from pathlib import Path
import shutil
import subprocess  # nosec B404
import sys
import tempfile

from build_reference import HERE, OUT, verify_build
from run import A500, A1200, Extra, capture
from record import ROOT, Replay, trace_env

FIELDS = 100
READ = 0x3010  # MOVE.W (A0),D0
WORDS = 29


def assemble(machine, writes, rom):
    aga = machine is A1200
    defines = {"ROM": 0x1000000 - machine.rom_size, "SIZE": machine.rom_size,
               "AGA": int(aga), "NPLANES": 8 if aga else 6, "WRITES": int(writes)}
    # Constant arguments and a private output path, no shell.
    # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit
    subprocess.run(["vasmm68k_mot", "-quiet", "-Fbin", "-m68000",  # nosec B603 B607
                    *(f"-D{key}={value}" for key, value in defines.items()),
                    "-o", rom, HERE / "collisions.s"], check=True)


def reads(path):
    """Clock and value of each CLXDAT read. D0 shows it at the next dispatch."""
    trace = array("I")
    with path.open("rb") as stream:
        trace.frombytes(stream.read())
    opcode, clock, d0 = trace[3::WORDS], trace[5::WORDS], trace[13::WORDS]
    return [(clock[i], d0[i + 1] & 0xffff) for i in range(len(opcode) - 1)
            if opcode[i] & 0xffff == READ]


def differences(reference, candidate, offsets):
    """Only reads at the same beam position can be compared."""
    if not reference or len(reference) != len(candidate):
        raise ValueError(f"Expected equal reads, got {len(reference)} and {len(candidate)}")
    shared = [(i, a[1], b[1]) for i, (a, b) in enumerate(zip(reference, candidate))
              if b[0] - a[0] in offsets]
    if not shared:
        raise ValueError("No read at a shared clock")
    return len(shared), [item for item in shared if item[1] != item[2]]


def run(machine, writes):
    name = machine.model.split("/")[0]
    label = f"{name}, CLXCON written by {'CPU and Copper' if writes else 'Copper'}"
    output = OUT / "collisions" / f"{name}-{'cpu' if writes else 'copper'}"
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as temp:
        temp = Path(temp)
        rom, disk = temp / "probe.rom", temp / "blank.adf"
        assemble(machine, writes, rom)
        disk.write_bytes(bytes(901120))
        machine = replace(machine, rom=rom)
        # WinUAE skips superhires sprite samples unless it also draws them.
        extra = Extra(("gfx_resolution=superhires",) if name == "A1200" else ())
        reference = reads(capture(temp, output, machine, disk, Replay(None, FIELDS, ""),
                                  False, extra))
        trace = temp / "rumiga.bin"
        with trace.open("wb") as stream:
            # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit
            subprocess.run(["cargo", "run", "--release", "--locked", "-p",  # nosec B603 B607
                            "rumiga-desktop", "--no-default-features", "--example",
                            "uae_trace", "--", *(["--a1200"] if name == "A1200" else []),
                            rom, disk], cwd=ROOT, stdout=stream, check=True,
                           env=trace_env(Replay(None, FIELDS, "")))
        candidate = reads(trace)
    # Rumiga starts 448 clocks earlier in the field. The 68020 trace rounds down.
    shared, failed = differences(reference, candidate, (447, 448))
    print(f"{label}: {shared:,} of {len(reference):,} reads at the same clock, "
          f"{len(failed)} differ", flush=True)
    for index, expected, actual in failed[:10]:
        print(f"  read {index}: WinUAE {expected:04X}, Rumiga {actual:04X}")
    return not failed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="fail on any difference")
    args = parser.parse_args()
    try:
        if shutil.which("vasmm68k_mot") is None:
            raise ValueError("Install vasmm68k_mot first")
        verify_build()
        results = [run(machine, writes) for machine in (A500, A1200) for writes in (False, True)]
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    sys.exit(args.check and not all(results))


if __name__ == "__main__":
    main()
