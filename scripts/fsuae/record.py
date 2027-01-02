# SPDX-License-Identifier: GPL-3.0-only
"""Record a clean, offline PAL boot with the instrumented FS-UAE."""
import argparse
from dataclasses import dataclass, replace
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from build import HERE, OUT, PROBES, VERSION, build_root

ROOT = HERE.parents[1]
ROM = Path(os.environ.get("RUMIGA_A500_KICK13_ROM", ROOT / "assets/kick.a500.34.005.rom")).resolve()
ADF = Path(os.environ.get("RUMIGA_WORKBENCH13_ADF", ROOT / "assets/workbench13.adf")).resolve()
ADF_SIZE = 80 * 2 * 11 * 512
ROW = struct.Struct("<29I")
FRAMES = 1200
PIXEL_WIDTH, PIXEL_HEIGHT = 752, 572
PIXEL_FIELD_BYTES = 4 + PIXEL_WIDTH * PIXEL_HEIGHT * 2


@dataclass(frozen=True)
class Replay:
    path: Path | None
    fields: int
    trace_sha256: str
    checkpoint: tuple[int, ...] | None = None
    flag: str = "--interactive"
    pixel_sha256: str | None = None
    fetch_control_sha256: str | None = None
    first_level_action: int | None = None
    swaps: tuple[tuple[int, int], ...] = ()  # field and DF0 disk number, zero ejects


INPUTS = ROOT / "tools/conformance/cases/inputs"
WORKBENCH_REPLAY = Replay(INPUTS / "workbench13.input", 4000,
                          "a3ece3f196015f3783bc8a3e1245538edecadf18e30cfc33a7786e99189081f5",
                          pixel_sha256="920f44851fb69572102a631a275975c470b8b11b6cb2ccf5ea3f9e4e6020ce52")
A600_WORKBENCH = Replay(None, 1241,
                        "179074d16821ae4a7fc6beab87667d811b99eabb23306db32a8323de34be24c6",
                        pixel_sha256="0f282085706875cd157d6f815366aa88ee9f5d50841e71cde17ec9e0a2b24f1e")
TURRICAN_REPLAY = Replay(HERE / "turrican2.input", 2500,
                         "72926ef70016a30a453ad768a35eee7755e54acda4c72281596260e8fe96c57d",
                         (0x20DD4, 0x20DDC, 0x22218, 0x2221E, 0x22222))
TURRICAN_LEVEL = Replay(INPUTS / "turrican2-level.input", 4250,
                        "a7e42790df27734d4dc8dc91b88018c4306f471dbcd892bbb155059de01dde1c",
                        (0x331E, 0x3326, 0x3328, 0x332C, 0x3330),
                        flag="--level", first_level_action=4151,
                        pixel_sha256="c6efdee18619b93381f074cb0917b2618834ba222d3aa8dc6aeecbd5bf1351b9",
                        fetch_control_sha256="11233dd4decf1c6278e7f9d337109937eb358baee5bbf9ee5bd8066783b832e2")
STARDUST_EXTENDED = Replay(None, 2400,
                           "dcd5b3817f2ef6e05b0b1df22860f5c4ffc44b292dbc1542c9df488c2f6528cc",
                           flag="--extended")
STARDUST_LEVEL = Replay(INPUTS / "stardust-level.input", 8100,
                        "2c3510750562901fba8e514a2c5702f25a9afe8a82aff97675c8c1385e5d9e05",
                        (0x435F6, 0x435FE, 0x43600, 0x43608, 0x43C32),
                        flag="--level", first_level_action=7951,
                        pixel_sha256="d6c929d909d4ee28568b9b5db61428676908bc371e1fd8be450ad5366d6813c7",
                        fetch_control_sha256="722df3e0a84cdd3a274f4af70dba5f555a12a5b253377aabb0cfe8854bf69039",
                        swaps=((1300, 0), (1364, 6), (2130, 0),
                               (2192, 1), (5200, 0), (5260, 2)))
GAME_LEVELS = {"turrican2": TURRICAN_LEVEL, "stardust": STARDUST_LEVEL}
STARDUST_DISKS = {
    2: "2e4f1fbca9dd194882870e8cea88be4bb5c4d3ad7d38218acf9ad24287b010c2",
    6: "326de9523dead5065bddfbaee51181582444c9ce6c6cbd6d2c5d4d08eba8da37",
}


