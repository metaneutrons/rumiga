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
    // NTSC shows lines 21 to 262. Pad its raster with black lines at the end.
    const bool pal = beamcon0 & 0x20;
    const int height = pal ? raster_height : 484;
    if (frame != ++previous || framecnt || !b.bufmem || b.pixbytes != 4
        || b.outwidth != raster_width || b.outheight != height
        || b.rowbytes < raster_width * 4
        || b.xoffset != 92 * 4 || b.yoffset != (pal ? 26 : 21) * 2
        || (!bgra && !rgba) || xgreencolors[255] != 0xff00) {
        fprintf(stderr, "Unexpected FS-UAE raster at field %u after %u, %dx%d at %d,%d\n",
                frame, previous - 1, b.outwidth, b.outheight, b.xoffset, b.yoffset);
        abort();
    }

    static uint8_t raster[raster_height][raster_width * 4];
    for (int y = 0; y < raster_height; ++y) {
        if (y < height) memcpy(raster[y], b.bufmem + y * b.rowbytes, sizeof raster[y]);
        else memset(raster[y], 0, sizeof raster[y]);
    }
    // Bit 31 marks a picture woven from two fields.
    rumiga_rgb565(frame | uint32_t(interlace_seen > 0) << 31, raster[0], sizeof raster[0], bgra);
    notice_screen_contents_lost();
}
