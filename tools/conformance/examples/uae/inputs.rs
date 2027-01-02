//! Input samples use the destination register at the following dispatch.
use super::{
    disk,
    lab::{Engine, Lab, Probe},
    native, verdict,
};
use rumiga_conformance::{pal, ports};
use sha2::{Digest, Sha256};
use std::fmt::Write;

pub fn reads(rom: &[u8], rows: &[String]) -> Result<Vec<String>, String> {
    let mut samples = Vec::new();
    for pair in rows.windows(2) {
        let pc = pair[0].split_whitespace().nth(2).ok_or("Missing PC")?;
        let offset = usize::from_str_radix(pc, 16)
            .ok()
            .and_then(|a| a.checked_sub(0x00fc_0000))
            .ok_or("PC outside input ROM")?;
        let bytes = rom.get(offset..offset + 2).ok_or("PC outside input ROM")?;
        let op = u16::from_be_bytes([bytes[0], bytes[1]]);
        let (reg, mask) = match op {
            0x4e71 | 0x13fc | 0x33fc | 0x0279 => continue,
            0x1039 => (6, 0xff),
            0x1239 => (7, 0xff),
            0x3039 => (6, 0xffff),
            0x3239 => (7, 0xffff),
            _ => return Err(format!("{pc} unexpected opcode {op}")),
        };
        let value = pair[1]
            .split_whitespace()
            .nth(reg)
            .ok_or("Missing MOVE result")?;
        let sample = u32::from_str_radix(value, 16).map_err(|e| e.to_string())? & mask;
        samples.push(format!("{pc} {sample:x}"));
    }
    if samples.is_empty() {
        return Err("Missing input reads".into());
    }
    Ok(samples)
}

pub fn events(log: &str) -> Result<Vec<String>, String> {
    let mut loaded = false;
    let mut result = Vec::new();
    for line in log.lines() {
        let Some(event) = line.strip_prefix("KT ") else {
            continue;
        };
        let fields: Vec<_> = event.split_whitespace().collect();
        let [tick, kind, value] = fields[..] else {
            return Err("Malformed keyboard event".into());
        };
        if kind == "load" {
            if value != "1" || !result.is_empty() {
                return Err("Unexpected keyboard type or late MCU reset".into());
            }
            loaded = true;
        } else {
            result.push(format!("{tick} {kind} {value}"));
        }
    }
    if !loaded || !result.iter().any(|line| line.contains(" edge ")) {
        return Err("Missing A500 MCU load or KCLK transitions".into());
    }
    Ok(result)
}

fn windows(revision: &str, suite: &str, fixture: &str, actual: &[String]) -> Result<(), String> {
    let valid = if revision == "877cde8bb3df2c141b5c0847f40da7ca04b30189" {
        fixture.lines().eq(actual.iter().map(String::as_str))
    } else if suite == "sync" && revision == "984875027c38d332261809b58fafce53306f1a61" {
        // This revision changes four rows. Bind the entire ordered suite.
        let mut digest = Sha256::new();
        for row in actual {
            digest.update(row);
            digest.update(b"\n");
        }
        let mut hash = String::new();
        for byte in digest.finalize() {
            write!(hash, "{byte:02x}").unwrap();
        }
        hash == "44517d94baf0b63f81a76dc5bd5a454f758efd506ab47af001f311048e038411"
    } else {
        return Err(format!("Unverified WinUAE revision {revision} for {suite}"));
    };
    if !valid {
        return Err(format!(
            "WinUAE {revision} does not reproduce the frozen {suite} windows"
        ));
    }
    Ok(())
}

fn samples(
    name: &str,
    label: &str,
    program: &[u8],
    expected: &[String],
    actual: &[String],
    floating: Option<&[String]>,
) -> Result<bool, String> {
    let mut different = verdict(name, &format!("{label} CPU"), expected, actual);
    let samples = reads(program, expected)?;
    different |= verdict(
        name,
        &format!("{label} reads"),
        &samples,
        &reads(program, actual)?,
    );
    if let Some(floating) = floating {
        // A sensitivity control is diagnostic only.
        verdict(
            name,
            &format!("{label} floating"),
            &samples,
            &reads(program, floating)?,
        );
    }
    Ok(different)
}

