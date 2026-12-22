# SPDX-License-Identifier: GPL-3.0-only
"""Record a clean, offline A500 PAL boot with the instrumented FS-UAE."""
import argparse
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from build import HERE, OUT, VERSION

ROOT = HERE.parents[1]
ROM = Path(os.environ.get("RUMIGA_A500_KICK13_ROM", ROOT / "assets/kick.a500.34.005.rom")).resolve()
ADF = Path(os.environ.get("RUMIGA_WORKBENCH13_ADF", ROOT / "assets/workbench13.adf")).resolve()
ADF_SIZE = 80 * 2 * 11 * 512
ROW = struct.Struct("<29I")
FRAMES = 1200
INTERACTIVE_FRAMES = 4000
MOUSE_INPUT = HERE / "workbench13.input"


def field_count(interactive):
    return INTERACTIVE_FRAMES if interactive else FRAMES


def trace_env(interactive):
    env = os.environ.copy()
    env.pop("RUMIGA_MOUSE_INPUT", None)
    if interactive:
        env["RUMIGA_MOUSE_INPUT"] = str(MOUSE_INPUT)
    env["RUMIGA_FIELDS"] = str(field_count(interactive))
    return env


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def profile(parser):
    parser.add_argument("--workbench", action="store_true",
                        help="boot DF0 with RUMIGA_WORKBENCH13_ADF at normal speed")
    parser.add_argument("--interactive", action="store_true",
                        help="boot Workbench 1.3D and double-click its disk icon")
    args = parser.parse_args()
    args.workbench = args.workbench or args.interactive
    if args.workbench and (not ADF.is_file() or ADF.stat().st_size != ADF_SIZE):
        parser.error(f"Expected a private {ADF_SIZE}-byte Workbench 1.3 ADF at {ADF}")
    if args.interactive:
        return args, OUT / "workbench13-mouse"
    return args, OUT / "workbench13" if args.workbench else OUT


def write_config(run, drive):
    config = run / "a500.fs-uae"
    config.write_text(f"""[fs-uae]
amiga_model = A500/512K
chip_memory = 512
slow_memory = 0
fast_memory = 0
kickstart_file = {ROM}
ntsc_mode = 0
accuracy = 1
uae_chipset = ocs
floppy_drive_count = 1
floppy_drive_0 = {drive}
floppy_drive_speed = 100
base_dir = {run}/base
logs_dir = {run}/logs
window_width = 480
window_height = 360
fullscreen = 0
video_sync = off
audio_output = none
warp_mode = 1
automatic_input_grab = 0
input_grab = 0
joystick_port_1 = none
""")
    return config


def reference_binary():
    # Only the local build from the pinned archive may run. Both the
    # program and its working directory are independent of media paths.
    executable = OUT / f"fs-uae-{VERSION}" / "fs-uae"
    if executable.resolve() != executable or not executable.is_file():
        raise ValueError(f"Expected a local FS-UAE {VERSION} build at {executable}")
    return executable


def check_settings(run, output, drive):
    settings = (run / "logs/debug.uae").read_text().splitlines()
    (output / "debug.uae").write_text("\n".join(settings) + "\n")
    mounted = next((s.removeprefix("floppy0=") for s in settings if s.startswith("floppy0=")), None)
    if (mounted is None or bool(mounted) != bool(drive)
            or (run / mounted).resolve() != (run / drive).resolve()):
        raise ValueError(f"Unexpected DF0 image {mounted!r}")
    for option in ("chipmem_size=1", "bogomem_size=0", "fastmem_size=0",
                   "ntsc=false", "chipset=ocs", "cpu_model=68000",
                   "cpu_cycle_exact=true", "blitter_cycle_exact=true",
                   "nr_floppies=1", "floppy_speed=100", f"kickstart_rom_file={ROM}"):
        if option not in settings:
            raise ValueError(f"Reference did not apply {option}")


def check_trace(trace, fields):
    if trace.stat().st_size < ROW.size:
        raise ValueError("Empty FS-UAE trace")
    with trace.open("rb") as stream:
        stream.seek(-ROW.size, os.SEEK_END)
        frame, count = ROW.unpack(stream.read(ROW.size))[:2]
    if frame != fields or not count or trace.stat().st_size != (count + fields) * ROW.size:
        raise ValueError("Incomplete FS-UAE trace")


def record(output, workbench, interactive=False):
    fields = field_count(interactive)
    if not ROM.is_file() or ROM.stat().st_size != 262144:
        raise ValueError(f"Expected a private 256 KiB Kickstart 1.3 ROM at {ROM}")
    executable = reference_binary()
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as directory:
        run = Path(directory)
        drive = "boot.adf" if workbench else ""
        if workbench:
            # Treat the guest filesystem as writable without risking the original.
            (run / drive).write_bytes(ADF.read_bytes())
            identity = digest(run / drive)
        config = write_config(run, drive)
        trace = run / "reference.bin"
        env = dict(trace_env(interactive), HOME=directory, RUMIGA_TRACE=str(trace))
        subprocess.run([executable, config], cwd=run, env=env, check=True, timeout=120)
        check_settings(run, output, drive)
        check_trace(trace, fields)
        reference = output / "fsuae-full.bin"
        if workbench:
            (output / "adf.sha256").write_text(identity + "\n")
        if interactive:
            (output / "input.sha256").write_text(digest(MOUSE_INPUT) + "\n")
        trace.replace(reference)
        (output / "rom.sha256").write_text(digest(ROM) + "\n")
        print(f"FS-UAE {VERSION} trace SHA-256 {digest(reference)}")


if __name__ == "__main__":
    options, destination = profile(argparse.ArgumentParser(description=__doc__))
    record(destination, options.workbench, options.interactive)
