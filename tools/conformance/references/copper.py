"""Cold PAL Copper lists. Compare CPU dispatches and bus activity."""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import dma

EXAMPLE = "copper"
UNITS = ("custom",)
FS_EVENT = "move"
FS_DETAIL = frozenset()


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
            f'\nfprintf(stderr,"DMA %llu {event} %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)({expr}));\n'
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
    if (getenv("RUMIGA_DMA_LOG")) {
        FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
        if (!sink) abort();
        fprintf(sink,"DMA %llu move %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(((addr & 0x1fe)<<16)|value));
        fclose(sink);
    }
""",
        )
    )


if __name__ == "__main__":
    sys.exit(dma.main(sys.modules[__name__]))
