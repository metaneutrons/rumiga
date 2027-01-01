"""DF0 cold CPU and RAM probes. No external input except the eject case."""

import argparse
import difflib
import itertools
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import interrupts
import winuae


def programs():
    for line in (HERE.parent / "roms/df0-phase.txt").read_text().splitlines():
        name, *words = line.split()
        yield name, " ".join(
            "4e71 " * int(word[1:]) if word.startswith("*") else word for word in words
        )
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


def capture(run, tmp, name, prog, binary, initial=None):
    record = run.record
    with tempfile.TemporaryDirectory(dir=tmp) as path:
        root = Path(path)
        machine, disk = winuae.media(root, run.A500, prog, b"", record.ADF_SIZE)
        replay = (
            record.Replay(None, 2, "", swaps=((1, 0),))
            if name == "eject"
            else record.Replay(None, 2 if name == "latches" else 1, "")
        )
        if binary:
            run.BINARY = binary
            trace = run.capture(
                root,
                root,
                machine,
                disk,
                replay,
                False,
                run.Extra(synchronous_denise=True),
            )
            log = (root / "winuae.log").read_text(errors="replace")
        else:
            sink = root / "disk.log"
            os.environ["RUMIGA_DISK_LOG"] = str(sink)
            try:
                record.record(root, machine, disk, replay)
            finally:
                del os.environ["RUMIGA_DISK_LOG"]
            trace = root / record.reference_name(False)
            log = sink.read_text() if sink.exists() else ""
        events = [
            l[3:]
            for l in log.splitlines()
            if l.startswith("DF ") and not l.startswith("DF 0 ")
        ]
        bus = []
        requests = []
        first = None
        for event in events:
            tick, kind, value = event.split()
            if kind in ("motion", "start"):
                if first is None:
                    first = int(value, 16)
                print(
                    name,
                    "WinUAE" if binary else "FS-UAE",
                    kind,
                    tick,
                    "cell",
                    int(value, 16),
                )
            elif kind == "irq":
                mask = int(value, 16)
                if mask & 0x1020:
                    requests.append(f"{tick} request {mask & 0x1020:x}")
                if mask & 2:
                    bus.append(f"{tick} irq 2")
            else:
                bus.append(event)
        if initial is not None and first != initial:
            raise ValueError(
                f"{name}: expected initial cell {initial}, observed {first}"
            )
        return trace.read_bytes(), bus, requests


def dispatches(record, cpu):
    for row in record.ROW.iter_unpack(cpu):
        if row[0]:
            continue
        yield interrupts.dispatch(row)
        if row[3] == 0x60FE:
            return
    raise ValueError("Missing terminal branch")


def compact(rows):
    # Reconstructible runs of consecutive NOPs with identical registers.
    prev = None
    last, address, saved = 0, 0, []
    count = 0
    for row in rows:
        t, _, pc, *regs = row.split()
        if prev and (
            int(t) - last != 16 or int(pc, 16) - address != 2 or regs != saved
        ):
            yield f"{count} {prev}"
            count = 0
        if not count:
            prev = row
        last, address, saved = int(t), int(pc, 16), regs
        count += 1
    yield f"{count} {prev}"


def verdict(case, stream, expected, actual):
    mismatch = [
        i for i, (a, b) in enumerate(itertools.zip_longest(expected, actual)) if a != b
    ]
    if not mismatch:
        print(case, stream, "EXACT", len(actual), flush=True)
        return False
    i = mismatch[0]
    print(
        case,
        stream,
        "DIFFERENT",
        len(mismatch),
        "first",
        i,
        "previous",
        actual[max(i - 1, 0) : i],
        "reference",
        expected[i : i + 1],
        "candidate",
        actual[i : i + 1],
        flush=True,
    )
    return True