@dataclass(frozen=True)
class Machine:
    model: str
    cpu: int
    chipset: str
    chip_kib: int
    rom: Path
    rom_size: int
    slow_kib: int = 0
    ntsc: bool = False


A500 = Machine("A500/512K", 68000, "ocs", 512, ROM, 262144)
A600 = Machine("A600", 68000, "ecs", 1024, Path(os.environ.get(
    "RUMIGA_A600_ROM", ROOT / "assets/kick.a600.40.063.rom")).resolve(), 524288)
A1200 = Machine("A1200", 68020, "aga", 2048, Path(os.environ.get(
    "RUMIGA_A1200_ROM", ROOT / "assets/kick.a1200.40.068.rom")).resolve(), 524288)


@dataclass(frozen=True)
class Game:
    machine: Machine
    disk_env: str
    disk_sha256: str
    trace_sha256: str
    checkpoint: tuple[int, ...]


GAMES = {
    "turrican2": Game(A500, "RUMIGA_TURRICAN2_ADF",
                      "2c0e3e52e1302497ed8d8a082cbe28607f5fedb71601c446d58c44da26e97494",
                      "304af0bd99450afd4780b473dec9551db52d314fd018ef8862408de8b56040a7",
                      (0x407F8, 0x407FC, 0x407FE, 0x40800, 0x40806)),
    "stardust": Game(A1200, "RUMIGA_SUPER_STARDUST_ADF",
                     "e7e9ae05d4084da986794c4b8de7a2443be044a017864ff4f23fed51f8e2aed5",
                     "05711f3ae891b5bd6dd57b87a82ff25cdbf02c15ffff67c2e903f87515cc5c6d",
                     (0x70646, 0x7064A, 0x7064E, 0x70650, 0x70654)),
}


def game_disk(name):
    game = GAMES[name]
    disk = Path(os.environ.get(game.disk_env, ROOT / f"assets/{name}.adf")).resolve()
    if not disk.is_file() or disk.stat().st_size != ADF_SIZE:
        raise ValueError(f"Set {game.disk_env} to a private {ADF_SIZE}-byte first disk ADF")
    if digest(disk) != game.disk_sha256:
        raise ValueError(f"Unexpected {name} disk 1, expected SHA-256 {game.disk_sha256}")
    return disk


def field_count(replay):
    return replay.fields if replay else FRAMES


def swap_images(replay, disk, run):
    if not replay or not replay.swaps:
        return {}
    images = {0: "", 1: "boot.adf" if run else str(disk)}
    for number, expected in STARDUST_DISKS.items():
        if not any(disk_id == number for _, disk_id in replay.swaps):
            continue
        key = f"RUMIGA_SUPER_STARDUST_DISK{number}_ADF"
        name = f"disk{number}.adf"
        source = Path(os.environ.get(key, disk.with_name(name))).resolve()
        if (not source.is_file() or source.stat().st_size != ADF_SIZE
                or digest(source) != expected):
            raise ValueError(f"Set {key} to private Super Stardust disk {number} "
                             f"with SHA-256 {expected}")
        if run:
            (run / name).write_bytes(source.read_bytes())
            images[number] = name
        else:
            images[number] = str(source)
    return {f"RUMIGA_DF0_AT_{field}": images[number] for field, number in replay.swaps}


def trace_env(replay, disk=None, run=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith("RUMIGA_DF0_AT_")}
    env.update(swap_images(replay, disk, run))
    env.pop("RUMIGA_MOUSE_INPUT", None)
    env.pop("RUMIGA_PIXELS", None)
    env.pop("RUMIGA_AUDIO", None)
    if replay and replay.path:
        env["RUMIGA_MOUSE_INPUT"] = str(replay.path)
    env["RUMIGA_FIELDS"] = str(field_count(replay))
    return env


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def profile(parser):
    parser.add_argument("--workbench", action="store_true",
                        help="boot DF0 with RUMIGA_WORKBENCH13_ADF at normal speed")
    inputs = parser.add_mutually_exclusive_group()
    inputs.add_argument("--extended", action="store_true",
                        help="run Super Stardust for 2,400 fields without input")
    inputs.add_argument("--level", action="store_true",
                        help="replay the first level of Turrican II or Super Stardust")
    inputs.add_argument("--interactive", action="store_true",
                        help="double-click the Workbench disk icon or leave the Turrican II intro")
    parser.add_argument("--game", choices=GAMES, help="cold boot the pinned first disk in DF0")
    parser.add_argument("--pixels", action="store_true",
                        help="compare RGB565 output for every field of a --level replay")
    parser.add_argument("--blitter-control", action="store_true",
                        help="use the separate AGA control with delayed BBUSY and IRQ")
    parser.add_argument("--fetch-control", action="store_true",
                        help="use the separate FS-UAE pixel control with per-cycle bitplane updates")
    parser.add_argument("--slow-ram", action="store_true",
                        help="add the A500's 512 KiB expansion at $C00000")
    parser.add_argument("--ntsc", action="store_true", help="run an NTSC machine")
    args = parser.parse_args()
    output = select_profile(parser, args)
    if args.slow_ram:
        if args.machine.model != A500.model:
            parser.error("--slow-ram requires the A500")
        args.machine = replace(args.machine, slow_kib=512)
        output = OUT / "slow-ram" / output.relative_to(OUT)
    if args.ntsc:
        if args.slow_ram:
            parser.error("--ntsc cannot be used with --slow-ram")
        args.machine = replace(args.machine, ntsc=True)
        output = OUT / "ntsc" / output.relative_to(OUT)
    return args, output


