# SPDX-License-Identifier: GPL-3.0-only
"""Build a local FS-UAE reference from a verified upstream tarball. No install.

The build adds WinUAE's rules for reads from empty address space."""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "uae"))
import audio  # noqa: E402

PROBES = {"rumiga-common.inc": HERE.parent / "uae/probe.inc", "rumiga.inc": HERE / "probe.inc",
          "rumiga-audio.inc": HERE.parent / "uae/audio.inc"}
OUT = HERE.parents[1] / "target/uae"
VERSION = "3.2.35"
SHA256 = "f3d3cb8d3df34b0b0125c45a5a3e187ff71050be5dc8455cc4505c0380269117"


def replace_once(path, anchor, replacement):
    source = path.read_text()
    if source.count(anchor) != 1:
        raise ValueError(f"Unexpected source location in {path}")
    path.write_text(source.replace(anchor, replacement))


def insert(path, anchor, text):
    replace_once(path, anchor, text + anchor)


def enable_fetch_control(custom):
    # Keep the vertical limit. Advance existing bitplane reads at every
    # cycle-exact callback, before later Chip RAM writes become visible.
    replace_once(custom, "if ((line_cyclebased || blitter_dangerous_bpl) && vpos < current_maxvpos ())",
                 "if (vpos < current_maxvpos ())")


def apply_rom_open_bus(memory, expansion):
    # WinUAE 07491870 memory.cpp dummy_get_safe and expansion.cpp
    # expamem_init_clear_zero. FS-UAE 3.2.35 predates both rules.
    condition = ("\tif ((currprefs.cpu_model <= 68010) || (currprefs.cpu_model == 68020 && "
                 "(currprefs.chipset_mask & CSMASK_AGA) && currprefs.address_space_24)) {\n")
    replace_once(memory, condition + "\t\tif (size == 4) {", condition +
                 "\t\tif (get_mem_bank(m68k_getpc()).flags & ABFLAG_ROM)\n\t\t\treturn 0;\n"
                 "\t\tif (size == 4) {")
    replace_once(expansion, "{\n\tmap_banks(&dummy_bank, 0xe8, 1, 0);",
                 "{\n\texpamem_init_clear ();\n\texpamem_bank_current = NULL;\n"
                 "\tmap_banks(currprefs.cpu_model < 68020 ? &dummy_bank : &expamem_bank, 0xe8, 1, 0);")


def apply_paula_rules(source):
    # WinUAE 07491870 audio.cpp AUDxPER and audio_state_channel2. A zero period
    # counts 65,536 colour clocks, not UINT_MAX cycles. A period modulator raises
    # one interrupt per block, not a second one at the end of the same word.
    replace_once(source, "\tif (per == 0)\n\t\tper = PERIOD_MAX - 1;",
                 "\tif (per == 0)\n\t\tper = 65536 * CYCLE_UNIT;")
    replace_once(source, "\t\t\tif (cdp->intreq2 && audap)\n\t\t\t\tsetirq (nr, 21);",
                 "\t\t\tif (cdp->intreq2 && audap) {\n\t\t\t\tsetirq (nr, 21);\n"
                 "\t\t\t\tcdp->intreq2 = 0;\n\t\t\t}")
    replace_once(source, "\t\tcdp->intreq2 = 0;\n\t\tcdp->pbufldl = true;\n\t\tcdp->state = 2;",
                 "\t\tif (chan_ena && napnav)\n\t\t\tcdp->intreq2 = 0;\n"
                 "\t\tcdp->pbufldl = true;\n\t\tcdp->state = 2;")


def disable_expansion_clock(source):
    # FS-UAE overrides rtc=none on an A500 with extra memory. Its clock
    # returns the time of the host, which would differ on every run.
    replace_once(source, "\t\tif (p->bogomem_size || p->chipmem_size > 0x80000 || p->fastmem_size)\n"
                 "\t\t\tp->cs_rtc = 1;\n\t\tp->cs_ciatodbug = true;\n\t\tbreak;\n"
                 "\tcase CP_A500P:", "\t\tp->cs_ciatodbug = true;\n\t\tbreak;\n\tcase CP_A500P:")


def apply_long_line_edge(custom):
    # WinUAE 07491870 drives Denise from one continuous clock. FS-UAE moves a
    # colour change behind HSYNC to the previous line by the length of the new
    # one. NTSC lines differ in length, so add the length of the previous line.
    replace_once(custom, "\tmaxhpos = maxhpos_short + lol;",
                 "\tmaxhpos_previous = maxhpos;\n\tmaxhpos = maxhpos_short + lol;")
    replace_once(custom, "int maxhpos_short = MAXHPOS_PAL;",
                 "int maxhpos_short = MAXHPOS_PAL;\nstatic int maxhpos_previous = MAXHPOS_PAL;")
    replace_once(custom, "linepos = (hpos + maxhpos) * 2 + extrahpos;",
                 "linepos = (hpos + maxhpos_previous) * 2 + extrahpos;")


