use super::AudioEmulator;
use super::util::insert_once;
use std::fmt::Write as FmtWrite;
use std::path::Path;

pub fn instrument(source: &Path, emulator: AudioEmulator) -> Result<(), String> {
    let (definitions, data_end) = match emulator {
        AudioEmulator::FsUae => (
            ["c", "c.vol", "c.vol"],
            "\tcdp->dat_written = false;\n}\nvoid AUDxDAT (int nr, uae_u16 v)\n",
        ),
        AudioEmulator::WinUae => (
            ["c.data", "c.data.audvol", "c.data.mixvol"],
            "\tcdp->dat_written = false;\n}\n\nvoid AUDxDAT(int nr, uae_u16 v, uaecptr addr)",
        ),
    };
    let names = ["RUMIGA_CHANNEL", "RUMIGA_VOLUME", "RUMIGA_OUTPUT_VOLUME"];
    let mut defines = String::new();
    for (name, value) in names.iter().zip(definitions) {
        writeln!(&mut defines, "#define {name} {value}").expect("String formatting is infallible");
    }
    insert_once(
        source,
        "void audio_state_machine (void)\n{",
        &format!("{defines}#include \"rumiga-audio.inc\"\n"),
    )?;
    insert_once(
        source,
        "\t}\nend:\n\tlast_cycles = get_cycles () - n_cycles;",
        "\t\trumiga_audio(n_cycles);\n",
    )?;
    let anchors = [
        "\tschedule_audio ();\n\tevents_schedule ();\n}\n\nvoid audio_reset (void)",
        data_end,
        "#if DEBUG_AUDIO > 0\n\tif (debugchannel (nr))\n\t\twrite_log (_T(\"AUD%dVOL",
        "\tif ((prevcon & 0xff) != (adkcon & 0xff)) {",
    ];
    for anchor in anchors {
        insert_once(source, anchor, "\trumiga_audio(0);\n")?;
    }
    Ok(())
}
