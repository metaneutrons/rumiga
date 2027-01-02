//! A suite owns one disposable instrumented reference per engine.
//! Every paired observation checks the complete trace before projecting a window.
use super::{
    cold, cpu, disk, inputs,
    native::{self, BuildPaths, Controls, Extra, Machine, Replay},
    observe, read, run, video, workloads, write,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Engine {
    Win,
    Fs,
}
impl Engine {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Win => "WinUAE",
            Self::Fs => "FS-UAE",
        }
    }
}

pub struct Probe<'a> {
    pub rom: &'a [u8],
    pub machine: Machine,
    pub replay: Replay,
    pub input: Option<String>,
    pub keys: bool,
    pub pixels: bool,
}
impl<'a> Probe<'a> {
    pub fn new(rom: &'a [u8], fields: u32) -> Self {
        Self {
            rom,
            machine: Machine::a500(),
            replay: Replay::new(fields),
            input: None,
            keys: false,
            pixels: false,
        }
    }
}
pub struct Capture {
    pub trace: PathBuf,
    pub log: String,
    _run: TempDir,
}

pub fn digest(path: &Path) -> Result<String, String> {
    native::sha256(path)
}

pub fn same(left: &Path, right: &Path, reason: &str) -> Result<(), String> {
    if digest(left)? != digest(right)? {
        return Err(reason.to_owned());
    }
    Ok(())
}

pub struct Lab {
    pub paths: BuildPaths,
    pub work: TempDir,
    pub suite: String,
    pub engines: Vec<Engine>,
    pub control: bool,
    pub args: Vec<String>,
    baseline: PathBuf,
    observer: PathBuf,
    fs_observer: PathBuf,
}

pub fn option<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.windows(2).find(|a| a[0] == key).map(|a| a[1].as_str())
}
fn flag(args: &[String], key: &str) -> bool {
    args.iter().any(|a| a == key)
}
fn validate(args: &[String], flags: &[&str], options: &[&str]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if !seen.insert(arg) {
            return Err(format!("Repeated option {arg}"));
        }
        if options.contains(&arg.as_str()) {
            if iter
                .next()
                .is_none_or(|s| s.starts_with("--") || s.is_empty())
            {
                return Err(format!("Missing value for {arg}"));
            }
        } else if !flags.contains(&arg.as_str()) {
            return Err(format!("Unknown option {arg}"));
        }
    }
    Ok(())
}
fn options(suite: &str, args: &[String]) -> Result<Vec<Engine>, String> {
    let mut flags = vec!["--all"];
    let mut values = vec!["--archive"];
    match suite {
        "interrupts" => flags.push("--fs-only"),
        "tod-ack" => flags.push("--control"),
        "disk" => flags.push("--buffered"),
        "ports" => flags.push("--polled-keyboard"),
        "boot" => {
            values.push("--fields");
            flags.extend(["--video", "--polled-keyboard"]);
        }
        "workbench" => flags.extend(["--buffered", "--polled-keyboard"]),
        "tod" | "serial" | "audio-photos" => {
            values.push("--disks");
            flags.push("--candidate-only");
        }
        "windows" => {
            flags.clear();
            values.clear();
        }
        "keyboard-mcu" => {
            flags = vec!["--synthetic-workbench"];
            values = vec!["--workbench-rom"];
        }
        "sync" | "audio" | "copper" | "blitter" | "bitplanes" | "sprites" | "denise" => (),
        _ => return Err(format!("Unknown comparison {suite}")),
    }
    validate(args, &flags, &values)?;
    if flag(args, "--synthetic-workbench") && flag(args, "--workbench-rom")
        || flag(args, "--fs-only") && flag(args, "--all")
    {
        return Err("Conflicting modes".into());
    }
    if let Some(fields) = option(args, "--fields")
        && !matches!(fields.parse::<u32>(), Ok(1..=256))
    {
        return Err("Expected 1..256 fields".into());
    }
    Ok(if flag(args, "--candidate-only") {
        if flag(args, "--all") || flag(args, "--archive") {
            return Err("Candidate-only mode excludes live references".into());
        }
        Vec::new()
    } else if flag(args, "--fs-only") {
        vec![Engine::Fs]
    } else if flag(args, "--all") || flag(args, "--archive") {
        vec![Engine::Win, Engine::Fs]
    } else {
        vec![Engine::Win]
    })
}

fn scratch(root: &Path) -> Result<TempDir, String> {
    tempfile::tempdir_in(root).map_err(|e| format!("{}: {e}", root.display()))
}
impl Lab {
    pub fn has(&self, key: &str) -> bool {
        flag(&self.args, key)
    }
    pub fn value(&self, key: &str) -> Option<&str> {
        option(&self.args, key)
    }
    pub fn binary(&self, engine: Engine, tapped: bool) -> &Path {
        match (engine, tapped) {
            (Engine::Win, false) => &self.baseline,
            (Engine::Win, true) => &self.observer,
            (Engine::Fs, false) => &self.paths.fsuae_out,
            (Engine::Fs, true) => &self.fs_observer,
        }
    }