def select_profile(parser, args):
    if args.blitter_control and (args.game != "stardust" or not args.level or args.pixels or args.ntsc):
        parser.error("--blitter-control requires PAL --game stardust --level without --pixels")
    if args.fetch_control and not args.pixels:
        parser.error("--fetch-control requires --pixels")
    if args.pixels and not args.level:
        parser.error("--pixels requires --game and --level")
    args.machine = A500
    args.disk = None
    args.replay = None
    if args.extended and args.game != "stardust":
        parser.error("--extended requires --game stardust")
    if args.level and not args.game:
        parser.error("--level requires --game")
    if args.game:
        return select_game(parser, args)
    args.workbench = args.workbench or args.interactive
    if args.workbench and (not ADF.is_file() or ADF.stat().st_size != ADF_SIZE):
        parser.error(f"Expected a private {ADF_SIZE}-byte Workbench 1.3 ADF at {ADF}")
    if args.workbench:
        args.disk = ADF
    if args.interactive:
        args.replay = WORKBENCH_REPLAY
        return OUT / "workbench13-mouse"
    return OUT / "workbench13" if args.workbench else OUT


def select_game(parser, args):
    if args.workbench:
        parser.error("--game cannot be used with Workbench")
    game = GAMES[args.game]
    args.machine = game.machine
    try:
        args.disk = game_disk(args.game)
    except ValueError as error:
        parser.error(str(error))
    destination = OUT / "game-boots" / args.game
    if args.extended:
        args.replay = STARDUST_EXTENDED
        return destination / "extended"
    if args.level:
        args.replay = GAME_LEVELS[args.game]
        level = destination / "level"
        if args.blitter_control:
            return level / "blitter-control"
        if args.fetch_control:
            return level / "pixels-fetch-control"
        return level / "pixels" if args.pixels else level
    if args.interactive:
        if args.game != "turrican2":
            parser.error("No input recording for this game")
        args.replay = TURRICAN_REPLAY
        return destination / "mouse"
    return destination


