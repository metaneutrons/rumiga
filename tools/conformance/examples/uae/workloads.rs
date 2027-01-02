//! Private captures remain inside the suite directory, including media copies.
use super::{
    boot, cold, disk, inputs,
    lab::{Engine, Lab, Probe, digest, same},
    native::{self, Controls, Extra, Machine, Replay},
    video, write,
};
use rumiga_conformance::{df0, pal, ports};
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub fn compare(lab: &Lab) -> Result<bool, String> {
    match lab.suite.as_str() {
        "boot" | "workbench" => boot_case(lab),
        "keyboard-mcu" => keyboard(lab),
        "tod" => tod(lab),
        "serial" => serial(lab),
        "audio-photos" => audio(lab),
        _ => Err("Unknown workload".into()),
    }
}

struct Scenario {
    machine: Machine,
    disk: Option<PathBuf>,
    replay: Replay,
    checkpoints: Vec<u32>,
}
impl Scenario {
    fn boot(lab: &Lab) -> Result<Self, String> {
        let machine = Machine {
            rom: cold::media("a500")?,
            ..Machine::a500()
        };
        if lab.suite == "workbench" {
            let (disk, events, checkpoints) = cold::stock()?;
            let mut replay =
                Replay::new(*checkpoints.last().ok_or("Missing Workbench checkpoints")?);
            replay.path = Some(events);
            Ok(Self {
                machine,
                disk: Some(disk),
                replay,
                checkpoints,
            })
        } else {
            let fields = lab
                .value("--fields")
                .unwrap_or("256")
                .parse()
                .map_err(|_| "Invalid field count")?;
            Ok(Self {
                machine,
                disk: None,
                replay: Replay::new(fields),
                checkpoints: vec![],
            })
        }
    }

    fn candidate(&self, root: &Path, limit: u64, video: bool, lab: &Lab) -> Result<String, String> {
        let mut command = Command::new(env!("CARGO"));
        command.args([
            "run",
            "--locked",
            "--release",
            "--quiet",
            "-p",
            "rumiga-conformance",
            "--example",
            "boot",
            "--",
        ]);
        if lab.has("--polled-keyboard") {
            command.arg("--polled-keyboard");
        }
        command.arg(&self.machine.rom).arg(limit.to_string());
        if video {
            command.arg(root.join("window.bin"));
        }
        if let Some(disk) = &self.disk {
            let events = if let Some(path) = &self.replay.path {
                path.clone()
            } else {
                let path = root.join("empty.input");
                write(&path, "rumiga.input-recording.v1\n")?;
                path
            };
            command.arg(disk).arg(events).arg(
                self.checkpoints
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(","),
            );
            if lab.has("--buffered") {
                command.arg("--buffered");
            }
        }
        let output = if matches!(lab.suite.as_str(), "tod" | "serial" | "audio-photos") {
            Stdio::null()
        } else {
            Stdio::from(File::create(root.join("dispatch.txt")).map_err(|e| e.to_string())?)
        };
        let result = command
            .stdout(output)
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| e.to_string())?;
        let log = String::from_utf8_lossy(&result.stderr).into_owned();
        if !result.status.success() {
            return Err(format!("Candidate boot failed ({}): {log}", result.status));
        }
        eprint!("{log}");
        Ok(log)
    }

    fn win(
        &self,
        lab: &Lab,
        root: &Path,
        tapped: bool,
        pixels: bool,
        extra: &Extra,
    ) -> Result<PathBuf, String> {
        let blank = root.join("empty");
        let disk = if let Some(disk) = &self.disk {
            disk
        } else {
            write(&blank, [])?;
            &blank
        };
        native::capture_winuae(
            lab.binary(Engine::Win, tapped),
            root,
            root,
            &self.machine,
            disk,
            &self.replay,
            pixels,
            extra,
            None,
        )
    }

    fn fs(
        &self,
        lab: &Lab,
        root: &Path,
        tapped: bool,
        pixels: bool,
        extra: &Extra,
    ) -> Result<PathBuf, String> {
        native::record_fsuae(
            root,
            &self.machine,
            self.disk.as_deref(),
            &self.replay,
            pixels,
            Controls::default(),
            None,
            lab.binary(Engine::Fs, tapped),
            &lab.paths,
            extra,
        )?
        .ok_or_else(|| "Missing CPU or pixel recording".into())
    }
    fn fs_cpu(&self, lab: &Lab, root: &Path, extra: &Extra) -> Result<PathBuf, String> {
        let trace = self.fs(lab, root, false, false, &Extra::default())?;
        if lab.binary(Engine::Fs, true) != lab.binary(Engine::Fs, false) {
            let path = root.join("tapped");
            let second = self.fs(lab, &path, true, false, extra)?;
            same(&trace, &second, "FS-UAE observer changed dispatches")?;
            fs::remove_file(second).map_err(|e| e.to_string())?;
        }
        Ok(trace)
    }
}