fn recording(program: &str) -> Result<Option<String>, String> {
    let args: Vec<_> = program.split_whitespace().take(4).collect();
    let [kind, x, y, buttons] = args[..] else {
        return Err("Missing input arguments".into());
    };
    let events = match kind {
        "mouse" => {
            let mask = buttons.parse::<u8>().map_err(|e| e.to_string())?;
            format!("1 mouse {x} {y}\n1 buttons {} {}", mask & 1, mask >> 1)
        }
        "stick" => format!("1 stick {x} {buttons}"),
        "keys" | "none" => return Ok(None),
        _ => return Err(format!("Unknown port device {kind}")),
    };
    Ok(Some(format!(
        "rumiga.input-recording.v1\n{events}\n2 mouse 0 0\n"
    )))
}

pub fn compare(lab: &Lab) -> Result<bool, String> {
    let sync = lab.suite == "sync";
    let polled = lab.has("--polled-keyboard");
    let programs: Vec<_> = if sync {
        ports::sync_programs().collect()
    } else {
        ports::programs().collect()
    };
    let mut different = false;
    let mut frozen = Vec::new();
    for (name, program) in programs {
        let rom = pal::program(program.split_whitespace().skip(4));
        let input = recording(program)?;
        let mut probe = Probe::new(
            &rom,
            if input.is_some() {
                3
            } else if sync {
                2
            } else {
                1
            },
        );
        probe.input = input;
        probe.keys = program.starts_with("keys ");
        let candidate = ports::observe(program, false, polled);
        let floating = (!sync).then(|| ports::observe(program, true, polled));
        for &engine in &lab.engines {
            let capture = lab.paired(engine, &probe)?;
            let expected = disk::dispatches(&capture.trace)?;
            if engine == Engine::Win {
                frozen.push(name.into());
                frozen.extend(disk::compact(&expected)?);
            }
            different |= samples(
                name,
                engine.label(),
                &rom,
                &expected,
                &candidate,
                floating.as_deref(),
            )?;
        }
    }
    let fixture = super::read(
        &lab.paths
            .root
            .join("tools/conformance/cases")
            .join(&lab.suite)
            .join("windows.txt"),
    )?;
    windows(native::REVISION, &lab.suite, &fixture, &frozen)?;
    Ok(different)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_width_register_and_rmw_are_distinct() {
        let rows = [
            "32 pc fc0008 2700 0 0 0 0 4000",
            "152 pc fc000e 2708 0 0 abcd55 0 4000",
            "224 pc fc0014 2708 0 0 abcd55 12fabc 4000",
        ]
        .map(str::to_string);
        let extract = |words: &str| reads(&pal::program(words.split_whitespace()), &rows);
        assert_eq!(
            extract("1039 00bf ec01 3239 00df f012").unwrap(),
            ["fc0008 55", "fc000e fabc"]
        );
        assert_eq!(
            extract("0279 0000 0000 1239 0000 0000").unwrap(),
            ["fc000e bc"]
        );
        assert!(extract("1039 00bf ec01 4e75").is_err());
    }
    #[test]
    fn floating_is_diagnostic_only() {
        let a = ["32 pc fc0008 0 0 0 0 0 0", "48 pc fc000e 0 0 0 1 0 0"].map(str::to_string);
        let b = ["32 pc fc0008 0 0 0 0 0 0", "48 pc fc000e 0 0 0 2 0 0"].map(str::to_string);
        let image = pal::program("1039 0000 0000".split_whitespace());
        assert!(!samples("buttons", "FS-UAE", &image, &a, &a, Some(&b)).unwrap());
        assert!(samples("buttons", "FS-UAE", &image, &a, &b, Some(&a)).unwrap());
    }
    #[test]
    fn windows_are_revision_bound_and_ordered() {
        let rows = ["a".to_string(), "b".to_string()];
        assert!(windows(native::REVISION, "ports", "a\nb", &rows).is_ok());
        assert!(windows(native::REVISION, "ports", "b\na", &rows).is_err());
        assert!(windows("unknown", "ports", "a\nb", &rows).is_err());
    }
    #[test]
    fn mcu_requires_load_and_clock() {
        assert_eq!(events("KT 0 load 1\nKT 1 edge 0").unwrap(), ["1 edge 0"]);
        for invalid in [
            "KT 0 load 1",
            "KT 0 load 0\nKT 1 edge 0",
            "KT 2 edge 1",
            "KT 2 edge 1\nKT 3 load 1",
        ] {
            assert!(events(invalid).is_err());
        }
    }
}
