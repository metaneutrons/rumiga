"""Verify the frozen public windows using a local WinUAE reference build."""

import dataclasses
import difflib
import shlex
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REVISION = "877cde8bb3df2c141b5c0847f40da7ca04b30189"
CONTINUOUS_TOD = "984875027c38d332261809b58fafce53306f1a61"

DISK_TRANSFER = "if (dmal_emu_disk(r, r->dskdat & 3, (r->dskdat & 0x100) != 0, false)) {"


def marker(kind, address="addr"):
    return (
        "if (get_cycles()/CYCLE_UNIT < 290) fprintf(stderr, "
        f'"M2 %llu {kind} %08x %d\\n", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), '
        f"(unsigned)({address}), (int)ce020_cycle_remainder);\n"
    )


def observe(name, source):
    if name == "newcpu":
        for key, count, replacement in [
            (
                "rumiga_ce_dispatch();",
                2,
                marker("pc", "m68k_getpc()") + "rumiga_ce_dispatch();",
            ),
            (
                "start_020_cycle_prefetch(opcode);",
                1,
                "start_020_cycle_prefetch(opcode);" + marker("miss"),
            ),
            (
                "// cache hit\n\t\tregs.cacheholdingaddr020",
                3,
                marker("hit") + "regs.cacheholdingaddr020",
            ),
        ]:
            if source.count(key) != count:
                raise ValueError(f"Unexpected CPU hook count for {key}")
            source = source.replace(key, replacement)
    else:
        for ext in ("", "_ce020"):
            for mode in ("read", "write"):
                start = source.index(
                    f"wait_cpu_cycle_{mode}{ext}(uaecptr addr, int mode"
                )
                hook = "dma_cycle(&ipl);"
                end = source.index(hook, start) + len(hook)
                source = source[:end] + marker("strobe") + source[end:]
    return source


def instrument(root, tmp, observer=observe, sources=("newcpu", "custom")):
    build = root / "build"
    commands = subprocess.check_output(
        ["ninja", "-t", "commands", "winuae"], cwd=build, text=True
    ).splitlines()
    link = shlex.split(commands[-1])
    if link[:2] != [":", "&&"] or link[-2:] != ["&&", ":"]:
        raise ValueError("Unexpected Ninja link command")
    link = link[2:-2]
    for name in sources:
        obj = f"CMakeFiles/winuae_core.dir/{name}.cpp.o"
        src = root / "src" / (name + ".cpp")
        copy = tmp / src.name
        copy.write_text(observer(name, src.read_text()))
        cmd = shlex.split(next(row for row in commands if obj + " -c " in row))
        flags = cmd[: cmd.index("-MD")]
        output = str(tmp / (name + ".o"))
        subprocess.run(
            [*flags, "-I" + str(src.parent), "-c", str(copy), "-o", output],
            cwd=build,
            check=True,
        )
        link[link.index(obj)] = output
    link[link.index("-o") + 1] = str(tmp / "winuae")
    subprocess.run(link, cwd=build, check=True)


def expand(words):
    """Expand decimal NOP spans in cold 68000 programs."""
    return " ".join(
        "4e71 " * int(word[1:]) if word.startswith("*") else word for word in words
    )


def words(name):
    return (HERE.parent / "roms" / (name + ".hex")).read_text().strip()


def cases(run):
    prefix = "13fc 0003 00bf e201 13fc 0002 00bf e001 207c 0004 "
    base = prefix + "0000 "
    for pad in range(92, 97):
        program = base + "4e71 " * pad + words("rmw")
        yield f"rmw{pad}", run.A500, program, 0xFC001E + 2 * pad, 1
    for name, mask in [("copper", "8280"), ("idle", "8200")]:
        setup = (
            base
            + "227c 0000 2000 "
            + "22fc 0180 0111 " * 8
            + f"23fc 0000 2000 00df f080 33fc {mask} 00df f096 33fc 0000 00df f088 "
        )
        yield name, run.A500, setup + words("rmw"), 0xFC006E, 3
    yield "movem", run.A500, base + words("movem"), 0xFC001E, 5
    yield "cold", run.A1200, words("stream"), 0xF80008, 8
    for name, offset in [("aligned", "0000"), ("split", "0002")]:
        yield name, run.A1200, prefix + offset + " " + words("load"), 0xF8001E, 3
    yield "warm", run.A1200, words("warm"), 0xF8000E, 4


def media(root, profile, program, tail, disk_size):
    machine = dataclasses.replace(profile, rom=root / "probe.rom")
    start = 0x1000000 - machine.rom_size + 8
    data = struct.pack(">II", 0x4000, start) + bytes.fromhex(program + " 60fe")
    machine.rom.write_bytes(data.ljust(machine.rom_size - len(tail), b"\0") + tail)
    disk = root / "empty.adf"
    disk.write_bytes(bytes(disk_size))
    return machine, disk


def capture(run, tmp, binary, profile, program, tail=b""):
    with tempfile.TemporaryDirectory(dir=tmp) as path:
        root = Path(path)
        machine, disk = media(root, profile, program, tail, run.record.ADF_SIZE)
        run.BINARY = binary
        trace = run.capture(
            root,
            root,
            machine,
            disk,
            run.record.Replay(None, 1, ""),
            False,
            run.Extra(synchronous_denise=True),
        )
        return trace.read_bytes(), (root / "winuae.log").read_text(errors="replace")


def window(log, name, start, count):
    events = []
    for line in log.splitlines():
        if line.startswith("M2 "):
            _, coarse, kind, address, remainder = line.split()
            if int(remainder) % 64:
                raise ValueError("Sub-tick observation")
            events.append((int(coarse) + int(remainder) // 64, kind, int(address, 16)))
    entries = [
        i for i, (_, kind, addr) in enumerate(events) if kind == "pc" and addr == start
    ]
    begin = entries[2 if name == "warm" else 0]
    end = [i for i in range(begin, len(events)) if events[i][1] == "pc"][count]
    origin = events[begin][0] if name == "warm" else 0
    selected = events[0 if name == "cold" else begin : end + 1]
    result = [name]
    for tick, kind, addr in selected:
        if kind == "pc" or kind == "strobe" or name in ("cold", "warm"):
            result.append(f"{tick - origin}:{kind}:{addr:x}")
    return " ".join(result)


def main(checkout):
    sys.path.insert(0, str(checkout / "scripts/winuae"))
    import run

    if run.REVISION != REVISION:
        raise ValueError("Unexpected reference revision")
    run.verify_build()
    baseline = run.BINARY
    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    observed = []
    with tempfile.TemporaryDirectory(dir=target) as path:
        tmp = Path(path)
        instrument(checkout / "target/winuae", tmp)
        for name, profile, program, start, count in cases(run):
            plain, _ = capture(run, tmp, baseline, profile, program)
            traced, log = capture(run, tmp, tmp / "winuae", profile, program)
            if not plain or plain != traced:
                raise ValueError(f"{name}: observer changed full CPU trace")
            observed.append(window(log, name, start, count))
    expected = (HERE / "windows.txt").read_text().splitlines()
    if expected != observed:
        raise SystemExit(
            "\n".join(
                difflib.unified_diff(
                    expected, observed, "frozen", "observed", lineterm=""
                )
            )
        )
    print(f"{len(observed)} exact windows, full CPU traces unchanged")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit(
            "Pass a trusted Rumiga reference checkout with a verified Ninja build"
        )
    main(Path(sys.argv[1]).resolve())
