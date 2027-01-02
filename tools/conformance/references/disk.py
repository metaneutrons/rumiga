"""DF0 cold CPU and RAM probes. No external input except the eject case."""

import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import dma
import winuae
from uae import call


def programs():
    for line in (HERE.parent / "roms/df0-phase.txt").read_text().splitlines():
        name, *words = line.split()
        yield name, winuae.expand(words)
    setup = "4e71 " * 600 + winuae.words("df0") + " "
    for name, length in (
        ("read", "8006"),
        ("write", "c006"),
        ("unselected", "c006"),
        ("one", "8001"),
        ("zero", "8000"),
        ("abort", "8006"),
        ("arm", "8006"),
    ):
        prog = setup + f"33fc {length} 00df f024 " * (1 if name == "arm" else 2)
        if name == "unselected":
            prog = prog.replace("13fc 0077", "13fc 007f")
        if name == "abort":
            prog += "33fc 4000 00df f024 "
        yield name, prog + "4e71 " * 650 + "3038 1000 3238 100a 4e71"
    yield (
        "latches",
        "4e71 " * 600
        + winuae.words("latches")
        + " "
        + "4e71 " * 2200
        + "33fc 0020 00df f09c "
        + "4e71 " * 33000
        + "4e71",
    )
    for pad in (130, 131):
        yield (
            f"race{pad}",
            setup
            + "33fc 8006 00df f024 " * 2
            + "4e71 " * pad
            + "3038 1000 "
            + "4e71 " * 650
            + "3038 1000 3238 100a 4e71",
        )
    sync = (
        "33fc 4489 00df f07e "
        + "33fc 8006 00df f024 " * 2
        + "4e71 " * 24000
        + "3038 1000 3238 100a 4e71"
    )
    yield "sync", setup.replace("8100", "8500") + sync
    # Change spindle start without changing the interval to DSKLEN.
    yield (
        "syncshift",
        setup.replace("8100", "8500").replace("13fc 0077", "4e71 " * 4 + "13fc 0077")
        + sync,
    )
    # ADKCON now follows the line service that first samples the drive.
    yield "syncwrap", "4e71 " * 32 + setup.replace("8100", "8500") + sync
    # Program FAST before selecting DF0, close to the horizontal boundary.
    early = winuae.words("df0").replace("33fc 8100 00df f09e", "")
    early = early.replace("13fc 0077", "33fc 8500 00df f09e 13fc 0077")
    fast = "4e71 " * 300 + early + " "
    yield "syncfast", fast + sync
    # Clear the idle request to make the actual marker edge observable.
    yield "syncack", fast + sync.replace("f07e ", "f07e 33fc 1000 00df f09c ")
    yield (
        "eject",
        setup
        + "13fc 0076 00bf d100 13fc 0077 00bf d100 1039 00bf e001 "
        + "4e71 " * 38000
        + "1239 00bf e001 4e71",
    )


def observe(name, s):
    def after(key, kind, expr):
        nonlocal s
        if s.count(key) != 1:
            raise ValueError(f"Unknown probe {key}")
        s = s.replace(
            key,
            key
            + '\nif(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu '
            + kind
            + ' %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)('
            + expr
            + "));\n",
        )

    if name == "disk":
        after("int r = ((uaerand() >> 4) & 7) + 1;", "motion", "drv->mfmpos")
        after("static void DISK_start(void)\n{", "start", "floppy[0].mfmpos")
        after("void DSKLEN(uae_u16 v, int hpos)\n{", "len", "v")
        after("static void disk_dmafinished(void)\n{", "end", "dskpt")
    else:
        after("void event_doint_delay_do_ext(uae_u32 v)\n{", "irq", "v & ~intreq")
        after("uaecptr *pt = disk_getpt(true);", "grant", "nr")
        after(winuae.DISK_TRANSFER, "ram", "pt")
    return s


def observer_fs(src):
    # FS-UAE exposes the memory operation, without a separate grant hook.
    for file, key, kind, value in [
        ("disk", "int r = ((uaerand () >> 4) & 7) + 1;", "motion", "drv->mfmpos"),
        ("disk", "static void DISK_start (void)\n{", "start", "floppy[0].mfmpos"),
        ("disk", "void DSKLEN (uae_u16 v, int hpos)\n{", "len", "v"),
        ("custom", "DSKDAT (dat);", "ram", "pt"),
        ("custom", "chipmem_wput_indirect (pt, dat);", "ram", "pt"),
    ]:
        path = src / (file + ".cpp")
        s = path.read_text()
        if s.count(key) != 1:
            raise ValueError(f"Unknown FS-UAE probe {key}")
        code = (
            '\nif (get_cycles() && getenv("RUMIGA_DISK_LOG")) {'
            ' FILE *sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if (!sink) abort();'
            f' fprintf(sink,"DF %llu {kind} %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)({value})); fclose(sink); }}\n'
        )
        path.write_text(s.replace(key, key + code))


def capture(run, tmp, name, prog, binary):
    replay = (
        run.record.Replay(None, 2, "", swaps=((1, 0),))
        if name == "eject"
        else run.record.Replay(None, 2 if name == "latches" else 1, "")
    )
    return dma.capture(run, tmp, prog, binary, drive=True, replay=replay)


def _candidate_output(*args):
    return subprocess.check_output(
        ["cargo", "run", "--locked", "--quiet", "--example", "df0", "--", *args],
        text=True,
        cwd=HERE.parents[2],
    )


def compare(run, tmp, fs=None, *, buffered=False):
    args = ["--buffered"] if buffered else []
    print("DD reader", "buffered" if buffered else "spindle")
    win_output = _candidate_output(*args)
    fs_output = _candidate_output("--index", *args) if fs else None
    run.verify_build()
    base = run.BINARY
    print("WinUAE baseline", run.record.digest(base))
    if fs:
        for directory in (fs / "plain", fs):
            run.record.OUT = directory
            print("FS-UAE binary", run.record.digest(run.record.reference_binary()))
    winuae.instrument(Path(run.OUT), tmp, observe, ("disk", "custom"))
    print("WinUAE observer", run.record.digest(tmp / "winuae"))
    observations = []
    for name, prog in programs():
        cpu, _ = capture(run, tmp, name, prog, base)
        tapped, win_log = capture(run, tmp, name, prog, tmp / "winuae")
        observation = {
            "name": name,
            "baseline": cpu,
            "win_trace": tapped,
            "win_log": win_log,
            "frozen": (HERE.parent / "cases/disk" / (name + ".txt"))
            .read_text()
            .splitlines(),
        }
        if fs:
            run.record.OUT = fs / "plain"
            fs_cpu, _ = capture(run, tmp, name, prog, None)
            run.record.OUT = fs
            fs_repeat, fs_log = capture(run, tmp, name, prog, None)
            observation.update(
                fs_baseline=fs_cpu,
                fs_trace=fs_repeat,
                fs_log=fs_log,
            )
        observations.append(observation)
    return int(
        call(
            "disk.df0.compare",
            win_output=win_output,
            fs_output=fs_output,
            observations=observations,
        )
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ref", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument(
        "--buffered",
        action="store_true",
        help="use buffered DD timing for all comparisons",
    )
    args = parser.parse_args()
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as path:
        tmp = Path(path)
        if args.archive:
            import fsuae

            fsuae.compile_reference(
                sys.modules["build"], args.archive, tmp, observer_fs
            )
        return compare(run, tmp, tmp if args.archive else None, buffered=args.buffered)


if __name__ == "__main__":
    sys.exit(main())
