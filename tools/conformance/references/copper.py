"""Cold PAL Copper lists. Compare CPU dispatches and bus activity."""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import disk
import winuae


def programs():
    for line in (HERE.parent / "roms/copper.txt").read_text().splitlines():
        name, nop, words = line.split(" ", 2)
        yield name, words + " " + "4e71 " * int(nop)


def observe(name, src):
    for key, events in [
        ("&cop_state.ip, cop_state.cycle_alloc);", [("grant", "cop_state.ip")]),
        ("&cop_state.dummyip);", [("grant", "0")]),
        (
            "uae_u16 data = chipmem_wget_indirect(ip);",
            [("read", "ip"), ("data", "data")],
        ),
        (
            "static void custom_wput_copper(uaecptr pt, uaecptr addr, uae_u32 value, int noget)\n{",
            [("move", "((addr & 0x1fe)<<16)|value")],
        ),
    ]:
        if src.count(key) != 1:
            raise ValueError(f"Unknown {name} hook: {key}")
        tap = "".join(
            f'\nfprintf(stderr,"COP %llu {event} %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)({expr}));\n'
            for event, expr in events
        )
        src = src.replace(key, key + tap)
    return src


def observe_fs(src):
    unit = src / "custom.cpp"
    key = "static int custom_wput_copper (int hpos, uaecptr addr, uae_u32 value, int noget)\n{"
    body = unit.read_text()
    if body.count(key) != 1:
        raise ValueError("Unknown FS-UAE Copper hook")
    unit.write_text(
        body.replace(
            key,
            key
            + r"""
    if (getenv("RUMIGA_COP_LOG")) {
        FILE *sink = fopen(getenv("RUMIGA_COP_LOG"), "a");
        if (!sink) abort();
        fprintf(sink,"COP %llu move %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(((addr & 0x1fe)<<16)|value));
        fclose(sink);
    }
""",
        )
    )


def capture(run, tmp, prog, binary):
    record = run.record
    with tempfile.TemporaryDirectory(dir=tmp) as path:
        root = Path(path)
        machine, adf = winuae.media(root, run.A500, prog, b"", record.ADF_SIZE)
        replay = record.Replay(None, 2, "")
        if binary:
            run.BINARY = binary
            trace = run.capture(
                root,
                root,
                machine,
                adf,
                replay,
                False,
                run.Extra(synchronous_denise=True),
            )
            hook = root / "winuae.log"
        else:
            hook = root / "copper.log"
            previous = os.environ.get("RUMIGA_COP_LOG")
            os.environ["RUMIGA_COP_LOG"] = str(hook)
            try:
                record.record(root, machine, adf, replay)
            finally:
                if previous is None:
                    del os.environ["RUMIGA_COP_LOG"]
                else:
                    os.environ["RUMIGA_COP_LOG"] = previous
            trace = root / record.reference_name(False)
        log = hook.read_text(errors="replace") if hook.exists() else ""
        return trace.read_bytes(), [
            l[4:] for l in log.splitlines() if l.startswith("COP ")
        ]


def measure(run, tmp, fs=None):
    run.verify_build()
    base = run.BINARY
    winuae.instrument(Path(run.OUT), tmp, observe, ("custom",))
    print(
        "WinUAE baseline/observer",
        run.record.digest(base),
        run.record.digest(tmp / "winuae"),
    )
    if fs:
        for folder in (fs / "plain", fs):
            run.record.OUT = folder
            print("FS-UAE binary", run.record.digest(run.record.reference_binary()))
    for name, prog in programs():
        for ref in ["WinUAE", "FS-UAE"] if fs else ["WinUAE"]:
            if ref == "WinUAE":
                original, _ = capture(run, tmp, prog, base)
                repeat, bus = capture(run, tmp, prog, tmp / "winuae")
            else:
                run.record.OUT = fs / "plain"
                original, _ = capture(run, tmp, prog, None)
                run.record.OUT = fs
                repeat, bus = capture(run, tmp, prog, None)
            if original != repeat:
                raise ValueError(f"{ref} {name}: observer changed CPU trace")
            rows = list(disk.dispatches(run.record, original))
            terminal = int(rows[-1].split()[0])
            yield name, ref, rows, [r for r in bus if int(r.split()[0]) <= terminal]


def compare(run, tmp, fs=None):
    raw = subprocess.check_output(
        ["cargo", "run", "--locked", "--quiet", "--example", "copper"],
        text=True,
        cwd=HERE.parents[2],
    )
    cases = {}
    for line in raw.splitlines():
        name, row = line.split(" ", 1)
        cpu, bus = cases.setdefault(name, ([], []))
        (cpu if " pc " in row else bus).append(row)
    different = False
    frozen = []
    for name, ref, rows, bus in measure(run, tmp, fs):
        cpu, events = cases[name]
        if ref == "WinUAE":
            frozen.extend([name, *disk.compact(rows), *bus])
        else:
            events = [row for row in events if " move " in row]
        different |= disk.verdict(name, ref + " CPU", rows, cpu)
        different |= disk.verdict(
            name, ref + (" bus" if ref == "WinUAE" else " writes"), bus, events
        )
        if ref == "FS-UAE" and (events or bus):
            # Separate timing-only differences without relaxing the verdict.
            disk.verdict(
                name,
                "FS-UAE values",
                [r.split()[2] for r in bus],
                [r.split()[2] for r in events],
            )
    if frozen != (HERE.parent / "cases/copper/windows.txt").read_text().splitlines():
        raise ValueError("WinUAE measurements changed")
    return int(different)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ref", type=Path)
    parser.add_argument("--archive", type=Path)
    args = parser.parse_args()
    sys.path.insert(0, str(args.ref.resolve() / "scripts/winuae"))
    import run

    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as path:
        tmp = Path(path)
        if args.archive:
            import fsuae

            fsuae.compile_reference(sys.modules["build"], args.archive, tmp, observe_fs)
        return compare(run, tmp, tmp if args.archive else None)


if __name__ == "__main__":
    sys.exit(main())