    fn prepare(mut paths: BuildPaths, suite: &str, args: &[String]) -> Result<Self, String> {
        let engines = options(suite, args)?;
        let suite = include_str!("../../suites.txt")
            .lines()
            .find(|&s| s == suite)
            .ok_or("Unregistered comparison")?;
        let work = scratch(&paths.root.join("target"))?;
        let root = work.path();
        let control = flag(args, "--control");
        if let Some(archive) = option(args, "--archive") {
            paths.fsuae_out = root.join("fs");
            native::compile_fsuae_reference(Path::new(archive), &paths.fsuae_out, &paths)?;
        }
        let mut baseline = PathBuf::new();
        let mut observer = PathBuf::new();
        if engines.contains(&Engine::Win) {
            baseline = native::verify_winuae(&paths)?;
            let dir = root.join("probe");
            fs::create_dir(&dir).map_err(|e| e.to_string())?;
            if suite == "boot" {
                let mut guard = read(&paths.winuae_out.join("src/rumiga.inc"))?;
                observe::replace(
                    &mut guard,
                    "(field == 1 && disk_empty(0))",
                    1,
                    "!disk_empty(0)",
                )?;
                write(&dir.join("rumiga.inc"), guard)?;
            }
            observer = match suite {
                "sync" | "denise" | "tod" | "serial" | "audio-photos" => baseline.clone(),
                "tod-ack" if !control => baseline.clone(),
                other => observe::win(
                    &paths.winuae_out,
                    &dir,
                    match other {
                        "keyboard-mcu" => "keyboard_mcu",
                        "workbench" => "blocks",
                        s => s,
                    },
                )?,
            };
            println!(
                "WinUAE baseline/observer {} {}",
                digest(&baseline)?,
                digest(&observer)?
            );
        }
        let mut fs_observer = paths.fsuae_out.clone();
        let tap = match suite {
            "sync" | "interrupts" | "tod-ack" => None,
            "boot" if !flag(args, "--video") => None,
            "boot" | "tod" | "serial" | "audio-photos" => Some("denise"),
            "workbench" => Some("blocks"),
            s => Some(s),
        };
        if engines.contains(&Engine::Fs)
            && let Some(tap) = tap
        {
            fs_observer = root.join("observer");
            run(Command::new("cp")
                .arg("-pR")
                .arg(&paths.fsuae_out)
                .arg(&fs_observer))?;
            native::rebuild_fsuae_reference(&fs_observer, &move |src| observe::fs(src, tap))?;
        }
        if engines.contains(&Engine::Fs) {
            println!(
                "FS-UAE baseline/observer {} {}",
                digest(&native::fsuae_executable(&paths.fsuae_out))?,
                digest(&native::fsuae_executable(&fs_observer))?
            );
        }
        Ok(Self {
            paths,
            work,
            suite: suite.into(),
            engines,
            control,
            args: args.to_vec(),
            baseline,
            observer,
            fs_observer,
        })
    }

    pub fn capture(
        &self,
        engine: Engine,
        tapped: bool,
        probe: &Probe<'_>,
    ) -> Result<Capture, String> {
        let dir = scratch(self.work.path())?;
        let root = dir.path();
        let mut machine = probe.machine.clone();
        machine.rom = root.join("probe.rom");
        if probe.rom.len() as u64 != machine.rom_size {
            return Err("Wrong probe ROM size".into());
        }
        write(&machine.rom, probe.rom)?;
        let disk = root.join("empty.adf");
        write(&disk, vec![0; rumiga_conformance::df0::ADF_BYTES])?;
        let mut replay = probe.replay.clone();
        if let Some(input) = &probe.input {
            let path = root.join("input.txt");
            write(&path, input)?;
            replay.path = Some(path);
        }
        let mut extra = Extra {
            synchronous_denise: true,
            ..Extra::default()
        };
        if probe.keys {
            extra.env.insert("RUMIGA_KEYPAIR".into(), "1".into());
        }
        // The DF0 status probe must use the same drive pins as the replay.
        if self.suite == "workbench" && engine == Engine::Win {
            extra.settings.push("floppy0wp=false".into());
        }
        let binary = self.binary(engine, tapped);
        let (trace, log) = if engine == Engine::Win {
            (
                native::capture_winuae(
                    binary,
                    root,
                    root,
                    &machine,
                    &disk,
                    &replay,
                    probe.pixels,
                    &extra,
                    None,
                )?,
                root.join("winuae.log"),
            )
        } else {
            let log = root.join("dma.log");
            let variable = if self.suite == "disk" {
                "RUMIGA_DISK_LOG"
            } else {
                "RUMIGA_DMA_LOG"
            };
            extra
                .env
                .insert(variable.into(), log.clone().into_os_string());
            if self.suite == "sprites" {
                extra.settings.push("uae_collision_level = full".into());
            }
            let trace = native::record_fsuae(
                root,
                &machine,
                Some(&disk),
                &replay,
                probe.pixels,
                Controls::default(),
                None,
                binary,
                &self.paths,
                &extra,
            )?
            .ok_or("Missing FS-UAE capture")?;
            (trace, log)
        };
        let log = if log.exists() {
            String::from_utf8_lossy(&fs::read(log).map_err(|e| e.to_string())?).into_owned()
        } else {
            String::new()
        };
        Ok(Capture {
            trace,
            log,
            _run: dir,
        })
    }
    pub fn paired(&self, engine: Engine, probe: &Probe<'_>) -> Result<Capture, String> {
        let first = self.capture(engine, probe.keys || probe.pixels, probe)?;
        let repeat = self.capture(engine, true, probe)?;
        same(
            &first.trace,
            &repeat.trace,
            &format!(
                "{}: observer changed trace or unstable replay",
                engine.label()
            ),
        )?;
        Ok(repeat)
    }
}

