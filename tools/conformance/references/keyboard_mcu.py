"""Observe the A500 keyboard MCU separately from WinUAE's byte polling."""

import argparse
import dataclasses
import hashlib
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import boot
import cold
import disk
import ports
import stop
import winuae

MCU = "kbmcu/keyboard_mcu_6500_1"
WINDOW = cold.CASES / "ports/keyboard-mcu.txt"


def firmware(startup):
    """Original 6500/1 test sender. No scanner, self-test or retry emulation."""
    code = bytearray([0x78])  # SEI
    kick = bytes.fromhex("a9 7f 85 83 a9 ff 85 83")  # pulse watchdog PD7
    for byte in ([0] if startup else []) + [4, 2]:
        for shift in range(7, -1, -1):
            # LDA #pins / STA PORTA. Set up KDAT, lower KCLK, then raise it.
            for clock in (2, 0, 2):
                code.extend([0xA9, 0xFC | clock | ((byte >> shift) & 1), 0x85, 0x80])
                code.extend(b"\xea" * 13)
        # Release KDAT. Wait for the host to pull it low, then release it.
        code.extend(bytes.fromhex("a9 ff 85 80"))
        code.extend(kick)
        code.extend(bytes.fromhex("a5 80 29 01 d0 f2 a5 80 29 01 f0 fa"))
    idle = 0x800 + len(code)
    code.extend(kick + b"\x4c" + idle.to_bytes(2, "little"))
    return code.ljust(2042, b"\xea") + b"\x00\x08" * 3


def original(path):
    # WinUAE rommgr.cpp, ROM id 321. Identify the private input before use.
    with path.open("rb") as stream:
        data = stream.read(2049)
    if len(data) != 2048 or hashlib.sha1(data, usedforsecurity=False).hexdigest() != (
        "83b21d0c8b93fc9b9b3b287fde4ec8f3badac5a2"
    ):
        raise ValueError("Expected the 2048-byte 6570-036 keyboard ROM")
    return data


def observe(name, source):
    def after(key, kind, value, condition="true"):
        nonlocal source
        if source.count(key) != 1:
            raise ValueError(f"Unexpected {name} hook for {kind}")
        source = source.replace(
            key,
            key
            + f'\nif ({condition}) fprintf(stderr,"KT %llu {kind} %x\\n",'
            + f"(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)({value}));\n",
        )

    if name == "newcpu":
        return stop.instrument(source)
    if name == MCU:
        after("rom_loaded = true;", "load", "currprefs.keyboard_mode")
        after("if ((mcu_io[0] & 0x02) != (vv & 0x02)) {", "edge", "vv & 3")
        after("kbhandshake = handshake;", "ack", "handshake", "hs != handshake")
    if name == "cia":
        after("cia[num].sdr = code;", "sdr", "code")
        after("static void ICRIRQ(uae_u32 data)\n{", "irq", "data", "data == 8")
    if name == "custom":
        after("void event_doint_delay_do_ext(uae_u32 v)\n{", "ext", "v", "v == 8")
    return source


def events(log):
    loaded = False
    rows = []
    for line in log:
        if line.startswith("KT "):
            _, tick, kind, value = line.split()
            if kind == "load":
                if value != "1" or rows:
                    raise ValueError("Unexpected keyboard type or late MCU reset")
                loaded = True
            else:
                rows.append(f"{tick} {kind} {value}")
    if not loaded or not any(" edge " in row for row in rows):
        raise ValueError("Missing A500 MCU load or KCLK transitions")
    return rows


def capture(run, root, machine, adf, kb, fields):
    opts = ("keyboard_type=a500_6570-036", f"keyboard_rom_file={kb}")
    if fields > 1:
        opts += ("floppy0wp=false",)
    extra = run.Extra(settings=opts, synchronous_denise=True)
    replay = run.record.Replay(None, fields, "")
    plain = run.capture(root, root, machine, adf, replay, False, extra)
    digest = cold.digest(plain)
    with patch.object(run, "BINARY", root / "winuae"):
        trace = run.capture(root, root, machine, adf, replay, False, extra)
    if cold.digest(trace) != digest:
        raise ValueError("Keyboard observers changed the CPU recording")
    log = (root / "winuae.log").read_text(errors="replace").splitlines()
    if f"Loaded 6500-1/6570-036 KB MCU ROM '{kb}'" not in log:
        raise ValueError("WinUAE did not load the requested keyboard ROM")
    return trace, events(log), stop.transitions(log)


def public(run, root, kb):
    program = next(p for name, p, *_ in ports.programs() if name == "serialirq")
    machine, adf = winuae.media(root, run.A500, program, b"", run.record.ADF_SIZE)
    trace, observed, _ = capture(run, root, machine, adf, kb, 1)
    rows = list(disk.dispatches(run.record, trace.read_bytes()))
    reads = ports.reads(program, rows)
    print("Synthetic MCU", *reads)
    if observed != WINDOW.read_text().splitlines() or reads != [
        "fc1014 4",
        "fc101a 88",
        "fc219c 2",
        "fc21a2 88",
    ]:
        raise ValueError("Unexpected keyboard window\n" + "\n".join(observed))
    print("Exact KCLK, SDR, IRQ, PORTS and handshake window")


def workbench(run, root, kb):
    matrix = cold.definitions()[0]
    files = cold.resolve(matrix, matrix["case"]["stock"])
    machine = dataclasses.replace(run.A500, rom=files["a500"])
    adf = files["wb13"]
    fields = 89  # no recorded input before field 3500
    trace, observed, edges = capture(run, root, machine, adf, kb, fields)
    for row in observed:
        print(row)
    limit = boot.end_tick(run.record, trace, fields, "WinUAE")
    empty = root / "empty.input"
    empty.write_text("rumiga.input-recording.v1\n")
    with tempfile.TemporaryFile(mode="w+") as candidate:
        subprocess.run(
            [
                "cargo",
                "run",
                "--quiet",
                "--release",
                "--locked",
                "--example",
                "boot",
                "--",
                machine.rom,
                str(limit),
                root / "window.bin",
                adf,
                empty,
                "1",
            ],
            cwd=HERE.parents[2],
            stdout=candidate,
            check=True,
        )
        candidate.seek(0)
        with trace.open("rb") as stream:
            fmt = run.record.ROW
            rows = (
                r
                for b in iter(lambda: stream.read(4096 * fmt.size), b"")
                for r in fmt.iter_unpack(b)
            )
            return int(boot.compare(rows, candidate, limit, "WinUAE", edges))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--synthetic-workbench", action="store_true")
    mode.add_argument("--workbench-rom", type=Path, metavar="ROM")
    args = parser.parse_args()
    private = args.workbench_rom
    try:
        data = original(private) if private else firmware(args.synthetic_workbench)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    sys.path.insert(0, str(args.checkout.resolve() / "scripts/winuae"))
    import run

    if run.REVISION not in (winuae.REVISION, winuae.CONTINUOUS_TOD):
        raise ValueError("Unexpected WinUAE revision")
    run.verify_build()
    cold.TARGET.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cold.TARGET) as path:
        root = Path(path)
        kb = root / "keyboard.rom"
        kb.write_bytes(data)
        (root / "kbmcu").mkdir()
        winuae.instrument(run.OUT, root, observe, (MCU, "cia", "custom", "newcpu"))
        print(run.REVISION, "6570-036" if private else "synthetic", cold.digest(kb))
        if args.synthetic_workbench or private:
            return workbench(run, root, kb)
        public(run, root, kb)
        return 0


if __name__ == "__main__":
    sys.exit(main())
