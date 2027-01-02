use super::trace::{check_pixels, check_trace, trace_environment};
use super::util::{
    canonical_file, checked_extract_tar, copy_file, ensure_little_endian, insert_once, read_text,
    replace_once, run_checked, run_with_timeout, sha256, write_text,
};
use super::{BuildPaths, Controls, Extra, FSUAE_SHA256, FSUAE_VERSION, Machine, Replay};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const BASE_MARKER: &str = ".rumiga-fsuae-base.sha256";
const BUILD_MARKER: &str = ".rumiga-fsuae-build.sha256";
const OBSERVER_MARKER: &str = ".rumiga-fsuae-observer.sha256";

fn control_root(output: &Path, controls: Controls) -> Result<PathBuf, String> {
    if controls.fetch && controls.blitter {
        return Err("Select one FS-UAE control at a time".into());
    }
    Ok(if controls.blitter {
        output.join("blitter-control")
    } else if controls.fetch {
        output.join("fetch-control")
    } else {
        output.to_path_buf()
    })
}

pub fn executable(root: &Path) -> PathBuf {
    root.join(format!("fs-uae-{FSUAE_VERSION}/fs-uae"))
}

pub fn build(
    archive: &Path,
    output: &Path,
    controls: Controls,
    paths: &BuildPaths,
) -> Result<PathBuf, String> {
    ensure_little_endian("The reference writer")?;
    if sha256(archive)? != FSUAE_SHA256 {
        return Err(format!(
            "Expected FS-UAE {FSUAE_VERSION} archive with SHA-256 {FSUAE_SHA256}"
        ));
    }
    let root = control_root(output, controls)?;
    fs::create_dir_all(&root).map_err(|error| format!("{}: {error}", root.display()))?;
    let source = root.join(format!("fs-uae-{FSUAE_VERSION}"));
    if source.exists() {
        return Err(format!(
            "Move the previous reference build aside first: {}",
            source.display()
        ));
    }
    checked_extract_tar(archive, &root, Some(&format!("fs-uae-{FSUAE_VERSION}")))?;
    apply_source_changes(&source, controls, paths)?;
    configure_and_build(&source, &root, 8)?;
    write_marker(&root, &source, BUILD_MARKER)?;
    Ok(root)
}

fn apply_source_changes(
    source: &Path,
    controls: Controls,
    paths: &BuildPaths,
) -> Result<(), String> {
    let src = source.join("src");
    if controls.fetch {
        enable_fetch_control(&src.join("custom.cpp"))?;
    }
    if controls.blitter {
        enable_blitter_control(&src)?;
    }
    apply_rom_open_bus(&src.join("memory.cpp"), &src.join("expansion.cpp"))?;
    apply_paula_rules(&src.join("audio.cpp"))?;
    disable_expansion_clock(&src.join("cfgfile.cpp"))?;
    apply_long_line_edge(&src.join("custom.cpp"))?;
    copy_probes(&src, paths)?;
    instrument_dispatch(&src, true)?;
    instrument_audio(&src.join("audio.cpp"))?;
    Ok(())
}

fn copy_probes(source: &Path, paths: &BuildPaths) -> Result<(), String> {
    let fs_probe = paths.root.join("scripts/fsuae/probe.inc");
    let probes = [
        ("rumiga-common.inc", paths.common_probe.as_path()),
        ("rumiga.inc", fs_probe.as_path()),
        ("rumiga-audio.inc", paths.fsuae_audio_probe.as_path()),
    ];
    for (name, probe) in probes {
        copy_file(probe, &source.join(name))?;
    }
    Ok(())
}

fn enable_fetch_control(custom: &Path) -> Result<(), String> {
    replace_once(
        custom,
        "if ((line_cyclebased || blitter_dangerous_bpl) && vpos < current_maxvpos ())",
        "if (vpos < current_maxvpos ())",
    )
}

fn apply_rom_open_bus(memory: &Path, expansion: &Path) -> Result<(), String> {
    let condition = "\tif ((currprefs.cpu_model <= 68010) || (currprefs.cpu_model == 68020 && \
                 (currprefs.chipset_mask & CSMASK_AGA) && currprefs.address_space_24)) {\n";
    replace_once(
        memory,
        &format!("{condition}\t\tif (size == 4) {{"),
        &format!(
            "{condition}\t\tif (get_mem_bank(m68k_getpc()).flags & ABFLAG_ROM)\n\t\t\treturn 0;\n\t\tif (size == 4) {{"
        ),
    )?;
    replace_once(
        expansion,
        "{\n\tmap_banks(&dummy_bank, 0xe8, 1, 0);",
        "{\n\texpamem_init_clear ();\n\texpamem_bank_current = NULL;\n\tmap_banks(currprefs.cpu_model < 68020 ? &dummy_bank : &expamem_bank, 0xe8, 1, 0);",
    )
}

