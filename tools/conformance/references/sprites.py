"""OCS sprite bus, collision latch and unfiltered field probes."""

import sys
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import bitplanes
import denise
import disk
import dma

EXAMPLE = "sprites"
UNITS = ("custom",)
FS_EVENT = "fetch"
FS_DETAIL = frozenset()


def programs():
    return bitplanes.programs(EXAMPLE)


def observe_fs(src):
    unit = src / "custom.cpp"
    body = unit.read_text()
    key = "data = last_custom_value1 = chipmem_wget_indirect (s->pt);"
    if body.count(key) != 1:
        raise ValueError("Unexpected FS-UAE sprite fetch")
    unit.write_text(
        body.replace(
            key,
            key
            + r"""
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            unsigned reg = 0x140 + (s-spr)*8 + mode*4 + cycle*2;
            fprintf(sink,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),reg,(unsigned)(s->pt&0x7fffe),(unsigned)data);
            fclose(sink);
        }
""",
        )
    )
    denise.video(src)


def observe(_name, source):
    for key, kind, args in [
        ("rga->sprdat = dat;", "select", "reg,0,0"),
        ("write_rga_update(r, &s->pt);\n\t\t\t}", "grant", "r->reg,s->pt&0x7fffe,0"),
        ("regs.chipset_latch_rw = sdat;", "fetch", "r->reg,pt&0x7fffe,sdat"),
    ]:
        if source.count(key) != 1:
            raise ValueError((key, source.count(key)))
        line = (
            'fprintf(stderr,"DMA %llu '
            + kind
            + ' %x %x %x\\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),'
            + args
            + ");\n"
        )
        source = source.replace(key, line + key)
    return source


def collisions(name, ref, rows, cpu):
    # Compare both guest reads even if the earlier dispatch times diverge.
    return disk.verdict(
        name, ref + " CLXDAT", rows[-1].split()[6:8], cpu[-1].split()[6:8]
    )


def compare(run, tmp, probe, fs):
    record = run.record
    config = record.write_config
    settings = record.check_settings

    def full(*args):
        path = config(*args)
        with path.open("a") as out:
            out.write("uae_collision_level = full\n")
        return path

    def verify(root, *args):
        settings(root, *args)
        if (
            "collision_level=full"
            not in (root / "logs/debug.uae").read_text().splitlines()
        ):
            raise ValueError("FS-UAE did not enable full collisions")

    with (
        patch.object(record, "write_config", full),
        patch.object(record, "check_settings", verify),
    ):
        # The DMA observer replaces the executable for its own captures.
        with patch.object(run, "BINARY", run.BINARY):
            result = dma.compare(run, tmp, probe, fs, collisions)
        return result | denise.compare(run, tmp, fs, EXAMPLE)


if __name__ == "__main__":
    sys.exit(dma.main(sys.modules[__name__], compare))
