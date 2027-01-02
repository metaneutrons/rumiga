"""Stock Workbench disk starts and accepted writes, in recorded order."""

import os
from unittest.mock import patch
from uae import call, source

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
    call("boot.verify_dispatches", revision=revision, digest=digest)


def reads(lines):
    rows = call("boot.reads", lines=source(lines))
    for header, words in rows:
        yield tuple(header), [tuple(word) for word in words]


def compare(name, expected, actual):
    """No alignment or padding. Retired length can differ from DSKLEN."""
    return call(
        "boot.blocks_compare",
        name=name,
        expected=source(expected),
        actual=source(actual),
    )
