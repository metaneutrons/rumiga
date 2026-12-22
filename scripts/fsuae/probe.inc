// SPDX-License-Identifier: GPL-3.0-only
// Included only in the private FS-UAE 3.2.35 reference build.
// Sample live registers without invoking MakeSR or performing guest reads.
#include <stdint.h>
static uint32_t dispatches;
static bool complete;

extern "C" void rumiga_sample(uint32_t frame)
{
    if (complete) return;
    complete = frame == 1200;
    static FILE *out = fopen(getenv("RUMIGA_TRACE"), "wb");
    static_assert(sizeof(unsigned long) == 8, "need a 64-bit cycle counter");
    if (!out || !currprefs.cpu_cycle_exact || currprefs.cpu_model != 68000)
        abort();

    const uint32_t sr = (regs.t1 << 15) | (regs.t0 << 14) | (regs.s << 13)
        | (regs.m << 12) | (regs.intmask << 8) | (GET_XFLG() << 4)
        | (GET_NFLG() << 3) | (GET_ZFLG() << 2) | (GET_VFLG() << 1) | GET_CFLG();
    uint32_t row[29] = {};
    row[0] = frame;
    row[1] = dispatches;
    row[2] = m68k_getpc();
    row[3] = regs.ir;
    row[4] = sr;
    row[5] = get_cycles() / (CYCLE_UNIT / 2);
    row[6] = vpos;
    row[7] = intena;
    row[8] = intreq;
    row[9] = dmacon;
    row[10] = get_copper_address(1);
    row[11] = get_copper_address(2);
    row[12] = get_copper_address(-1);
    for (int i = 0; i < 16; ++i)
        row[13+i] = regs.regs[i];
    if (fwrite(row, sizeof(row), 1, out) != 1 || (frame && fflush(out)))
        abort();
}

static void rumiga_dispatch()
{
    rumiga_sample(0);
    ++dispatches;
}