def enable_blitter_control(source):
    # Isolate WinUAE 07491870's AGA completion delay in FS-UAE 3.2.35.
    # Do not change D arbitration, BZERO or the Copper.
    blitter = source / "blitter.cpp"
    replace_once(blitter, "int blit_interrupt;\n",
                 "int blit_interrupt;\nunsigned long aga_busy_until;\n")
    replace_once(blitter, "\tsend_interrupt (6, 4 * CYCLE_UNIT);",
                 "\tint tail = !done && !blit_nod && !blitline && (currprefs.chipset_mask & CSMASK_AGA)\n"
                 "\t\t? 2 * CYCLE_UNIT : 0;\n"
                 "\taga_busy_until = tail ? get_cycles () + tail : 0;\n"
                 "\tsend_interrupt (6, 4 * CYCLE_UNIT + tail);")
    # DMACONR still returns busy when the read coincides with completion.
    replace_once(source / "custom.cpp", "\tdmacon |= ((blit_interrupt ||",
                 "\textern unsigned long aga_busy_until;\n"
                 "\tdmacon |= (((blit_interrupt && get_cycles () > aga_busy_until) ||")


def build_root(output, fetch_control, blitter_control=False):
    if blitter_control:
        if fetch_control:
            raise ValueError("Select one FS-UAE control at a time")
        return output / "blitter-control"
    return output / "fetch-control" if fetch_control else output


def build(archive, *, fetch_control=False, blitter_control=False):
    if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA256:
        raise ValueError(f"Expected FS-UAE {VERSION} archive with SHA-256 {SHA256}")
    if sys.byteorder != "little":
        raise RuntimeError("The reference writer requires a little-endian host")
    root = build_root(OUT, fetch_control, blitter_control)
    root.mkdir(parents=True, exist_ok=True)
    source = root / f"fs-uae-{VERSION}"
    if source.exists():
        raise FileExistsError(f"Move the previous reference build aside first: {source}")
    with tarfile.open(archive) as release:
        release.extractall(root, filter="data")
    if fetch_control:
        enable_fetch_control(source / "src/custom.cpp")
    if blitter_control:
        enable_blitter_control(source / "src")
    apply_rom_open_bus(source / "src/memory.cpp", source / "src/expansion.cpp")
    apply_paula_rules(source / "src/audio.cpp")
    disable_expansion_clock(source / "src/cfgfile.cpp")
    apply_long_line_edge(source / "src/custom.cpp")
    cpu = source / "src/newcpu.cpp"
    for name, probe in PROBES.items():
        shutil.copyfile(probe, source / "src" / name)
    insert(cpu, "#ifndef CPUEMU_11\n\nstatic void m68k_run_1 (void)", '#include "rumiga.inc"\n')
    insert(cpu, "r->opcode = r->ir;\n\n#if DEBUG_CD32CDTVIO", "rumiga_dispatch();\n                ")
    # m68k_run_2ce takes its opcode from IRC, unlike the 68000 IR.
    insert(cpu, "r->opcode = regs.irc;\n#if 0\n\t\t\t\tprevopcode = r->opcode;",
           "rumiga_dispatch();\n\t\t\t\t")
    insert(source / "src/fs-uae/main.c", "fs_uae_record_frame(g_fs_uae_frame);", """
    extern int rumiga_sample(unsigned int);
    if (rumiga_sample(g_fs_uae_frame)) fs_emu_quit();
    """)
    # The input callback runs before redraw. Sample the finished Amiga image
    # before framewait hands the buffer to the host.
    insert(source / "src/custom.cpp", "bool frameok = framewait ();", """
    extern void rumiga_pixels(unsigned int);
    rumiga_pixels(g_uae_vsync_counter);
    """)
    audio.instrument(insert, source / "src/audio.cpp", "FS-UAE")
    env = os.environ.copy()
    make = ["make", "-j8"]
    if sys.platform == "darwin":
        def brew(package):
            return subprocess.check_output(["brew", "--prefix", package], text=True).strip()
        gettext, sdl = brew("gettext"), brew("sdl2")
        env.update(PATH=f"{gettext}/bin:{env['PATH']}",
                   CPPFLAGS=f"-I{gettext}/include", LDFLAGS=f"-L{gettext}/lib",
                   CFLAGS="-O1", CXXFLAGS="-O1 -Wno-c++11-narrowing")
        make.extend([f"CC=clang -I{sdl}/include/SDL2", f"CXX=clang++ -I{sdl}/include/SDL2"])
    (source / "gen").mkdir(exist_ok=True)
    for command in (["./configure", f"--prefix={root}/local", "--disable-jit", "--disable-jit-fpu"], make):
        subprocess.run(command, cwd=source, env=env, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    controls = parser.add_mutually_exclusive_group()
    controls.add_argument("--blitter-control", action="store_true",
                          help="build a separate FS-UAE control with delayed AGA BBUSY and IRQ")
    controls.add_argument("--fetch-control", action="store_true",
                          help="build a separate FS-UAE control with per-cycle bitplane updates")
    options = parser.parse_args()
    build(options.archive, fetch_control=options.fetch_control, blitter_control=options.blitter_control)
