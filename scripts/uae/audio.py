# SPDX-License-Identifier: GPL-3.0-only
"""Hook the Paula state machine shared by FS-UAE and WinUAE."""

DEFINES = {
    "FS-UAE": ("c", "c.vol", "c.vol"),
    # WinUAE latches AUDxVOL when the period counter reloads.
    "WinUAE": ("c.data", "c.data.audvol", "c.data.mixvol"),
}
DATA_END = {
    "FS-UAE": "\tcdp->dat_written = false;\n}\nvoid AUDxDAT (int nr, uae_u16 v)\n",
    "WinUAE": "\tcdp->dat_written = false;\n}\n\nvoid AUDxDAT(int nr, uae_u16 v, uaecptr addr)",
}


def instrument(insert, source, emulator):
    names = ("RUMIGA_CHANNEL", "RUMIGA_VOLUME", "RUMIGA_OUTPUT_VOLUME")
    defines = "".join(f"#define {name} {value}\n" for name, value in zip(names, DEFINES[emulator]))
    insert(source, "void audio_state_machine (void)\n{", defines + '#include "rumiga-audio.inc"\n')
    # Period events inside update_audio happen before the current cycle.
    insert(source, "\t}\nend:\n\tlast_cycles = get_cycles () - n_cycles;", "\t\trumiga_audio(n_cycles);\n")
    for anchor in ("\tschedule_audio ();\n\tevents_schedule ();\n}\n\nvoid audio_reset (void)",
                   DATA_END[emulator],
                   '#if DEBUG_AUDIO > 0\n\tif (debugchannel (nr))\n\t\twrite_log (_T("AUD%dVOL',
                   "\tif ((prevcon & 0xff) != (adkcon & 0xff)) {"):
        insert(source, anchor, "\trumiga_audio(0);\n")