fn apply_paula_rules(audio: &Path) -> Result<(), String> {
    replace_once(
        audio,
        "\tif (per == 0)\n\t\tper = PERIOD_MAX - 1;",
        "\tif (per == 0)\n\t\tper = 65536 * CYCLE_UNIT;",
    )?;
    replace_once(
        audio,
        "\t\t\tif (cdp->intreq2 && audap)\n\t\t\t\tsetirq (nr, 21);",
        "\t\t\tif (cdp->intreq2 && audap) {\n\t\t\t\tsetirq (nr, 21);\n\t\t\t\tcdp->intreq2 = 0;\n\t\t\t}",
    )?;
    replace_once(
        audio,
        "\t\tcdp->intreq2 = 0;\n\t\tcdp->pbufldl = true;\n\t\tcdp->state = 2;",
        "\t\tif (chan_ena && napnav)\n\t\t\tcdp->intreq2 = 0;\n\t\tcdp->pbufldl = true;\n\t\tcdp->state = 2;",
    )
}

fn disable_expansion_clock(source: &Path) -> Result<(), String> {
    replace_once(
        source,
        "\t\tif (p->bogomem_size || p->chipmem_size > 0x80000 || p->fastmem_size)\n\t\t\tp->cs_rtc = 1;\n\t\tp->cs_ciatodbug = true;\n\t\tbreak;\n\tcase CP_A500P:",
        "\t\tp->cs_ciatodbug = true;\n\t\tbreak;\n\tcase CP_A500P:",
    )
}

fn apply_long_line_edge(custom: &Path) -> Result<(), String> {
    replace_once(
        custom,
        "\tmaxhpos = maxhpos_short + lol;",
        "\tmaxhpos_previous = maxhpos;\n\tmaxhpos = maxhpos_short + lol;",
    )?;
    replace_once(
        custom,
        "int maxhpos_short = MAXHPOS_PAL;",
        "int maxhpos_short = MAXHPOS_PAL;\nstatic int maxhpos_previous = MAXHPOS_PAL;",
    )?;
    replace_once(
        custom,
        "linepos = (hpos + maxhpos) * 2 + extrahpos;",
        "linepos = (hpos + maxhpos_previous) * 2 + extrahpos;",
    )
}

fn enable_blitter_control(source: &Path) -> Result<(), String> {
    replace_once(
        &source.join("blitter.cpp"),
        "int blit_interrupt;\n",
        "int blit_interrupt;\nunsigned long aga_busy_until;\n",
    )?;
    replace_once(
        &source.join("blitter.cpp"),
        "\tsend_interrupt (6, 4 * CYCLE_UNIT);",
        "\tint tail = !done && !blit_nod && !blitline && (currprefs.chipset_mask & CSMASK_AGA)\n\t\t? 2 * CYCLE_UNIT : 0;\n\taga_busy_until = tail ? get_cycles () + tail : 0;\n\tsend_interrupt (6, 4 * CYCLE_UNIT + tail);",
    )?;
    replace_once(
        &source.join("custom.cpp"),
        "\tdmacon |= ((blit_interrupt ||",
        "\textern unsigned long aga_busy_until;\n\tdmacon |= (((blit_interrupt && get_cycles () > aga_busy_until) ||",
    )
}

fn instrument_dispatch(source: &Path, sample_pixels: bool) -> Result<(), String> {
    let cpu = source.join("newcpu.cpp");
    insert_once(
        &cpu,
        "#ifndef CPUEMU_11\n\nstatic void m68k_run_1 (void)",
        "#include \"rumiga.inc\"\n",
    )?;
    insert_once(
        &cpu,
        "r->opcode = r->ir;\n\n#if DEBUG_CD32CDTVIO",
        "rumiga_dispatch();\n                ",
    )?;
    insert_once(
        &cpu,
        "r->opcode = regs.irc;\n#if 0\n\t\t\t\tprevopcode = r->opcode;",
        "rumiga_dispatch();\n\t\t\t\t",
    )?;
    insert_once(
        &source.join("fs-uae/main.c"),
        "fs_uae_record_frame(g_fs_uae_frame);",
        "\n    extern int rumiga_sample(unsigned int);\n    if (rumiga_sample(g_fs_uae_frame)) fs_emu_quit();\n    ",
    )?;
    if sample_pixels {
        insert_once(
            &source.join("custom.cpp"),
            "bool frameok = framewait ();",
            "\n    extern void rumiga_pixels(unsigned int);\n    rumiga_pixels(g_uae_vsync_counter);\n    ",
        )?;
    }
    Ok(())
}

