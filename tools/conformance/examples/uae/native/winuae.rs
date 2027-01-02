use super::trace::{check_pixels, check_trace, trace_environment};
use super::util::{copy_file, run_with_timeout};
use super::{Extra, Machine, Replay};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub fn settings(machine: &Machine, run: &Path) -> Vec<String> {
    vec![
        "use_gui=no".into(),
        "rndseed=34952".into(),
        "memory_pattern=false".into(),
        "sound_output=interrupts".into(),
        "gfx_center_horizontal=none".into(),
        "gfx_center_vertical=none".into(),
        "gfx_overscanmode=broadcast".into(),
        "gfx_linemode=double".into(),
        "gfx_resolution=hires".into(),
        "gfx_framerate=1".into(),
        format!("kickstart_rom_file={}", machine.rom.display()),
        format!("floppy0={}", run.join("boot.adf").display()),
        "nr_floppies=1".into(),
        "floppy1type=-1".into(),
        "floppy2type=-1".into(),
        "floppy3type=-1".into(),
        "floppy0wp=true".into(),
        "floppy_speed=100".into(),
        "ntsc=false".into(),
        format!("chipset={}", machine.chipset),
        format!(
            "chipset_compatible={}",
            machine.model.split('/').next().unwrap_or(&machine.model)
        ),
        format!("chipmem_size={}", machine.chip_kib / 512),
        "bogomem_size=0".into(),
        "fastmem_size=0".into(),
        format!("cpu_model={}", machine.cpu),
        "cpu_24bit_addressing=true".into(),
        "cachesize=0".into(),
        "cpu_speed=real".into(),
        "cpu_cycle_exact=true".into(),
        "cpu_memory_cycle_exact=true".into(),
        "blitter_cycle_exact=true".into(),
    ]
}

#[allow(clippy::too_many_arguments)]
pub fn capture(
    binary: &Path,
    run: &Path,
    output: &Path,
    machine: &Machine,
    disk: &Path,
    replay: &Replay,
    pixels: bool,
    extra: &Extra,
    audio: Option<&Path>,
) -> Result<PathBuf, String> {
    let binary = binary
        .canonicalize()
        .map_err(|error| format!("{}: {error}", binary.display()))?;
    if !binary.is_file() {
        return Err(format!(
            "Expected a local WinUAE executable at {}",
            binary.display()
        ));
    }
    let run = run
        .canonicalize()
        .map_err(|error| format!("{}: {error}", run.display()))?;
    fs::create_dir_all(output).map_err(|error| format!("{}: {error}", output.display()))?;
    copy_file(disk, &run.join("boot.adf"))?;
    let mut environment = trace_environment(replay, &run)?;
    for (key, value) in &extra.env {
        environment.insert(key.clone(), value.clone());
    }
    for (key, value) in [
        ("HOME", run.as_os_str().to_os_string()),
        ("XDG_CONFIG_HOME", run.as_os_str().to_os_string()),
        ("XDG_DATA_HOME", run.as_os_str().to_os_string()),
        ("SDL_VIDEO_DRIVER", "dummy".into()),
        ("SDL_AUDIO_DRIVER", "dummy".into()),
        ("SDL_RENDER_DRIVER", "software".into()),
        ("SDL_VIDEODRIVER", "dummy".into()),
        ("SDL_AUDIODRIVER", "dummy".into()),
        (
            "RUMIGA_MODEL",
            machine
                .model
                .split('/')
                .next()
                .unwrap_or(&machine.model)
                .into(),
        ),
    ] {
        environment.insert(key.into(), value);
    }
    if pixels {
        environment.insert("RUMIGA_PIXELS".into(), "1".into());
    }
    if let Some(audio) = audio {
        environment.insert("RUMIGA_AUDIO".into(), audio.as_os_str().to_os_string());
    }
    let trace = run.join(if pixels {
        "winuae-rgb565.bin"
    } else {
        "winuae-full.bin"
    });
    environment.insert("RUMIGA_TRACE".into(), trace.as_os_str().to_os_string());
    let mut command = Command::new(binary);
    command.current_dir(&run).env_clear().envs(environment);
    if extra.synchronous_denise {
        command.arg("-nomt");
    }
    for option in settings(machine, &run)
        .into_iter()
        .chain(extra.settings.iter().cloned())
    {
        command.arg("-s").arg(option);
    }
    let log = output.join("winuae.log");
    let log_file = File::create(&log).map_err(|error| format!("{}: {error}", log.display()))?;
    let stderr = log_file
        .try_clone()
        .map_err(|error| format!("{}: {error}", log.display()))?;
    let timeout = Duration::from_secs(60 + u64::from(replay.fields));
    run_with_timeout(
        &mut command,
        timeout,
        Stdio::from(log_file),
        Stdio::from(stderr),
        "WinUAE",
    )
    .map_err(|error| failure(&error, &log))?;
    if let Some(audio) = audio {
        return Ok(audio.to_path_buf());
    }
    if !trace.is_file() {
        return Err(failure("No WinUAE trace", &log));
    }
    if pixels {
        check_pixels(&trace, replay.fields, "WinUAE")?;
    } else {
        check_trace(&trace, replay.fields, "WinUAE")?;
    }
    Ok(trace)
}

