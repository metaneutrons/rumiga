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


def entry_programs():
    table = HERE.parent / "cases/interrupts/stop-entry.txt"
    for base, source, tail in programs():
        if base not in ("a3", "b3"):
            continue
        for line in table.read_text().splitlines():
            pad, mask, waits, stack, handler = line.split()
            delay = "4e71 " * int(pad)
            if mask == "open":
                delay = "46fc 2000 " + "4e71 " * (int(pad) - 4)
            elif mask != "masked":
                raise ValueError(f"Unknown entry mask: {mask}")
            vector = 0x04FE + 2 * len(delay.split())
            words = source.replace("04fe", f"{vector:04x}").replace(
                "4e72", delay + "4e72"
            )
            name = f"{base}-{pad}-{mask}"
            yield (
                name,
                words,
                tail,
                0xFC0000 + vector,
                10504 + 16 * int(pad),
                int(waits),
                stack,
                int(handler),
            )


def check_entries(run, tmp, baseline, observer):
    for case, words, tail, pc, start, waits, stack, handler in entry_programs():
        args = run.A500, words, tail
        cpu, log = capture_pair(run, tmp, baseline, observer, args)
        rows = list(struct.iter_unpack("<29I", cpu))
        index = next(i for i, row in enumerate(rows) if row[3] == 0x4E72)
        entry = rows[index : index + waits + 2]
        edges = [0, index + 1, index + 1 + waits] if waits else [0]
        request = "8" if case.startswith("a") else "2000"
        lines = log.splitlines()
        if (
            stop.transitions(lines) != edges
            or [(r[2], r[5] * 4) for r in entry]
            != [(pc - 6, start + 16 * i) for i in range(waits + 1)] + [(pc, handler)]
            or f"M3 10704 irq {request}" not in lines
            or f"M3 10712 ext {request}" not in lines
            or f"M3 {stack} bus 3ffe" not in lines
        ):
            raise ValueError(f"{case}: unexpected STOP entry window")
        print(f"{case}: exact STOP entry, full CPU trace unchanged")


def capture_pair(run, tmp, baseline, observer, args):
    plain, _ = winuae.capture(run, tmp, baseline, *args)
    cpu, log = winuae.capture(run, tmp, observer, *args)
    if not plain or plain != cpu:
        raise ValueError("Observer changed dispatches")
    return cpu, log


def check_readback(run, tmp, baseline, observer):
    setup, read, paula, cias = winuae.words("irq-intreq").split("\n\n")
    steps = {"paula": paula, "cias": cias}
    table = HERE.parent / "cases/interrupts/intreq.txt"
    for line in table.read_text().splitlines():
        order, tick, value = line.split()
        ack = " ".join(steps[device] for device in order.split("-"))
        program = "4e71 " * 600 + f"{setup} {read} {ack} {read}"
        cpu, log = capture_pair(run, tmp, baseline, observer, (run.A500, program))
        events = [line.split() for line in log.splitlines() if line.startswith("M3 ")]
        check_intreq(cpu, events, int(tick), int(value, 16))
        print(f"INTREQR {order}: exact, full CPU trace unchanged")


def check_intreq(cpu, events, tick, value):
    changes = []
    strobes = []
    for _, at, kind, data in events:
        if kind == "bus" and data == "0":
            raise ValueError("CIA access without cycle-accurate mode")
        if kind == "bus" and data == "dff01e":
            strobes.append(int(at))
        if kind in ("irq", "ext") and not strobes:
            changes.append((int(at), kind, int(data, 16)))
    if changes != [
        (10424, "irq", 8),
        (10432, "ext", 8),
        (10784, "irq", 0x2000),
        (10792, "ext", 0x2000),
    ]:
        raise ValueError(f"unexpected CIA and Paula edges: {changes}")
    # D0 at the dispatch immediately after MOVE.W contains the actual read.
    reads = []
    pending = False
    for row in struct.iter_unpack("<29I", cpu):
        if pending:
            reads.append(row[13])
        pending = row[3] == 0x3039
        if row[3] == 0x60FE:
            break
    else:
        raise ValueError("INTREQR program did not reach the terminal branch")
    if strobes != [11008, tick] or reads != [0x2008, value]:
        raise ValueError(f"unexpected INTREQR strobes {strobes}, data {reads}")


def cases(run, tmp, baseline, observer):
    for case, words, tail in programs():
        args = run.A500, words, tail
        cpu, log = capture_pair(run, tmp, baseline, observer, args)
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

    if run.REVISION not in (winuae.REVISION, winuae.CONTINUOUS_TOD):
        raise ValueError("Unexpected WinUAE build")
    run.verify_build()
    target = HERE.parents[2] / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=target) as path:
        tmp = Path(path)
        winuae.instrument(
            checkout / "target/winuae", tmp, observe, ("cia", "custom", "newcpu")
        )
        baseline = run.BINARY
        check_entries(run, tmp, baseline, tmp / "winuae")
        check_readback(run, tmp, baseline, tmp / "winuae")
        for case, observed in cases(run, tmp, baseline, tmp / "winuae"):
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