fn instrument_audio(source: &Path) -> Result<(), String> {
    super::audio::instrument(source, super::AudioEmulator::FsUae)
}

fn build_environment() -> Result<(BTreeMap<OsString, OsString>, Vec<String>), String> {
    let mut env = std::env::vars_os()
        .filter(|(key, _)| !key.to_string_lossy().starts_with("RUMIGA_"))
        .collect::<BTreeMap<_, _>>();
    let mut make_args = Vec::new();
    if cfg!(target_os = "macos") {
        let gettext = brew_prefix("gettext")?;
        let sdl = brew_prefix("sdl2")?;
        let path = env
            .get(std::ffi::OsStr::new("PATH"))
            .cloned()
            .unwrap_or_else(|| OsString::from("/usr/bin:/bin"));
        env.insert(
            "PATH".into(),
            format!("{}/bin:{}", gettext.display(), path.to_string_lossy()).into(),
        );
        env.insert(
            "CPPFLAGS".into(),
            format!("-I{}/include", gettext.display()).into(),
        );
        env.insert(
            "LDFLAGS".into(),
            format!("-L{}/lib", gettext.display()).into(),
        );
        env.insert("CFLAGS".into(), "-O1".into());
        env.insert("CXXFLAGS".into(), "-O1 -Wno-c++11-narrowing".into());
        make_args.push(format!("CC=clang -I{}/include/SDL2", sdl.display()));
        make_args.push(format!("CXX=clang++ -I{}/include/SDL2", sdl.display()));
    }
    Ok((env, make_args))
}

fn make_existing(source: &Path, jobs: u8) -> Result<(), String> {
    let (env, make_args) = build_environment()?;
    let mut make = Command::new("make");
    make.arg(format!("-j{jobs}"));
    make.args(make_args);
    make.current_dir(source).envs(&env);
    run_checked(&mut make, "FS-UAE build")
}

fn configure_and_build(source: &Path, root: &Path, jobs: u8) -> Result<(), String> {
    let (env, _) = build_environment()?;
    fs::create_dir_all(source.join("gen"))
        .map_err(|error| format!("{}: {error}", source.join("gen").display()))?;
    let mut configure = Command::new("./configure");
    configure
        .current_dir(source)
        .envs(&env)
        .arg(format!("--prefix={}/local", root.display()))
        .args(["--disable-jit", "--disable-jit-fpu"]);
    run_checked(&mut configure, "FS-UAE configure")?;
    make_existing(source, jobs)
}

fn brew_prefix(package: &str) -> Result<PathBuf, String> {
    let output = super::util::command_output(
        Command::new("brew").args(["--prefix", package]),
        "Homebrew prefix query",
    )?;
    let prefix = String::from_utf8_lossy(&output).trim().to_owned();
    if prefix.is_empty() {
        return Err(format!("Homebrew returned an empty prefix for {package}"));
    }
    Ok(PathBuf::from(prefix))
}

pub fn compile_reference(
    archive: &Path,
    root: &Path,
    paths: &BuildPaths,
) -> Result<PathBuf, String> {
    ensure_little_endian("The reference writer")?;
    if sha256(archive)? != FSUAE_SHA256 {
        return Err(format!("Expected FS-UAE {FSUAE_VERSION} .tar.xz"));
    }
    let source = root.join(format!("fs-uae-{FSUAE_VERSION}"));
    if source.exists() {
        return Err(format!("{} already exists", source.display()));
    }
    checked_extract_tar(archive, root, Some(&format!("fs-uae-{FSUAE_VERSION}")))?;
    let src = source.join("src");
    copy_probes(&src, paths)?;
    instrument_dispatch(&src, false)?;
    configure_and_build(&source, root, 4)?;
    write_marker(root, &source, BASE_MARKER)?;
    Ok(executable(root))
}