fn build(paths: &BuildPaths, engine: &str, args: &[String]) -> Result<bool, String> {
    let output = match engine {
        "winuae" => {
            validate(args, &[], &["--repo"])?;
            native::build_winuae(paths, option(args, "--repo").map(Path::new))?
        }
        "fsuae" => {
            validate(
                args,
                &["--fetch-control", "--blitter-control"],
                &["--archive"],
            )?;
            let archive = Path::new(option(args, "--archive").ok_or("Provide --archive PATH")?);
            let controls = Controls {
                fetch: flag(args, "--fetch-control"),
                blitter: flag(args, "--blitter-control"),
            };
            if controls == Controls::default() {
                native::compile_fsuae_reference(archive, &paths.fsuae_out, paths)?
            } else {
                native::build_fsuae(
                    archive,
                    &paths.root.join("target/fsuae-control"),
                    controls,
                    paths,
                )?
            }
        }
        _ => return Err("Expected winuae or fsuae".into()),
    };
    println!("{}", output.display());
    Ok(false)
}

pub fn execute(args: &[String]) -> Result<bool, String> {
    let paths = BuildPaths::new(&std::env::current_dir().map_err(|e| e.to_string())?);
    match args {
        [command, action, engine, rest @ ..] if command == "reference" && action == "build" => {
            build(&paths, engine, rest)
        }
        [command, rest @ ..] if command == "reference" => cold::execute(&paths, rest),
        [command, suite, rest @ ..] if command == "compare" => {
            let lab = Lab::prepare(paths, suite, rest)?;
            match suite.as_str() {
                "interrupts" | "windows" | "tod-ack" => cpu::compare(&lab),
                "disk" => disk::df0(&lab),
                "audio" | "copper" | "bitplanes" | "blitter" => disk::dma(&lab),
                "sprites" => Ok(disk::dma(&lab)? | video::fields(&lab)?),
                "denise" => video::fields(&lab),
                "ports" | "sync" => inputs::compare(&lab),
                _ => workloads::compare(&lab),
            }
        }
        _ => {
            Err("Expected reference build, reference discover, reference record or compare".into())
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_registered_uae_suites_have_a_parser() {
        for suite in include_str!("../../suites.txt")
            .lines()
            .filter(|&s| s != "minimig")
        {
            assert!(options(suite, &[]).is_ok(), "{suite}");
        }
    }
    #[test]
    fn rejects_partial_or_incompatible_runs() {
        for (suite, args) in [
            ("boot", "--buffered"),
            ("boot", "--fields 257"),
            ("workbench", "--fields 100"),
            ("ports", "--archive"),
            ("keyboard-mcu", "--synthetic-workbench --workbench-rom x"),
            ("interrupts", "--fs-only --all"),
            ("tod", "--candidate-only --all"),
            ("tod", "--candidate-only --archive archive"),
            ("windows", "--all"),
            ("disk", "--all --all"),
        ] {
            assert!(
                options(
                    suite,
                    &args
                        .split_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                )
                .is_err()
            );
        }
        assert_eq!(
            options("disk", &["--all".into()]).unwrap(),
            [Engine::Win, Engine::Fs]
        );
        assert_eq!(
            options("tod", &["--candidate-only".into()]).unwrap(),
            Vec::<Engine>::new()
        );
    }
}