// The temporary run directory goes away when capture returns an error.
fn failure(reason: &str, log: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let tail = || -> std::io::Result<String> {
        let mut file = File::open(log)?;
        let start = file.metadata()?.len().saturating_sub(2048);
        file.seek(SeekFrom::Start(start))?;
        let mut buffer = [0; 2048];
        let count = file.read(&mut buffer)?;
        Ok(String::from_utf8_lossy(&buffer[..count]).into_owned())
    };
    match tail() {
        Ok(text) if !text.is_empty() => format!("{reason}\n{text}"),
        _ => reason.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_preserves_only_the_end_of_the_disposable_log() {
        let scratch = tempfile::tempdir().unwrap();
        let log = scratch.path().join("winuae.log");
        assert_eq!(failure("timeout", &log), "timeout");
        fs::write(&log, format!("prefix{}end", "x".repeat(4096))).unwrap();
        let report = failure("timeout", &log);
        assert!(report.starts_with("timeout\n") && report.ends_with("end"));
        assert!(!report.contains("prefix"));
    }

    #[test]
    fn settings_preserve_profile_order_and_values() {
        let machine = Machine {
            model: "A500/512K".into(),
            cpu: 68000,
            chipset: "ocs".into(),
            chip_kib: 512,
            rom: PathBuf::from("/private/kick.rom"),
            rom_size: 262_144,
            slow_kib: 0,
            ntsc: false,
        };
        let run = Path::new("test run");
        let drive = format!("floppy0=test run{}boot.adf", std::path::MAIN_SEPARATOR);
        let options = settings(&machine, run);
        assert_eq!(
            options,
            [
                "use_gui=no",
                "rndseed=34952",
                "memory_pattern=false",
                "sound_output=interrupts",
                "gfx_center_horizontal=none",
                "gfx_center_vertical=none",
                "gfx_overscanmode=broadcast",
                "gfx_linemode=double",
                "gfx_resolution=hires",
                "gfx_framerate=1",
                "kickstart_rom_file=/private/kick.rom",
                &drive,
                "nr_floppies=1",
                "floppy1type=-1",
                "floppy2type=-1",
                "floppy3type=-1",
                "floppy0wp=true",
                "floppy_speed=100",
                "ntsc=false",
                "chipset=ocs",
                "chipset_compatible=A500",
                "chipmem_size=1",
                "bogomem_size=0",
                "fastmem_size=0",
                "cpu_model=68000",
                "cpu_24bit_addressing=true",
                "cachesize=0",
                "cpu_speed=real",
                "cpu_cycle_exact=true",
                "cpu_memory_cycle_exact=true",
                "blitter_cycle_exact=true",
            ]
        );
    }
}