pub fn rebuild_reference(root: &Path, extra: &super::SourceInstrument) -> Result<(), String> {
    let source = if root
        .file_name()
        .is_some_and(|name| name.to_string_lossy() == format!("fs-uae-{FSUAE_VERSION}"))
    {
        root.to_path_buf()
    } else {
        root.join(format!("fs-uae-{FSUAE_VERSION}"))
    };
    let binary = source.join("fs-uae");
    if !source.join("configure").is_file() || !binary.is_file() {
        return Err(format!(
            "Expected an existing configured FS-UAE {FSUAE_VERSION} tree under {}",
            root.display()
        ));
    }
    let base_root = source.parent().unwrap_or(root);
    let expected = read_text(&base_root.join(BASE_MARKER))?;
    if expected.trim() != source_fingerprint(&source)? {
        return Err("FS-UAE cached observer base was modified before instrumentation".into());
    }
    let src = source.join("src");
    extra(&src)?;
    make_existing(&source, 4)?;
    write_marker(base_root, &source, OBSERVER_MARKER)
}

fn write_marker(root: &Path, source: &Path, marker_name: &str) -> Result<(), String> {
    write_text(
        &root.join(marker_name),
        &format!("{}\n", source_fingerprint(source)?),
    )
}

fn source_fingerprint(source: &Path) -> Result<String, String> {
    let mut digest = Sha256::new();
    for relative in [
        "fs-uae",
        "src/audio.cpp",
        "src/blitter.cpp",
        "src/cfgfile.cpp",
        "src/cia.cpp",
        "src/custom.cpp",
        "src/disk.cpp",
        "src/expansion.cpp",
        "src/fs-uae/main.c",
        "src/memory.cpp",
        "src/newcpu.cpp",
        "src/rumiga-common.inc",
        "src/rumiga.inc",
        "src/rumiga-audio.inc",
    ] {
        let path = source.join(relative);
        let bytes = fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        digest.update(relative.as_bytes());
        digest.update(Sha256::digest(bytes));
    }
    Ok(super::util::hex_digest(&digest.finalize()))
}

fn verify_source_marker(root: &Path, marker: &str) -> Result<(), String> {
    let source = root.join(format!("fs-uae-{FSUAE_VERSION}"));
    let current = source_fingerprint(&source)?;
    let marker = root.join(marker);
    if marker.is_file() && read_text(&marker)?.trim() == current {
        return Ok(());
    }
    Err("Missing or stale FS-UAE build marker. Rebuild the pinned reference".into())
}

fn reference_binary(root: &Path, controls: Controls) -> Result<PathBuf, String> {
    let root = control_root(root, controls)?;
    let executable = executable(&root);
    let resolved = executable.canonicalize().map_err(|_| {
        format!(
            "Expected a local FS-UAE {FSUAE_VERSION} build at {}",
            executable.display()
        )
    })?;
    if resolved != executable || !resolved.is_file() {
        return Err(format!(
            "Expected a local FS-UAE {FSUAE_VERSION} build at {}",
            executable.display()
        ));
    }
    Ok(executable)
}

fn verified_binary(
    build_root: &Path,
    controls: Controls,
    paths: &BuildPaths,
) -> Result<PathBuf, String> {
    let executable = reference_binary(build_root, controls)?;
    let marker = if controls != Controls::default() {
        BUILD_MARKER
    } else if build_root == paths.fsuae_out {
        BASE_MARKER
    } else {
        OBSERVER_MARKER
    };
    verify_source_marker(&control_root(build_root, controls)?, marker)?;
    for (name, probe_path) in [
        ("rumiga-common.inc", paths.common_probe.as_path()),
        (
            "rumiga.inc",
            paths.root.join("scripts/fsuae/probe.inc").as_path(),
        ),
        ("rumiga-audio.inc", paths.fsuae_audio_probe.as_path()),
    ] {
        let installed = executable.parent().unwrap().join("src").join(name);
        if !installed.is_file() || sha256(&installed)? != sha256(probe_path)? {
            return Err("Rebuild FS-UAE with the current probe".into());
        }
    }
    Ok(executable)
}