fn boot_case(lab: &Lab) -> Result<bool, String> {
    let scenario = Scenario::boot(lab)?;
    let fields = scenario.replay.fields;
    let stock = scenario.disk.is_some();
    let video = stock || lab.has("--video");
    let root = lab.work.path();
    cold::space(root, fields)?;
    let mut traces = Vec::new();
    let mut pixels = Vec::new();
    let mut logs = Vec::new();
    let mut limit = 0;
    for &engine in &lab.engines {
        let label = engine.label();
        let mut extra = Extra::default();
        if stock {
            let image = pal::program(include_str!("../../roms/df0-status.hex").split_whitespace());
            let pins = lab.capture(engine, false, &Probe::new(&image, 1))?;
            boot::check_pins(label, &pins.trace)?;
            let log = root.join(format!("{label}.dma"));
            extra
                .env
                .insert("RUMIGA_DISK_LOG".into(), log.clone().into_os_string());
            logs.push((label, log));
        }
        let (trace, edges) = if engine == Engine::Win {
            extra.synchronous_denise = true;
            extra
                .settings
                .push(if stock { "floppy0wp=false" } else { "floppy0=" }.into());
            let trace = scenario.win(lab, root, true, false, &extra)?;
            let log = read_log(root)?;
            let edges = boot::transitions(&log)?;
            if stock {
                boot::verify_dispatches(native::REVISION, &digest(&trace)?)?;
            } else {
                for event in boot::reset_window(&log)? {
                    println!("WinUAE {event}");
                }
            }
            if video {
                pixels.push((label, scenario.win(lab, root, !stock, true, &extra)?));
            }
            (trace, Some(edges))
        } else {
            let trace = scenario.fs_cpu(lab, root, &extra)?;
            if video {
                pixels.push((
                    label,
                    scenario.fs(lab, root, true, true, &Extra::default())?,
                ));
            }
            (trace, None)
        };
        let end = super::end_tick(&trace, fields, label)?;
        limit = limit.max(end);
        traces.push((label, trace, edges, end));
    }
    let log = scenario.candidate(root, limit, video, lab)?;
    let mut different = stock && boot::blocks::first_read(&log);
    for (label, path) in logs {
        let actual = root.join("window.dma");
        different |= boot::blocks::compare_blocks(label, &path, &actual)?;
        if label == "WinUAE" {
            different |= boot::blocks::compare_first_block(&path, &actual)?;
        }
    }
    for (label, path, edges, end) in traces {
        different |= boot::compare_file(&path, &root.join("dispatch.txt"), end, label, edges)?;
    }
    if stock {
        for field in scenario.checkpoints {
            different |= video::boot_video(
                &root.join(format!("window.{field}.bin")),
                &pixels,
                field.into(),
            )?;
        }
    } else if video {
        different |= video::boot_video(&root.join("window.bin"), &pixels, fields.into())?;
    }
    Ok(different)
}