def write_config(run, drive, machine):
    config = run / "boot.fs-uae"
    config.write_text(f"""[fs-uae]
amiga_model = {machine.model}
chip_memory = {machine.chip_kib}
slow_memory = {machine.slow_kib}
fast_memory = 0
kickstart_file = {machine.rom}
ntsc_mode = {int(machine.ntsc)}
accuracy = 1
uae_chipset = {machine.chipset}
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


def reference_binary(*, fetch_control=False, blitter_control=False):
    # Only the local build from the pinned archive may run. Both the
    # program and its working directory are independent of media paths.
    root = build_root(OUT, fetch_control, blitter_control)
    executable = root / f"fs-uae-{VERSION}" / "fs-uae"
    if executable.resolve() != executable or not executable.is_file():
        raise ValueError(f"Expected a local FS-UAE {VERSION} build at {executable}")
    return executable


def check_settings(run, output, drive, machine):
    settings = (run / "logs/debug.uae").read_text().splitlines()
    (output / "debug.uae").write_text("\n".join(settings) + "\n")
    mounted = next((s.removeprefix("floppy0=") for s in settings if s.startswith("floppy0=")), None)
    if (mounted is None or bool(mounted) != bool(drive)
            or (run / mounted).resolve() != (run / drive).resolve()):
        raise ValueError(f"Unexpected DF0 image {mounted!r}")
    for option in (f"chipmem_size={machine.chip_kib // 512}", f"bogomem_size={machine.slow_kib // 256}", "fastmem_size=0",
                   f"ntsc={str(machine.ntsc).lower()}", f"chipset={machine.chipset}", f"cpu_model={machine.cpu}",
                   "cpu_24bit_addressing=true", "cpu_speed=real",
                   "cpu_cycle_exact=true", "blitter_cycle_exact=true",
                   "nr_floppies=1", "floppy_speed=100", f"kickstart_rom_file={machine.rom}"):
        if option not in settings:
            raise ValueError(f"Reference did not apply {option}")


def check_trace(trace, fields, label="FS-UAE"):
    if trace.stat().st_size < ROW.size:
        raise ValueError(f"Empty {label} trace")
    with trace.open("rb") as stream:
        stream.seek(-ROW.size, os.SEEK_END)
        frame, count = ROW.unpack(stream.read(ROW.size))[:2]
    if frame != fields or not count or trace.stat().st_size != (count + fields) * ROW.size:
        raise ValueError(f"Incomplete {label} trace")


def reference_name(pixels):
    return "fsuae-rgb565.bin" if pixels else "fsuae-full.bin"


def check_pixels(trace, fields, label="FS-UAE"):
    if trace.stat().st_size != fields * PIXEL_FIELD_BYTES:
        raise ValueError(f"Incorrect {label} pixel trace size")
    with trace.open("rb") as stream:
        for index in range(fields):
            stream.seek(index * PIXEL_FIELD_BYTES)
            # Bit 31 marks an interlaced picture.
            if int.from_bytes(stream.read(4), "little") & 0x7fffffff != index + 1:
                raise ValueError(f"Nonconsecutive {label} pixel field {index + 1}")


def record(output, machine, disk, replay=None, *, pixels=False, fetch_control=False,
           blitter_control=False, audio=None):
    fields = field_count(replay)
    if not machine.rom.is_file() or machine.rom.stat().st_size != machine.rom_size:
        raise ValueError(f"Expected a private {machine.rom_size}-byte {machine.model} ROM at {machine.rom}")
    executable = reference_binary(fetch_control=fetch_control, blitter_control=blitter_control)
    for name, probe in PROBES.items():
        installed = executable.parent / "src" / name
        if not installed.is_file() or digest(installed) != digest(probe):
            raise ValueError("Rebuild FS-UAE with the current probe")
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output) as directory:
        run = Path(directory)
        drive = "boot.adf" if disk else ""
        if disk:
            # Treat the guest filesystem as writable without risking the original.
            (run / drive).write_bytes(disk.read_bytes())
            identity = digest(run / drive)
        write_config(run, drive, machine)
        trace = run / "reference.bin"
        env = trace_env(replay, disk, run)
        env.update(HOME=directory, RUMIGA_TRACE=str(trace))
        if pixels:
            env["RUMIGA_PIXELS"] = "1"
        if audio:
            env["RUMIGA_AUDIO"] = str(audio)
        # A full 8,100-field CPU recording writes over 30 GiB.
        timeout = max(120, fields // 10)
        # Only the verified local executable and the generated config are
        # visible under these fixed names in our private temporary directory.
        (run / "fs-uae").symlink_to(executable)
        subprocess.run(["./fs-uae", "boot.fs-uae"], cwd=run, env=env,  # nosec B603
                       check=True, timeout=timeout)
        check_settings(run, output, drive, machine)
        if audio:
            return
        if pixels:
            check_pixels(trace, fields)
        else:
            check_trace(trace, fields)
        reference = output / reference_name(pixels)
        if disk:
            (output / "adf.sha256").write_text(identity + "\n")
        if replay and replay.path:
            (output / "input.sha256").write_text(digest(replay.path) + "\n")
        trace.replace(reference)
        (output / "rom.sha256").write_text(digest(machine.rom) + "\n")
        label = "fetch control" if fetch_control else "reference"
        if blitter_control:
            label = "AGA blitter control"
        print(f"FS-UAE {VERSION} {label} trace SHA-256 {digest(reference)}")


if __name__ == "__main__":
    options, destination = profile(argparse.ArgumentParser(description=__doc__))
    record(destination, options.machine, options.disk, options.replay,
           pixels=options.pixels, fetch_control=options.fetch_control, blitter_control=options.blitter_control)