#[allow(clippy::too_many_arguments)]
pub fn record(
    output: &Path,
    machine: &Machine,
    disk: Option<&Path>,
    replay: &Replay,
    pixels: bool,
    controls: Controls,
    audio: Option<&Path>,
    build_root: &Path,
    paths: &BuildPaths,
    extra: &Extra,
) -> Result<Option<PathBuf>, String> {
    let fields = replay.fields;
    let rom = canonical_file(&machine.rom, Some(machine.rom_size)).map_err(|_| {
        format!(
            "Expected a private {}-byte {} ROM at {}",
            machine.rom_size,
            machine.model,
            machine.rom.display()
        )
    })?;
    let executable = verified_binary(build_root, controls, paths)?;
    fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    let directory = tempfile::Builder::new()
        .prefix("rumiga-fsuae-")
        .tempdir_in(output)
        .map_err(|error| format!("{}: {error}", output.display()))?;
    let run = directory.path();
    let drive = if let Some(disk) = disk {
        let destination = run.join("boot.adf");
        copy_file(disk, &destination)?;
        Some("boot.adf")
    } else {
        None
    };
    write_config(run, drive, machine, &rom, extra)?;
    let trace = run.join("reference.bin");
    let mut environment = trace_environment(replay, run)?;
    for (key, value) in &extra.env {
        environment.insert(key.clone(), value.clone());
    }
    environment.insert("HOME".into(), run.as_os_str().to_os_string());
    environment.insert("RUMIGA_TRACE".into(), trace.as_os_str().to_os_string());
    if pixels {
        environment.insert("RUMIGA_PIXELS".into(), "1".into());
    }
    if let Some(audio) = audio {
        environment.insert("RUMIGA_AUDIO".into(), audio.as_os_str().to_os_string());
    }
    let link = run.join("fs-uae");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&executable, &link)
        .map_err(|error| format!("{}: {error}", link.display()))?;
    #[cfg(not(unix))]
    copy_file(&executable, &link)?;
    let timeout = Duration::from_secs(u64::from((fields / 10).max(120)));
    run_with_timeout(
        Command::new("./fs-uae")
            .arg("boot.fs-uae")
            .current_dir(run)
            .env_clear()
            .envs(&environment),
        timeout,
        Stdio::null(),
        Stdio::null(),
        "FS-UAE",
    )?;
    check_settings(run, output, drive, machine, &rom, extra)?;
    if audio.is_some() {
        return Ok(None);
    }
    if pixels {
        check_pixels(&trace, fields, "FS-UAE")?;
    } else {
        check_trace(&trace, fields, "FS-UAE")?;
    }
    let reference = output.join(if pixels {
        "fsuae-rgb565.bin"
    } else {
        "fsuae-full.bin"
    });
    if let Some(disk) = disk {
        write_text(&output.join("adf.sha256"), &format!("{}\n", sha256(disk)?))?;
    }
    if let Some(path) = replay.path.as_deref() {
        write_text(
            &output.join("input.sha256"),
            &format!("{}\n", sha256(path)?),
        )?;
    }
    fs::rename(&trace, &reference).map_err(|error| format!("{}: {error}", reference.display()))?;
    write_text(&output.join("rom.sha256"), &format!("{}\n", sha256(&rom)?))?;
    Ok(Some(reference))
}

fn write_config(
    run: &Path,
    drive: Option<&str>,
    machine: &Machine,
    rom: &Path,
    extra: &Extra,
) -> Result<PathBuf, String> {
    let drive = drive.unwrap_or("");
    let mut config = format!(
        "[fs-uae]\namiga_model = {}\nchip_memory = {}\nslow_memory = {}\nfast_memory = 0\nkickstart_file = {}\nntsc_mode = {}\naccuracy = 1\nuae_chipset = {}\nfloppy_drive_count = 1\nfloppy_drive_0 = {}\nfloppy_drive_speed = 100\nbase_dir = {}/base\nlogs_dir = {}/logs\nwindow_width = 480\nwindow_height = 360\nfullscreen = 0\nvideo_sync = off\naudio_output = none\nwarp_mode = 1\nautomatic_input_grab = 0\ninput_grab = 0\njoystick_port_1 = none\n",
        machine.model,
        machine.chip_kib,
        machine.slow_kib,
        rom.display(),
        u8::from(machine.ntsc),
        machine.chipset,
        drive,
        run.display(),
        run.display(),
    );
    for setting in &extra.settings {
        config.push_str(setting);
        config.push('\n');
    }
    let path = run.join("boot.fs-uae");
    write_text(&path, &config)?;
    Ok(path)
}

