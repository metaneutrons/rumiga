# SPDX-License-Identifier: GPL-3.0-only
"""Compare a fresh WinUAE Unix capture with Rumiga, from cold boot."""
import argparse
from dataclasses import dataclass, field, replace
from pathlib import Path
import shutil
import subprocess  # nosec B404
import sys
import tempfile

from build_reference import BINARY, HERE, OUT, REVISION, verify_build

sys.path.insert(0, str(HERE.parent / "fsuae"))
from compare import compare, pixel_summary, run_candidate
from record import (A500, A1200, GAMES, GAME_LEVELS,
                    check_pixels, check_trace, digest, game_disk, trace_env)

ROMS = {
    A500: "ee05862d8102a08436ac4056da7d549db31625c7d47b24dfb7b3c9a5c113ca53",
    A1200: "6d43840d4099a74170ea0f0425b6257c3891ebcaa39c4d1840075a9ab22b5707",
}


@dataclass(frozen=True)
class Extra:
    """Settings and environment that a run adds to the common configuration."""
    settings: tuple[str, ...] = ()
    env: dict[str, str] = field(default_factory=dict)


def prefix(level, fields, run):
    if fields is None or fields == level.fields:
        return level
    if not 1 <= fields <= level.fields:
        raise ValueError(f"Expected 1 to {level.fields} fields")
    header, *events = level.path.read_text().splitlines()
    # Inputs applied at the final boundary would only affect the next field.
    events = [line for line in events if int(line.split()[0]) < fields]
    path = None
    if events:
        path = run / "prefix.input"
        path.write_text("\n".join([header, *events]) + "\n")
    action = level.first_level_action
    return replace(level, fields=fields, path=path,
                   swaps=tuple(pair for pair in level.swaps if pair[0] < fields),
                   first_level_action=action if action <= fields else None,
                   checkpoint=None)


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
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", RUMIGA_CPU=str(machine.cpu))
    if pixels:
        env["RUMIGA_PIXELS"] = "1"
    if audio:
        env["RUMIGA_AUDIO"] = str(audio)
    trace = run / ("winuae-rgb565.bin" if pixels else "winuae-full.bin")
    env["RUMIGA_TRACE"] = str(trace)
    options = (*settings(machine, run), *extra.settings)
    log = output / "winuae.log"
    with log.open("wb") as stream:
        try:
            # BINARY is the verified local build. No shell, options come from settings().
            # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-audit.dangerous-subprocess-use-audit, python.lang.security.audit.dangerous-subprocess-use-tainted-env-args.dangerous-subprocess-use-tainted-env-args
            subprocess.run([BINARY, *(arg for option in options  # nosec B603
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


def game_media(game):
    machine = GAMES[game].machine
    disk = game_disk(game)
    if not machine.rom.is_file() or digest(machine.rom) != ROMS[machine]:
        raise ValueError(f"Expected private {machine.model} ROM {machine.rom} "
                         f"with SHA-256 {ROMS[machine]}")
    return machine, disk


def run_comparison(game, fields, pixels, check):
    level = GAME_LEVELS[game]
    machine, disk = game_media(game)
    verify_build()
    output = OUT / game / ("pixels" if pixels else "cpu")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as temp:
        run = Path(temp)
        replay = prefix(level, fields, run)
        print(f"WinUAE {REVISION} / Rumiga, {machine.model} PAL, {game}, "
              f"{replay.fields} fields", flush=True)
        reference = capture(run, output, machine, disk, replay, pixels)
        candidate = run / ("pixel-differences.csv" if pixels else "rumiga-full.bin")
        run_candidate(candidate, machine, disk, trace_env(replay, disk),
                      reference if pixels else None)
        reference = reference.replace(output / reference.name)
        candidate = candidate.replace(output / candidate.name)
    if pixels:
        pixel_summary(candidate, replay.fields, check, replay.first_level_action, "WinUAE")
    else:
        compare(reference, candidate, fields=replay.fields, check_fields=check,
                checkpoint=replay.checkpoint, reference_label="WinUAE")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--game", choices=GAME_LEVELS, required=True)
    parser.add_argument("--fields", type=int, help="limit the replay to the first N fields")
    parser.add_argument("--pixels", action="store_true", help="compare RGB565 instead of CPU traces")
    parser.add_argument("--check", action="store_true", help="fail on differences")
    args = parser.parse_args()
    try:
        run_comparison(args.game, args.fields, args.pixels, args.check)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
