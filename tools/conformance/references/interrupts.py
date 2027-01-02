"""Cold 68000 TIMER -> ICR -> INTREQ -> STOP and MOVEM probes, no guest snapshots."""

import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import stop
import winuae
from uae import call, repeat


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
        call(
            "cpu.entry",
            cpu=cpu,
            log=log,
            name=case,
            pc=pc,
            start=start,
            waits=waits,
            stack=stack,
            handler=handler,
            edges=stop.transitions(log.splitlines()),
        )


def capture_pair(run, tmp, baseline, observer, args):
    plain, _ = winuae.capture(run, tmp, baseline, *args)
    cpu, log = winuae.capture(run, tmp, observer, *args)
    repeat(plain, cpu, "Observer changed dispatches")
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
        check_intreq(cpu, log, int(tick), int(value, 16))
        print(f"INTREQR {order}: exact, full CPU trace unchanged")


def check_intreq(cpu, log, tick, value):
    call("cpu.intreq", cpu=cpu, log=log, tick=tick, value=value)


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
        for name, words, tail in programs():
            cpu, log = capture_pair(
                run, tmp, baseline, tmp / "winuae", (run.A500, words, tail)
            )
            fixture = HERE.parent / "cases/interrupts" / f"{name}.txt"
            call(
                "cpu.irq",
                name=name,
                cpu=cpu,
                log=log,
                edges=stop.transitions(log.splitlines()),
                fixture=fixture.read_text(),
            )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Pass a trusted Rumiga checkout with a verified Ninja build")
    main(Path(sys.argv[1]).resolve())
