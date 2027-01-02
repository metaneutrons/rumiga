# SPDX-License-Identifier: GPL-3.0-only
"""Capture one cold WinUAE Unix reference run for the conformance harness."""
from dataclasses import dataclass, field
import shutil
import subprocess  # nosec B404
import sys

from build_reference import BINARY, HERE, OUT, REVISION, verify_build  # noqa: F401

sys.path.insert(0, str(HERE.parent / "fsuae"))
import record  # noqa: E402, F401
from record import A500, A1200, check_pixels, check_trace, trace_env  # noqa: E402, F401

@dataclass(frozen=True)
class Extra:
    """Settings and environment that a run adds to the common configuration."""
    settings: tuple[str, ...] = ()
    env: dict[str, str] = field(default_factory=dict)
    synchronous_denise: bool = False


def settings(machine, run):
    # main.cpp xorshift32(34952) & 0x7fff == 0. No random hardboot wait
    # in newcpu.cpp and no changes to WinUAE's reset or cycle accounting.
    # FS-UAE and Rumiga clear RAM at power-on. WinUAE's default fill pattern
    # would send Kickstart down another path when it reads address 4.
    return ("use_gui=no", "rndseed=34952", "memory_pattern=false", "sound_output=interrupts",
            "gfx_center_horizontal=none", "gfx_center_vertical=none", "gfx_overscanmode=broadcast",
            "gfx_linemode=double", "gfx_resolution=hires", "gfx_framerate=1",
            f"kickstart_rom_file={machine.rom}", f"floppy0={run / 'boot.adf'}",
            "nr_floppies=1", "floppy1type=-1", "floppy2type=-1", "floppy3type=-1",
            "floppy0wp=true", "floppy_speed=100", "ntsc=false",
            f"chipset={machine.chipset}", f"chipset_compatible={machine.model.split('/')[0]}",
            f"chipmem_size={machine.chip_kib // 512}", "bogomem_size=0", "fastmem_size=0",
            f"cpu_model={machine.cpu}", "cpu_24bit_addressing=true", "cachesize=0",
            "cpu_speed=real", "cpu_cycle_exact=true", "cpu_memory_cycle_exact=true",
            "blitter_cycle_exact=true")


def capture(run, output, machine, disk, replay, pixels, extra=Extra(), audio=None):
    shutil.copyfile(disk, run / "boot.adf")
    env = {**trace_env(replay, disk, run), **extra.env}
    env.update(HOME=str(run), XDG_CONFIG_HOME=str(run), XDG_DATA_HOME=str(run),
               SDL_VIDEO_DRIVER="dummy", SDL_AUDIO_DRIVER="dummy", SDL_RENDER_DRIVER="software",
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", RUMIGA_MODEL=machine.model.split("/")[0])
    if pixels:
        env["RUMIGA_PIXELS"] = "1"
    if audio:
        env["RUMIGA_AUDIO"] = str(audio)
    trace = run / ("winuae-rgb565.bin" if pixels else "winuae-full.bin")
    env["RUMIGA_TRACE"] = str(trace)
    options = (*settings(machine, run), *extra.settings)
    flags = ("-nomt",) if extra.synchronous_denise else ()
    log = output / "winuae.log"
    with log.open("wb") as stream:
        try:
            # BINARY is the verified local build. No shell, options come from settings().
            # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit, python.lang.security.audit.dangerous-subprocess-use-tainted-env-args.dangerous-subprocess-use-tainted-env-args
            subprocess.run([BINARY, *flags, *(arg for option in options  # nosec B603
                                      for arg in ("-s", option))],
                           cwd=run, env=env, stdin=subprocess.DEVNULL, stdout=stream,
                           stderr=subprocess.STDOUT, check=True, timeout=60 + replay.fields)
        except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
            raise ValueError(f"WinUAE failed, see {log}") from error
    if audio:
        return audio
    if not trace.is_file():
        raise ValueError(f"No WinUAE trace, see {log}")
    (check_pixels if pixels else check_trace)(trace, replay.fields, "WinUAE")
    return trace
