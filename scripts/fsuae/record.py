# SPDX-License-Identifier: GPL-3.0-only
"""Record a clean, offline A500 PAL boot with the instrumented FS-UAE."""
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from build import HERE, OUT, VERSION

ROOT = HERE.parents[1]
ROM = Path(os.environ.get("RUMIGA_A500_KICK13_ROM", ROOT / "assets/kick.a500.34.005.rom")).resolve()
REFERENCE = OUT / "fsuae-full.bin"
ROW = struct.Struct("<29I")
FRAMES = 1200


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def record():
    if not ROM.is_file() or ROM.stat().st_size != 262144:
        raise ValueError(f"Expected a private 256 KiB Kickstart 1.3 ROM at {ROM}")
    executable = OUT / f"fs-uae-{VERSION}" / "fs-uae"
    with tempfile.TemporaryDirectory(dir=OUT) as directory:
        run = Path(directory)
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
        trace = run / "reference.bin"
        env = dict(os.environ, HOME=directory, RUMIGA_TRACE=str(trace))
        subprocess.run([executable, config], cwd=run, env=env, check=True, timeout=120)
        settings = (run / "logs/debug.uae").read_text().splitlines()
        for option in ("chipmem_size=1", "bogomem_size=0", "fastmem_size=0",
                       "ntsc=false", "chipset=ocs", "cpu_model=68000",
                       "cpu_cycle_exact=true", "blitter_cycle_exact=true",
                       "nr_floppies=1", "floppy0=", f"kickstart_rom_file={ROM}"):
            if option not in settings:
                raise ValueError(f"Reference did not apply {option}")
        if trace.stat().st_size < ROW.size:
            raise ValueError("Empty FS-UAE trace")
        with trace.open("rb") as stream:
            stream.seek(-ROW.size, os.SEEK_END)
            frame, count = ROW.unpack(stream.read(ROW.size))[:2]
        if frame != FRAMES or not count or trace.stat().st_size != (count + FRAMES) * ROW.size:
            raise ValueError("Incomplete FS-UAE trace")
        (OUT / "debug.uae").write_text("\n".join(settings) + "\n")
        trace.replace(REFERENCE)
        (OUT / "rom.sha256").write_text(digest(ROM) + "\n")
        print(f"FS-UAE {VERSION} trace SHA-256 {digest(REFERENCE)}")


if __name__ == "__main__":
    record()
