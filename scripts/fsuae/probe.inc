// SPDX-License-Identifier: GPL-3.0-only
#include "rumiga-common.inc"
#include "xwin.h"
#include "drawing.h"

// FS-UAE rotates host buffers. Force the next field to redraw unchanged
// lines too, so no result depends on which buffer the host returns.
void rumiga_pixels(uint32_t frame)
{
    if (!pixel_mode) return;
    static uint32_t previous;
    const auto &b = gfxvidinfo.drawbuffer;
    const bool bgra = xredcolors[255] == 0xff0000 && xbluecolors[255] == 0xff;
    const bool rgba = xredcolors[255] == 0xff && xbluecolors[255] == 0xff0000;
    if (frame != ++previous || framecnt || !b.bufmem || b.pixbytes != 4
        || b.outwidth != raster_width || b.outheight != raster_height
        || b.rowbytes < raster_width * 4
        || b.xoffset != 92 * 4 || b.yoffset != 26 * 2
        || (!bgra && !rgba) || xgreencolors[255] != 0xff00) abort();

    rumiga_rgb565(frame, b.bufmem, b.rowbytes, bgra);
    notice_screen_contents_lost();
}