fn read_log(root: &Path) -> Result<String, String> {
    let bytes = fs::read(root.join("winuae.log")).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

// Original 6500/1 test sender. Only KDAT, KCLK and the watchdog are exercised.
fn firmware(startup: bool) -> Vec<u8> {
    let mut code = vec![0x78];
    let watchdog = [0xa9, 0x7f, 0x85, 0x83, 0xa9, 0xff, 0x85, 0x83];
    for byte in startup.then_some(0).into_iter().chain([4, 2]) {
        for shift in (0..8).rev() {
            for clock in [2, 0, 2] {
                code.extend([0xa9, 0xfc | clock | ((byte >> shift) & 1), 0x85, 0x80]);
                code.extend([0xea; 13]);
            }
        }
        code.extend([0xa9, 0xff, 0x85, 0x80]);
        code.extend(watchdog);
        code.extend([
            0xa5, 0x80, 0x29, 1, 0xd0, 0xf2, 0xa5, 0x80, 0x29, 1, 0xf0, 0xfa,
        ]);
    }
    let idle = 0x800 + u16::try_from(code.len()).expect("test program fits 2 KiB");
    code.extend(watchdog);
    code.push(0x4c);
    code.extend(idle.to_le_bytes());
    code.resize(2042, 0xea);
    code.extend([0, 8, 0, 8, 0, 8]);
    code
}
fn original(path: &Path) -> Result<Vec<u8>, String> {
    use sha1::{Digest, Sha1};
    use std::fmt::Write;
    use std::io::Read;
    let mut data = Vec::new();
    File::open(path)
        .and_then(|f| f.take(2049).read_to_end(&mut data))
        .map_err(|e| e.to_string())?;
    let mut hash = String::new();
    for byte in Sha1::digest(&data) {
        write!(hash, "{byte:02x}").unwrap();
    }
    // WinUAE rommgr.cpp, ROM id 321. This is a media identifier.
    if data.len() != 2048 || hash != "83b21d0c8b93fc9b9b3b287fde4ec8f3badac5a2" {
        return Err("Expected the 2048-byte 6570-036 keyboard ROM".into());
    }
    Ok(data)
}

fn keyboard(lab: &Lab) -> Result<bool, String> {
    let root = lab.work.path();
    let kb = root.join("keyboard.rom");
    let startup = lab.has("--synthetic-workbench");
    let private = lab.value("--workbench-rom");
    let stock = startup || private.is_some();
    let data = if let Some(path) = private {
        original(Path::new(path))?
    } else {
        firmware(startup)
    };
    write(&kb, data)?;
    println!("Keyboard ROM SHA-256 {}", digest(&kb)?);
    let mut extra = Extra {
        settings: vec![
            "keyboard_type=a500_6570-036".into(),
            format!("keyboard_rom_file={}", kb.display()),
        ],
        synchronous_denise: true,
        ..Extra::default()
    };
    let (rom, disk) = if stock {
        extra.settings.push("floppy0wp=false".into());
        (cold::media("a500")?, cold::stock()?.0)
    } else {
        let (_, program) = ports::programs()
            .find(|(name, _)| *name == "serialirq")
            .ok_or("Missing serialirq")?;
        let rom = root.join("probe.rom");
        let disk = root.join("empty.adf");
        write(&rom, pal::program(program.split_whitespace().skip(4)))?;
        write(&disk, vec![0; df0::ADF_BYTES])?;
        (rom, disk)
    };
    let scenario = Scenario {
        machine: Machine {
            rom,
            ..Machine::a500()
        },
        disk: Some(disk),
        replay: Replay::new(if stock { 89 } else { 1 }),
        checkpoints: vec![1],
    };
    cold::space(root, scenario.replay.fields)?;
    let original = digest(&scenario.win(lab, root, false, false, &extra)?)?;
    let trace = scenario.win(lab, root, true, false, &extra)?;
    if original != digest(&trace)? {
        return Err("Keyboard observers changed the CPU recording".into());
    }
    let log = read_log(root)?;
    let load = format!("Loaded 6500-1/6570-036 KB MCU ROM '{}'", kb.display());
    if !log.lines().any(|line| line == load) {
        return Err("WinUAE did not load the requested keyboard ROM".into());
    }
    let observed = inputs::events(&log)?;
    let edges = boot::transitions(&log)?;
    if stock {
        for line in observed {
            println!("{line}");
        }
        let limit = super::end_tick(&trace, 89, "WinUAE")?;
        scenario.candidate(root, limit, true, lab)?;
        return boot::compare_file(
            &trace,
            &root.join("dispatch.txt"),
            limit,
            "WinUAE",
            Some(edges),
        );
    }
    let reads = inputs::reads(
        &fs::read(scenario.machine.rom).map_err(|e| e.to_string())?,
        &disk::dispatches(&trace)?,
    )?;
    println!("Synthetic MCU {}", reads.join(" "));
    if !include_str!("../../cases/ports/keyboard-mcu.txt")
        .lines()
        .eq(observed.iter().map(String::as_str))
        || reads != ["fc1014 4", "fc101a 88", "fc219c 2", "fc21a2 88"]
    {
        return Err("Unexpected keyboard window".into());
    }
    println!("Exact KCLK, SDR, IRQ, PORTS and handshake window");
    Ok(false)
}

// A500 ECS photograph, deterministic OCS candidate at field 460, input SHA-256.
const TOD: [(&str, u16, u16, &str); 4] = [
    (
        "todcntA1",
        0x05cf,
        0x05cf,
        "03192d140006e5d53a3a8ec2aa3681a1950ff889d1a0ae463414ceda874f74c0",
    ),
    (
        "todcntB1",
        0x0571,
        0x0570,
        "fd11f7c607c5ecc1850b0907f1cae1ef6e7f0f09e011344db921ebcdeb60d5a1",
    ),
    (
        "todirqA1",
        0x0658,
        0x0659,
        "4f0e153b3aae30a70d4a49217c4b33c02c9fed8de4dc20968e21542a43b70ce0",
    ),
    (
        "todirqB1",
        0x0669,
        0x0669,
        "07e0cf6e017d286dfb09e028879d2c202585cd900be156aee8d415597068320f",
    ),
];
// A500 ECS photograph and input SHA-256. The published ser5 photograph is
// byte-identical to ser3 and therefore no evidence for that program.
const SERIAL: [(&str, u16, &str); 6] = [
    (
        "ser1",
        0x00a5,
        "68e76632c6b07e45c929e3379089f4281ec6520aabfa1ee6634c90ec97af8770",
    ),
    (
        "ser2",
        0x084b,
        "220b08624f694b03ceae0a3916187c742953d208c79fec59eedc51a9ff313c71",
    ),
    (
        "ser3",
        0x00aa,
        "7f6175fb5ad0f87de793348e3c231ba5a19b61c7c71bacb647d7cb34155e71e4",
    ),
    (
        "ser4",
        0x00a5,
        "4a34d64c5b36b585925c8b637254246b4f16fb8789bd8a6ab9002b95d3a3e7b5",
    ),
    (
        "ser6",
        0x088f,
        "67629030b2b7b9c2a8e5eb08402deafdfde3ce9a0ff2ddd8ea01a5a4ba698b7d",
    ),
    (
        "ser7",
        0x085a,
        "b119367cd27bfc43386d055b6b362d911215ecff16f1be0267dfcb3b68242323",
    ),
];

/// One vAmigaTS disk from reset with its decoded color bars.
struct Photo<'a> {
    lab: &'a Lab,
    tmp: tempfile::TempDir,
    scenario: Scenario,
    layout: video::Bars,
    values: Vec<u16>,
}
const PHOTO_START: u32 = 200;

