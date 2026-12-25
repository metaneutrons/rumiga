// SPDX-License-Identifier: GPL-3.0-only
// Included in audio.cpp in the private FS-UAE and WinUAE reference builds only.
// Writes one row for each change of a Paula channel, stamped with the clock
// at which the state machine made it: { base clock, channel | sample << 8 |
// AUDxVOL << 16 | output volume << 24 }. The sample is zero while ADKCON
// uses the channel as a modulator.
#include <stdint.h>

static void rumiga_audio(uint32_t remaining)
{
    static const char *path = getenv("RUMIGA_AUDIO");
    if (!path) return;
    static FILE *out = fopen(path, "wb");
    static uint32_t last[4];
    if (!out) abort();
    for (uint32_t nr = 0; nr < 4; ++nr) {
        const auto &c = audio_channel[nr];
        const uint32_t level = nr | uint32_t(uint8_t(RUMIGA_CHANNEL.current_sample
                                                    & RUMIGA_CHANNEL.adk_mask)) << 8
            | uint32_t(RUMIGA_VOLUME) << 16 | uint32_t(RUMIGA_OUTPUT_VOLUME) << 24;
        if (level == (last[nr] | nr)) continue;
        last[nr] = level;
        const uint32_t row[2] = {
            uint32_t((get_cycles() - remaining) / (CYCLE_UNIT / 2)), level
        };
        if (fwrite(row, sizeof row, 1, out) != 1) abort();
    }
}