fn check_settings(
    run: &Path,
    output: &Path,
    drive: Option<&str>,
    machine: &Machine,
    rom: &Path,
    extra: &Extra,
) -> Result<(), String> {
    let settings = read_text(&run.join("logs/debug.uae"))?;
    let normalized = settings.lines().collect::<Vec<_>>().join("\n");
    write_text(&output.join("debug.uae"), &format!("{normalized}\n"))?;
    let logs = output.join("logs");
    fs::create_dir_all(&logs).map_err(|error| format!("{}: {error}", logs.display()))?;
    write_text(&logs.join("debug.uae"), &settings)?;
    let mounted = settings
        .lines()
        .find_map(|line| line.strip_prefix("floppy0="));
    if mounted.is_none_or(|mounted| {
        mounted.is_empty() != drive.is_none()
            || (run.join(mounted).canonicalize().ok()
                != run.join(drive.unwrap_or("")).canonicalize().ok())
    }) {
        return Err(format!("Unexpected DF0 image {mounted:?}"));
    }
    let expected = [
        format!("chipmem_size={}", machine.chip_kib / 512),
        format!("bogomem_size={}", machine.slow_kib / 256),
        "fastmem_size=0".into(),
        format!("ntsc={}", machine.ntsc),
        format!("chipset={}", machine.chipset),
        format!("cpu_model={}", machine.cpu),
        "cpu_24bit_addressing=true".into(),
        "cpu_speed=real".into(),
        "cpu_cycle_exact=true".into(),
        "blitter_cycle_exact=true".into(),
        "nr_floppies=1".into(),
        "floppy_speed=100".into(),
        format!("kickstart_rom_file={}", rom.display()),
    ];
    for option in expected {
        if !settings.lines().any(|line| line == option) {
            return Err(format!("Reference did not apply {option}"));
        }
    }
    if extra
        .settings
        .iter()
        .any(|value| value.replace(' ', "") == "uae_collision_level=full")
        && !settings.lines().any(|line| line == "collision_level=full")
    {
        return Err("Reference did not apply collision_level=full".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn generated_fs_config_keeps_extra_settings() {
        let root = tempdir().unwrap();
        let machine = Machine {
            model: "A500/512K".into(),
            cpu: 68000,
            chipset: "ocs".into(),
            chip_kib: 512,
            rom: root.path().join("kick.rom"),
            rom_size: 262_144,
            slow_kib: 0,
            ntsc: false,
        };
        let extra = Extra {
            settings: vec!["uae_collision_level = full".into()],
            ..Extra::default()
        };
        let config = write_config(
            root.path(),
            Some("boot.adf"),
            &machine,
            &machine.rom,
            &extra,
        )
        .unwrap();
        let contents = read_text(&config).unwrap();
        let expected = format!(
            "[fs-uae]\namiga_model = A500/512K\nchip_memory = 512\nslow_memory = 0\nfast_memory = 0\nkickstart_file = {}\nntsc_mode = 0\naccuracy = 1\nuae_chipset = ocs\nfloppy_drive_count = 1\nfloppy_drive_0 = boot.adf\nfloppy_drive_speed = 100\nbase_dir = {}/base\nlogs_dir = {}/logs\nwindow_width = 480\nwindow_height = 360\nfullscreen = 0\nvideo_sync = off\naudio_output = none\nwarp_mode = 1\nautomatic_input_grab = 0\ninput_grab = 0\njoystick_port_1 = none\nuae_collision_level = full\n",
            machine.rom.display(),
            root.path().display(),
            root.path().display(),
        );
        assert_eq!(contents, expected);
    }

    #[test]
    fn cached_reference_marker_rejects_modified_observer_sources() {
        let root = tempdir().unwrap();
        let source = root.path().join(format!("fs-uae-{FSUAE_VERSION}"));
        for relative in [
            "fs-uae",
            "src/audio.cpp",
            "src/blitter.cpp",
            "src/cfgfile.cpp",
            "src/cia.cpp",
            "src/custom.cpp",
            "src/disk.cpp",
            "src/expansion.cpp",
            "src/fs-uae/main.c",
            "src/memory.cpp",
            "src/newcpu.cpp",
            "src/rumiga-common.inc",
            "src/rumiga.inc",
            "src/rumiga-audio.inc",
        ] {
            let path = source.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, relative).unwrap();
        }
        write_marker(root.path(), &source, BASE_MARKER).unwrap();
        assert!(verify_source_marker(root.path(), BASE_MARKER).is_ok());
        assert!(verify_source_marker(root.path(), OBSERVER_MARKER).is_err());
        fs::write(source.join("src/disk.cpp"), "tapped source").unwrap();
        write_marker(root.path(), &source, OBSERVER_MARKER).unwrap();
        assert!(verify_source_marker(root.path(), OBSERVER_MARKER).is_ok());
        assert!(verify_source_marker(root.path(), BASE_MARKER).is_err());
    }
}
