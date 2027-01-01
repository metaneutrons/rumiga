"""Stock Workbench disk starts and accepted writes, in recorded order."""

import os
from itertools import zip_longest
from unittest.mock import patch

import cold
import denise
import stop
import winuae


def hook(name, source, fs=False):
    if name == "newcpu":
        return stop.instrument(source)
    if name == "disk":
        anchor = "static void DISK_start" + (" " if fs else "") + "(void)\n{"
        fmt = "START %llu %d %d %x"
        args = "floppy[0].cyl*2+side,dsklength,dskpt"
    else:
        anchor = "chipmem_wput_indirect (pt, dat);" if fs else winuae.DISK_TRANSFER
        fmt = "RAM %llu %x %04x"
        args = "pt,(unsigned)dat" if fs else "pt,(unsigned)last_custom_value & 65535"
    if source.count(anchor) != 1:
        raise ValueError(f"Unexpected {name} transfer hook")
    code = (
        '\nif (getenv("RUMIGA_DISK_LOG")) {'
        ' static FILE *sink; if(!sink) sink=fopen(getenv("RUMIGA_DISK_LOG"),"a");'
        " if(!sink) abort();"
        f' fprintf(sink,"{fmt}\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),{args});'
        " fflush(sink); }\n"
    )
    return source.replace(anchor, anchor + code)


def observe_fs(src):
    denise.video(src)
    for name in ("disk", "custom"):
        path = src / (name + ".cpp")
        path.write_text(hook(name, path.read_text(), fs=True))


def capture_win(run, root, machine, disk, replay, extra, log):
    probe = root / "read"
    probe.mkdir()
    winuae.instrument(run.OUT, probe, hook, ("disk", "custom", "newcpu"))
    with (
        patch.object(run, "BINARY", probe / "winuae"),
        patch.dict(os.environ, RUMIGA_DISK_LOG=str(log)),
    ):
        trace = run.capture(root, root, machine, disk, replay, False, extra)
    stop.save(root)
    verify_dispatches(run.REVISION, cold.digest(trace))
    return trace


def verify_dispatches(revision, digest):
    # Unmodified recorders, same input and full 4000-field interval.
    expected = {
        winuae.REVISION: "e943a4361c4b21003eb2e2030ca2960443a367de696a77664253cf6e53bc814d",
        winuae.CONTINUOUS_TOD: "94aa9d2e5e2ac0ca117d8f76d435d24a6a58995e67cb5eb0814a39a26fbef55d",
    }
    if revision not in expected or digest != expected[revision]:
        raise ValueError("Unexpected WinUAE CPU trace with disk observer")


def reads(lines):
    header = None
    words = []
    for line in lines:
        tag, *fields = line.split()
        if tag == "START":
            if header is not None:
                yield header, words
            tick, track, count, address = fields
            header = int(tick), int(track), int(count), int(address, 16)
            words = []
        elif tag == "RAM" and header is not None:
            tick, address, data = fields
            if len(data) != 4 or not 0 <= int(data, 16) <= 65535:
                raise ValueError(f"Bad DMA data {line}")
            words.append((int(tick), int(address, 16), int(data, 16)))
        else:
            raise ValueError(f"Unexpected DMA sample {line}")
    if header is not None:
        yield header, words


def compare(name, expected, actual):
    """No alignment or padding. Retired length can differ from DSKLEN."""
    exact = total = paired = 0
    starts = targets = lengths = 0
    misses = [0, 0, 0]
    for n, (ref, got) in enumerate(zip_longest(reads(expected), reads(actual)), 1):
        total = n
        if ref is None or got is None:
            print(
                name,
                "unpaired block",
                n,
                "missing",
                name if ref is None else "candidate",
            )
            continue
        header, words = ref
        candidate, writes = got
        starts += header[0] == candidate[0]
        targets += header[1:] == candidate[1:]
        lengths += len(words) == len(writes)
        paired += min(len(words), len(writes))
        if ref == got:
            exact += 1
            continue
        if header != candidate:
            print(name, "block", n, "start", header, "candidate", candidate)
        if len(words) != len(writes):
            print(name, "block", n, "writes", len(words), "candidate", len(writes))
        for col, label in enumerate(("tick", "address", "data")):
            first = None
            count = 0
            for i, (a, b) in enumerate(zip(words, writes), 1):
                if a[col] != b[col]:
                    count += 1
                    if first is None:
                        first = i, a[col], b[col]
            if count:
                misses[col] += count
                print(
                    name,
                    "block",
                    n,
                    label,
                    count,
                    "first (word, ref, candidate)",
                    first,
                )
    if not total:
        raise ValueError("Missing DMA blocks")
    print(
        name,
        "exact blocks",
        exact,
        "of",
        total,
        "matching start ticks, track/length/destination, retired lengths",
        starts,
        targets,
        lengths,
        "paired writes",
        paired,
        "tick/address/data differences",
        *misses,
    )
    return exact != total