/// Run one published disk from reset and keep the selected fields.
fn photographed(
    lab: &Lab,
    name: &str,
    hash: &str,
    fields: std::ops::RangeInclusive<u32>,
    limit: u64,
) -> Result<(tempfile::TempDir, Scenario), String> {
    let disks = Path::new(
        lab.value("--disks")
            .ok_or("Provide --disks PATH to the vAmigaTS folder")?,
    );
    let disk = disks.join(name).join(format!("{name}.adf"));
    if digest(&disk)? != hash {
        return Err(format!("{name}: unexpected SHA-256"));
    }
    let tmp = tempfile::tempdir_in(lab.work.path()).map_err(|e| e.to_string())?;
    let scenario = Scenario {
        machine: Machine {
            rom: cold::media("a500")?,
            ..Machine::a500()
        },
        disk: Some(disk),
        replay: Replay::new(*fields.end()),
        checkpoints: fields.collect(),
    };
    scenario.candidate(tmp.path(), limit, true, lab)?;
    Ok((tmp, scenario))
}

impl<'a> Photo<'a> {
    fn run(
        lab: &'a Lab,
        name: &str,
        hash: &str,
        end: u32,
        layout: video::Bars,
    ) -> Result<Self, String> {
        let (tmp, scenario) = photographed(lab, name, hash, PHOTO_START..=end, 262_500_000)?;
        let mut values = Vec::new();
        for &field in &scenario.checkpoints {
            let path = tmp.path().join(format!("window.{field}.bin"));
            let bytes = fs::read(&path).map_err(|e| e.to_string())?;
            values.push(video::sample(
                &bytes,
                field.into(),
                &path.to_string_lossy(),
                layout,
            )?);
        }
        Ok(Self {
            lab,
            tmp,
            scenario,
            layout,
            values,
        })
    }

    fn compare(&self, name: &str, photo: u16) -> Result<bool, String> {
        let (lab, root) = (self.lab, self.tmp.path());
        let mut different = false;
        for &engine in &lab.engines {
            let pixels = if engine == Engine::Win {
                let extra = Extra {
                    synchronous_denise: true,
                    ..Extra::default()
                };
                self.scenario.win(lab, root, false, true, &extra)?
            } else {
                self.scenario.fs_cpu(lab, root, &Extra::default())?;
                self.scenario.fs(lab, root, true, true, &Extra::default())?
            };
            let observed = video::reference_file(
                &pixels.to_string_lossy(),
                PHOTO_START.into(),
                self.values.len(),
                self.layout,
            )?;
            different |= video::compare_tod(
                name,
                engine.label(),
                &self.values,
                &observed,
                photo,
                PHOTO_START as usize,
            )?;
        }
        Ok(different)
    }
}

