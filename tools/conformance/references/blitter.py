"""Cold PAL OCS blitter programs and transfer probes."""

import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import dma
import winuae

EXAMPLE = "blitter"
UNITS = ("blitter", "custom")
FS_EVENT = "D"
FS_DETAIL = {"start", "init", "A"}


def programs():
    for line in (HERE.parent / "roms/blitter.txt").read_text().splitlines():
        name, *words = line.split()
        yield name, winuae.expand(words)


def observe_fs(src):
    unit = src / "blitter.cpp"
    body = unit.read_text()
    for key, event, ptr, val in [
        ("void do_blitter (int hpos, int copper)\n{", "start", "bltapt", "copper"),
        (
            "static void do_blitter2 (int hpos, int copper)\n{",
            "init",
            "bltapt",
            "copper",
        ),
        ("addr = bltapt;", "A", "addr", "dat"),
        ("chipmem_wput_indirect (addr, w);", "D", "addr", "w"),
        (
            "chipmem_wput_indirect (bltdpt, blt_info.bltddat);",
            "D",
            "bltdpt",
            "blt_info.bltddat",
        ),
    ]:
        if body.count(key) != 1:
            raise ValueError(f"Unknown FS-UAE blitter hook {key}")
        body = body.replace(
            key,
            key
            + r"""
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu EVENT %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)PTR,(unsigned)VAL);
            fclose(sink);
        }
""".replace("EVENT", event)
            .replace("PTR", ptr)
            .replace("VAL", val),
        )
    unit.write_text(body)


def observe(name, src):
    if name == "custom":
        key = "generate_dma_requests();"
        if src.count(key) != 1:
            raise ValueError("Unknown blitter status tap")
        return src.replace(
            key,
            key
            + r"""
    if (get_cycles() > 0) {
        static unsigned prev;
        unsigned pins = (blit_busy(true) ? 0x4000 : 0) | (blt_info.blitzero ? 0x2000 : 0) | (intreq & 0x40);
        if (pins!=prev) {
            fprintf(stderr,"DMA %llu pins %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),pins);
            prev=pins;
        }
    }
""",
        )
    for key, ch, ptr, val in [
        ("chipmem_wput_indirect(addr, w);", "D", "addr", "w"),
        (
            "blt_info.bltcdat = chipmem_wget_indirect(blt_info.bltcpt);\n\t\t\tregs.chipset_latch_rw = blt_info.bltcdat;",
            "C",
            "blt_info.bltcpt",
            "blt_info.bltcdat",
        ),
        *(
            (
                f"blt_info.blt{channel}dat = dat = chipmem_wget_indirect(pt);",
                channel.upper(),
                "pt",
                "dat",
            )
            for channel in "abc"
        ),
    ]:
        if src.count(key) != 1:
            raise ValueError(f"Unknown {name} transfer {key}")
        src = src.replace(
            key,
            key
            + f'\nfprintf(stderr,"DMA %llu {ch} %x %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned){ptr},(unsigned){val});\n',
        )
    return src


if __name__ == "__main__":
    sys.exit(dma.main(sys.modules[__name__]))
