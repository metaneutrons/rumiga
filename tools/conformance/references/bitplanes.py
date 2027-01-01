"""Cold PAL OCS playfield DMA probes."""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import dma

EXAMPLE = "bitplanes"
UNITS = ("custom", "blitter")
FS_EVENT = "fetch"
FS_DETAIL = frozenset()


def programs(suite=EXAMPLE):
    for line in (HERE.parent / f"roms/{suite}.txt").read_text().splitlines():
        name, pad, words = line.split(" ", 2)
        head, tail = words.split(" / ")
        yield name, head + " " + "4e71 " * int(pad) + tail


def observe_fs(src):
    unit = src / "custom.cpp"
    body = unit.read_text()
    for key, plane, ptr, data in [
        ("fetched[nr] = chipmem_wget_indirect (p);", "nr", "p", "fetched[nr]"),
        (
            "fetchval = do_get_mem_word (real_pt);",
            "plane",
            "(bplpt[plane] - 2 * (nwords + 1))",
            "fetchval",
        ),
    ]:
        if body.count(key) != 1:
            raise ValueError(f"Unknown FS-UAE bitplane hook {key}")
        body = body.replace(
            key,
            key
            + r"""
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(PLANE+1),(unsigned)(PTR & 0x7fffe),(unsigned)WORD);
            fclose(sink);
        }
""".replace("PLANE", plane)
            .replace("PTR", ptr)
            .replace("WORD", data),
        )
    unit.write_text(body)


def observe(name, src):
    if name == "blitter":
        key = "chipmem_wput_indirect(addr, w);"
        if src.count(key) != 1:
            raise ValueError("Unknown blitter hook")
        return src.replace(
            key,
            key
            + r"""
        fprintf(stderr,"DMA %llu D %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),addr & 0x7fffe,w);
""",
        )
    for key, fmt, args in [
        ("rga->bpldat = bpl | (domod ? 8 : 0);", "select %x %x", "plane,domod"),
        ("r->bplmod = mod;", "grant %x %x %x", "bpl+1,bplpt[bpl]&0x7fffe,mod&0xffff"),
        (
            "write_drga_dat_bpl16(r->reg, pt, dat);",
            "fetch %x %x %x",
            "num+1,pt&0x7fffe,dat",
        ),
        (
            "static void custom_wput_copper(uaecptr pt, uaecptr addr, uae_u32 value, int noget)\n{",
            "move %x %x",
            "addr & 0x1fe,value",
        ),
    ]:
        if src.count(key) != 1:
            raise ValueError(f"Unknown {name} transfer {key}")
        src = src.replace(
            key,
            key
            + f'\nfprintf(stderr,"DMA %llu {fmt}\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),{args});\n',
        )
    return src


if __name__ == "__main__":
    sys.exit(dma.main(sys.modules[__name__]))