fn tod(lab: &Lab) -> Result<bool, String> {
    let mut different = false;
    cold::space(lab.work.path(), 576)?;
    for (name, photo, expected, hash) in TOD {
        let case = Photo::run(lab, name, hash, 460, video::TOD_BARS)?;
        different |=
            video::tod_regression(name, &case.values, photo, expected, PHOTO_START.into())?;
        different |= case.compare(name, photo)?;
    }
    Ok(different)
}

// Independent single-threaded candidates run side by side.
fn serial(lab: &Lab) -> Result<bool, String> {
    cold::space(lab.work.path(), 576)?;
    let runs = std::thread::scope(|scope| {
        SERIAL
            .map(|(name, _, hash)| {
                scope.spawn(move || Photo::run(lab, name, hash, 260, video::SERIAL_BARS))
            })
            .map(|run| {
                run.join()
                    .map_err(|_| "Candidate thread failed".to_owned())?
            })
    });
    let mut different = false;
    for ((name, photo, _), case) in SERIAL.into_iter().zip(runs) {
        let case = case?;
        let completed = (name == "ser3").then_some(photo | 0x0800);
        let start = PHOTO_START.into();
        different |= video::static_bars(name, &case.values, photo, completed, start);
        different |= case.compare(name, photo)?;
    }
    Ok(different)
}

// Kickstart starts the program near field 345. The picture is then static.
const AUDIO_FIELDS: std::ops::RangeInclusive<u32> = 352..=354;

/// Interrupt handlers paint bars while a Copper list drives channel 0. The
/// fixture lists the bars that agree with the A500 photographs.
fn audio(lab: &Lab) -> Result<bool, String> {
    cold::space(lab.work.path(), 576)?;
    let fixture = super::read(
        &lab.paths
            .root
            .join("tools/conformance/cases/audio/photos.txt"),
    )?;
    let lines: Vec<String> = fixture.lines().map(str::to_owned).collect();
    let cases: Vec<(&str, &str, &[String])> = lines
        .chunk_by(|_, next| next.as_bytes().get(2) == Some(&b' '))
        .map(|case| {
            let (name, hash) = case[0].split_once(' ').ok_or("Invalid photo case")?;
            Ok((name, hash, &case[1..]))
        })
        .collect::<Result<_, String>>()?;
    let mut different = cases.is_empty();
    // Each candidate is single-threaded. Leave cores for the host.
    for group in cases.chunks(8) {
        let runs: Vec<_> = std::thread::scope(|scope| {
            let mut threads = Vec::new();
            for &(name, hash, _) in group {
                let run = move || photographed(lab, name, hash, AUDIO_FIELDS, 203_000_000);
                threads.push(scope.spawn(run));
            }
            threads
                .into_iter()
                .map(|run| {
                    run.join()
                        .map_err(|_| "Candidate thread failed".to_owned())?
                })
                .collect()
        });
        for (&(name, _, photo), run) in group.iter().zip(runs) {
            let (tmp, scenario) = run?;
            let root = tmp.path();
            let mut bars = Vec::new();
            for field in AUDIO_FIELDS {
                let window = fs::read(root.join(format!("window.{field}.bin")))
                    .map_err(|e| e.to_string())?;
                bars = video::bar_runs(window.get(8..).unwrap_or_default())?;
                different |= video::compare_runs(name, &format!("photo {field}"), photo, &bars);
            }
            for &engine in &lab.engines {
                let pixels = if engine == Engine::Win {
                    let extra = Extra {
                        synchronous_denise: true,
                        ..Extra::default()
                    };
                    scenario.win(lab, root, false, true, &extra)?
                } else {
                    scenario.fs(lab, root, true, true, &Extra::default())?
                };
                let field = video::reference_field(&pixels, *AUDIO_FIELDS.end())?;
                let reference = video::bar_runs(&field)?;
                different |= video::compare_runs(name, engine.label(), &reference, &bars);
            }
        }
    }
    Ok(different)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_sender_and_startup_firmware_are_reproducible() {
        let path = tempfile::NamedTempFile::new().unwrap();
        for (startup, hash) in [
            (
                false,
                "a00738baf9b034ee9cbc457e66d3b52dd4ac8e213ab7dcfe0175fcf9e3ab68f3",
            ),
            (
                true,
                "6e3962348043a0a74874676484781d9037516fced39b76ec0edb9a4e3d562ca5",
            ),
        ] {
            write(path.path(), firmware(startup)).unwrap();
            assert_eq!(digest(path.path()).unwrap(), hash);
            assert!(original(path.path()).is_err());
        }
    }
}
