// SPDX-License-Identifier: GPL-3.0-only
// Included only in the private FS-UAE 3.2.35 reference build.
// Sample live registers without invoking MakeSR or performing guest reads.
#include <stdint.h>
#include "disk.h"
static uint32_t dispatches;
static bool complete;

// Replay the mouse and joystick subset of rumiga.input-recording.v1 at field boundaries.
// JOYSET takes absolute counter values. X and Y wrap independently.
static void rumiga_input(uint32_t frame)
{
    static const char *path = getenv("RUMIGA_MOUSE_INPUT");
    if (!path) return;
    static FILE *input = fopen(path, "r");
    static unsigned next;
    static char action[8];
    static int x, y;
    if (!input) abort();
    if (frame == 1) {
        char header[64];
        if (!fgets(header, sizeof header, input)
            || strcmp(header, "rumiga.input-recording.v1\n")) abort();
    }
    while (true) {
        if (!next) {
            int read = fscanf(input, "%u %7s %d %d", &next, action, &x, &y);
            if (read == EOF && feof(input) && frame > 1) return;
            if (read != 4 || next < frame) abort();
        }
        if (complete) abort();
        if (next != frame) return;
        if (!strcmp(action, "mouse")) {
            uint16_t pos = JOYGET(0);
            JOYSET(0, uint8_t(pos + x) | (uint8_t((pos >> 8) + y) << 8));
        } else if (!strcmp(action, "buttons")) {
            if (!inputdevice_uaelib("JOY1_FIRE_BUTTON", x, 1, false)
                || !inputdevice_uaelib("JOY1_2ND_BUTTON", y, 1, false)) abort();
        } else if (!strcmp(action, "stick")) {
            static const char *directions[] = {
                "JOY2_LEFT", "JOY2_RIGHT", "JOY2_UP", "JOY2_DOWN"
            };
            if (x < 0 || x > 15 || (y != 0 && y != 1)) abort();
            for (int bit = 0; bit < 4; ++bit)
                if (!inputdevice_uaelib(directions[bit], (x >> bit) & 1, 1, false)) abort();
            if (!inputdevice_uaelib("JOY2_FIRE_BUTTON", y, 1, false)) abort();
        } else abort();
        next = 0;
    }
}

extern "C" int rumiga_sample(uint32_t frame)
{
    if (complete) return 1;
    static const char *fields = getenv("RUMIGA_FIELDS");
    static const unsigned limit = fields ? strtoul(fields, nullptr, 10) : 1200;
    complete = frame == limit;
    static FILE *out = fopen(getenv("RUMIGA_TRACE"), "wb");
    static_assert(sizeof(unsigned long) == 8, "need a 64-bit cycle counter");
    if (!out || !currprefs.cpu_cycle_exact
        || (currprefs.cpu_model != 68000 && currprefs.cpu_model != 68020))
        abort();

    const uint32_t sr = (regs.t1 << 15) | (regs.t0 << 14) | (regs.s << 13)
        | (regs.m << 12) | (regs.intmask << 8) | (GET_XFLG() << 4)
        | (GET_NFLG() << 3) | (GET_ZFLG() << 2) | (GET_VFLG() << 1) | GET_CFLG();
    uint32_t row[29] = {};
    row[0] = frame;
    row[1] = dispatches;
    row[2] = m68k_getpc();
    row[3] = currprefs.cpu_model == 68020 ? regs.irc : regs.ir;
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
    if (frame) {
        char key[40];
        snprintf(key, sizeof key, "RUMIGA_DF0_AT_%u", frame);
        if (const char *image = getenv(key)) {
            if (*image) disk_insert_force(0, image, false);
            else disk_eject(0);
        }
        rumiga_input(frame);
    }
    return complete;
}

static void rumiga_dispatch()
{
    rumiga_sample(0);
    ++dispatches;
}