def candidate(*args):
    raw = subprocess.check_output(
        ["cargo", "run", "--locked", "--quiet", "--example", "df0", "--", *args],
        text=True,
        cwd=HERE.parents[2],
    )
    angle, *lines = raw.splitlines()
    initial = int(angle.removeprefix("cell "))
    traces = {}
    for line in lines:
        case, row = line.split(" ", 1)
        cpu, events, requests = traces.setdefault(case, ([], [], []))
        if " request " in row:
            requests.append(row)
        else:
            (cpu if " pc " in row else events).append(row)
    return initial, traces


def compare(run, tmp, fs=None, *, buffered=False):
    # Both cold inputs are fixed before executing the references.
    args = ["--buffered"] if buffered else []
    print("DD reader", "buffered" if buffered else "spindle")
    cell, win_cases = candidate(*args)
    if fs:
        index, fs_cases = candidate("--index", *args)
        if fs_cases.keys() != win_cases.keys():
            raise ValueError("Different candidate program sets")
    run.verify_build()
    base = run.BINARY
    print("WinUAE baseline", run.record.digest(base))
    if fs:
        for directory in (fs / "plain", fs):
            run.record.OUT = directory
            print("FS-UAE binary", run.record.digest(run.record.reference_binary()))
    winuae.instrument(Path(run.OUT), tmp, observe, ("disk", "custom"))
    print("WinUAE observer", run.record.digest(tmp / "winuae"))
    different = False
    for name, prog in programs():
        cpu, _, _ = capture(run, tmp, name, prog, base)
        if name == "eject":
            marker = next(r for r in run.record.ROW.iter_unpack(cpu) if r[0] == 1)
            if marker[5] * 4 != 564784:
                raise ValueError("Unexpected eject field origin")
        tapped, bus, edges = capture(run, tmp, name, prog, tmp / "winuae", cell)
        if cpu != tapped:
            raise ValueError("Observer changed dispatches")
        rows = list(dispatches(run.record, cpu))
        measured = [*compact(rows), *bus]
        frozen = (HERE.parent / "cases/disk" / (name + ".txt")).read_text().splitlines()
        if measured != frozen:
            raise ValueError("\n".join(difflib.unified_diff(frozen, measured)))
        dispatch, events, requests = win_cases.pop(name)
        # Native recorder runs to the next field, the guest ends at BRA.S.
        terminal = int(rows[-1].split()[0])
        edges = [row for row in edges if int(row.split()[0]) <= terminal]
        if edges or requests:
            different |= verdict(name, "WinUAE VERTB/DSKSYN", edges, requests)
        different |= verdict(name, "WinUAE CPU", rows, dispatch)
        if name != "eject":
            different |= verdict(name, "WinUAE disk", bus, events)
        elif bus or events:
            raise ValueError("Unexpected DMA during eject")
        else:
            different |= verdict(
                name, "WinUAE CIA-A", rows[-1].split()[6:8], dispatch[-1].split()[6:8]
            )
        if fs:
            run.record.OUT = fs / "plain"
            cpu, _, _ = capture(run, tmp, name, prog, None)
            run.record.OUT = fs
            dispatch, events, _ = fs_cases.pop(name)
            repeat, fsbus, _ = capture(run, tmp, name, prog, None, index)
            if name != "eject" and not fsbus:
                raise ValueError("Missing FS-UAE DSKLEN probe")
            if cpu != repeat:
                raise ValueError(f"{name}: unstable FS-UAE dispatches")
            other = list(dispatches(run.record, cpu))
            if name == "eject":
                different |= verdict(
                    name,
                    "FS-UAE CIA-A",
                    other[-1].split()[6:8],
                    dispatch[-1].split()[6:8],
                )
            different |= verdict(name, "FS-UAE CPU", other, dispatch)
            selected = [l for l in events if l.split()[1] in ("len", "ram")]
            if name != "eject":
                different |= verdict(name, "FS-UAE DSKLEN/RAM", fsbus, selected)
            print(
                name,
                "FS-UAE grants UNOBSERVED",
                "terminal registers",
                other[-1],
                "candidate",
                dispatch[-1],
            )
    if win_cases:
        raise ValueError(f"Unknown candidate cases {list(win_cases)}")
    return int(different)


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
