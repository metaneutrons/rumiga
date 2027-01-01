"""Cold 68000 TIMER -> ICR -> INTREQ -> STOP and MOVEM probes, no guest snapshots."""

import difflib
import struct
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import stop
import winuae


def observe(name, source):
    def after(key, kind, expr):
        nonlocal source
        if source.count(key) != 1:
            raise ValueError(f"Unexpected {name} hook: {key}")
        source = source.replace(key, key + "\n" + marker(kind, expr))

    def marker(kind, expr):
        return (
            "if (get_cycles()/CYCLE_UNIT < 1800) fprintf(stderr, "
            f'"M3 %llu {kind} %x\\n", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), '
            f"(unsigned)({expr}));\n"
        )

    if name == "newcpu":
        return stop.instrument(source)
    if name == "cia":
        after(
            "static void cia_wait_post(int cianummask, uaecptr addr, uae_u32 value, bool rw)\n{",
            "bus",
            "acc_mode() ? addr : 0",
        )
        after("static void ICRIRQ(uae_u32 data)\n{", "irq", "data")
        after("c->icr2 |= tn ? ICR_B : ICR_A;", "terminal", "1 << tn")
    else:
        after("void event_doint_delay_do_ext(uae_u32 v)\n{", "ext", "v")
        for mode in ("read", "write"):
            start = source.index(f"wait_cpu_cycle_{mode}(uaecptr addr, int mode")
            hook = "dma_cycle(&ipl);"
            end = source.index(hook, start) + len(hook)
            source = source[:end] + marker("bus", "addr") + source[end:]
    return source


def dispatch(row):
    return (
        str(row[5] * 4)
        + " pc "
        + " ".join(f"{row[i]:x}" for i in (2, 4, 7, 8, 13, 14, 28))
    )


def prelude():
    for i in range(600):
        yield f"{32 + 16 * i} pc {0xFC0008 + 2 * i:x} 2700 0 0 0 0 4000"


def extract(cpu, log):
    rows = struct.iter_unpack("<29I", cpu)
    for i, expected in enumerate(prelude()):
        row = next(rows)
        if row[3] != 0x4E71 or dispatch(row) != expected:
            raise ValueError(f"Reset NOP divergence at {i}")
    for row in rows:
        yield dispatch(row)
        if row[3] == 0x60FE:
            break
    if row[2] != 0xFC0520:
        raise ValueError("Handler did not complete")
    for line in log.splitlines():
        if line.startswith("M3 "):
            if line.endswith(" bus 0"):
                raise ValueError("CIA access without cycle-accurate mode")
            yield line[3:]


def programs():
    tail = bytes.fromhex("0018 0019 001a 001b 001c 001d 001e 001f")
    movem = winuae.words("irq-movem")
    yield "movem-post", "4e71 " * 600 + movem, tail
    yield "movem-indirect", "4e71 " * 600 + movem.replace("4cdf", "4cd7"), tail
    for chip in ("a", "b"):
        for count in (3, 4):
            words = winuae.words("irq-" + chip).split()
            words[21] = f"{count:04x}"
            yield f"{chip}{count}", "4e71 " * 600 + " ".join(words), tail


def cases(run, tmp, baseline, observer):
    for case, words, tail in programs():
        args = run.A500, words, tail
        plain, _ = winuae.capture(run, tmp, baseline, *args)
        cpu, log = winuae.capture(run, tmp, observer, *args)
        if not plain or plain != cpu:
            raise ValueError("Observer changed dispatches")
        # Zero-based raw dispatch ordinals. The STOP itself is row 608.
        expected = [0]
        if not case.startswith("movem"):
            expected.extend([609, 623 if case.endswith("3") else 626])
        if stop.transitions(log.splitlines()) != expected:
            raise ValueError(f"{case}: unexpected STOP latch interval")
        yield case, list(extract(cpu, log))


def main(checkout):
    sys.path.insert(0, str(checkout / "scripts/winuae"))
    import run

    if run.REVISION != winuae.REVISION:
        raise ValueError("Unexpected WinUAE build")
    run.verify_build()
    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as path:
        tmp = Path(path)
        winuae.instrument(
            checkout / "target/winuae", tmp, observe, ("cia", "custom", "newcpu")
        )
        for case, observed in cases(run, tmp, run.BINARY, tmp / "winuae"):
            expected = (
                (HERE.parent / "cases" / "interrupts" / f"{case}.txt")
                .read_text()
                .splitlines()
            )
            if expected != observed:
                raise SystemExit(
                    "\n".join(
                        difflib.unified_diff(
                            expected, observed, "expected", case, lineterm=""
                        )
                    )
                )
            print(f"{case}: exact, full CPU trace unchanged")


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass a trusted Rumiga checkout with a verified Ninja build")
    main(Path(sys.argv[1]).resolve())
