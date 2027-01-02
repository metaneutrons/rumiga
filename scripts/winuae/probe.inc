// SPDX-License-Identifier: GPL-3.0-only
// Included in newcpu.cpp in the private Unix build only.
#include "rumiga-common.inc"
#include "xwin.h"

static uint32_t sampled;
static bool dispatched;

static void rumiga_ce_dispatch()
{
    dispatched = true;
    rumiga_dispatch();
}

void rumiga_boundary(uint32_t field)
{
    if (complete) return;
    const auto &p = currprefs;
    const char *model = getenv("RUMIGA_MODEL");
    const bool aga = model && !strcmp(model, "A1200");
    const bool ecs = model && !strcmp(model, "A600");
    const unsigned enhanced = CSMASK_ECS_AGNUS | CSMASK_ECS_DENISE;
    const unsigned chipset = aga ? CSMASK_AGA | enhanced : ecs ? enhanced : CSMASK_OCS;
    const int profile = aga ? CP_A1200 : ecs ? CP_A600 : CP_A500;
    const unsigned chip_kib = aga ? 2048 : ecs ? 1024 : 512;
    if (!dispatched || field != ++sampled || vpos != 0 || p.ntscmode
        || (!aga && !ecs && (!model || strcmp(model, "A500")))
        || p.cpu_model != (aga ? 68020 : 68000) || !p.address_space_24
        || p.fpu_model || p.mmu_model || p.cachesize || p.m68k_speed
        || !p.cpu_cycle_exact || !p.cpu_memory_cycle_exact || !p.blitter_cycle_exact
        || p.chipset_mask != chipset || p.cs_compatible != profile
        || p.chipmem.size != chip_kib * 1024 || p.bogomem.size
        || p.fastmem[0].size || p.z3fastmem[0].size || p.nr_floppies != 1
        || p.floppy_speed != 100 || p.seed != 34952 || (field == 1 && disk_empty(0))) {
        fprintf(stderr, "Unexpected WinUAE field %u at VPOS %d, CPU %d, chipset %u, profile %d, "
                "CE %d/%d/%d, RAM %u/%u/%u, drives %d\n", field, vpos, p.cpu_model,
                p.chipset_mask, p.cs_compatible, p.cpu_cycle_exact, p.cpu_memory_cycle_exact,
                p.blitter_cycle_exact, p.chipmem.size, p.bogomem.size, p.fastmem[0].size, p.nr_floppies);
        abort();
    }
    const bool done = rumiga_sample(field);
    char key[40];
    snprintf(key, sizeof key, "RUMIGA_DF0_AT_%u", field);
    if (const char *image = getenv(key)) {
        if (bool(disk_empty(0)) != !*image) {
            fprintf(stderr, "DF0 change failed at field %u\n", field);
            abort();
        }
    }
    if (done && !pixel_mode) uae_quit();
}

// Denise can present again without an Agnus rollover during a mode change.
// Ignore the initial presentation and repeats, never a missing hardware field.
void rumiga_video(uint32_t field)
{
    static uint32_t previous;
    if (!pixel_mode || field == previous) return;
    const auto &ad = adisplays[0];
    const auto &b = ad.gfxvidinfo.drawbuffer;
    // Broadcast overscan, hires, line doubling, no automatic centering.
    // drawing.cpp reports the vertical origin in doubled rows. PAL
    // VSYNC resets the linear counter on line 3. Keep VPOS 26 at
    // row zero even while WinUAE is measuring the display geometry.
    constexpr int left = 2, first_row = (26 - 3) * 2;
    static_assert(left + raster_width <= 756 && first_row - 44 + raster_height <= 576);
    if (field != previous + 1 || field != sampled || ad.framecnt || ad.picasso_on
        || !b.bufmem || b.pixbytes != 4 || b.rowbytes < b.outwidth * 4
        || b.width_allocated < b.outwidth || b.height_allocated < b.outheight
        || b.outwidth != ((currprefs.chipset_mask & CSMASK_ECS_AGNUS) ? 760 : 756)
        || (b.outheight != 576 && b.outheight != 578)
        || b.xoffset != 224 || (b.yoffset != 44 && b.yoffset != 46)
        || minfirstline != 25 || (xredcolors[255] & 0xffffff) != 0xff0000
        || (xgreencolors[255] & 0xffffff) != 0xff00 || (xbluecolors[255] & 0xffffff) != 0xff) {
        fprintf(stderr, "Unexpected WinUAE raster at field %u after %u, sampled %u, "
                "%dx%d at %d,%d, first line %d\n", field, previous, sampled,
                b.outwidth, b.outheight, b.xoffset, b.yoffset, minfirstline);
        abort();
    }
    previous = field;
    const int top = first_row - b.yoffset;
    rumiga_rgb565(field, b.bufmem + top * b.rowbytes + left * 4, b.rowbytes, true);
    if (complete) uae_quit();
}
