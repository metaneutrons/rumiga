//! Disk and shared DMA analysis for captured UAE traces.
use super::{
    lab::{Capture, Engine, Lab, Probe},
    verdict,
};
use rumiga_conformance::{audio, bitplanes, blitter, copper, df0, pal, sprites};
use std::path::Path;
pub fn dispatches(value: &Path) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let mut terminal = false;
    for row in super::rows(value)? {
        let row = row?;
        if row[0] != 0 {
            continue;
        }
        result.push(super::dispatch(&row));
        if row[3] == 0x60fe {
            terminal = true;
            break;
        }
    }
    if !terminal {
        return Err("Missing terminal branch".into());
    }
    Ok(result)
}

pub fn compact(rows: &[String]) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let mut previous: Option<&str> = None;
    let mut last_tick = 0_u64;
    let mut last_address = 0_u32;
    let mut saved_registers: Vec<&str> = Vec::new();
    let mut count = 0_usize;
    for row in rows {
        let fields: Vec<_> = row.split_whitespace().collect();
        if fields.len() < 3 || fields[1] != "pc" {
            return Err(format!("Malformed dispatch row: {row}"));
        }
        let tick = fields[0]
            .parse::<u64>()
            .map_err(|_| format!("Malformed dispatch tick in {row}"))?;
        let address = u32::from_str_radix(fields[2], 16)
            .map_err(|_| format!("Malformed dispatch PC in {row}"))?;
        let registers = &fields[3..];
        if previous.is_some()
            && (tick.checked_sub(last_tick) != Some(16)
                || address.checked_sub(last_address) != Some(2)
                || registers != saved_registers)
        {
            result.push(format!("{count} {}", previous.unwrap_or("None")));
            count = 0;
        }
        if count == 0 {
            previous = Some(row);
        }
        last_tick = tick;
        last_address = address;
        saved_registers = registers.to_vec();
        count += 1;
    }
    result.push(format!("{count} {}", previous.unwrap_or("None")));
    Ok(result)
}

fn project_df_log(
    case: &str,
    reference: &str,
    log: &str,
    initial: Option<u64>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let mut bus = Vec::new();
    let mut requests = Vec::new();
    let mut first = None;
    for line in log
        .lines()
        .filter(|line| line.starts_with("DF ") && !line.starts_with("DF 0 "))
    {
        let event = line
            .strip_prefix("DF ")
            .ok_or_else(|| format!("Malformed DF log line: {line}"))?;
        let mut fields = event.split_whitespace();
        let tick = fields
            .next()
            .ok_or_else(|| format!("Malformed DF log line: {line}"))?;
        let kind = fields
            .next()
            .ok_or_else(|| format!("Malformed DF log line: {line}"))?;
        let raw_value = fields
            .next()
            .ok_or_else(|| format!("Malformed DF log line: {line}"))?;
        if fields.next().is_some() {
            return Err(format!("Malformed DF log line: {line}"));
        }
        let at = tick
            .parse::<u64>()
            .map_err(|_| format!("Malformed DF tick: {line}"))?;
        let value = u64::from_str_radix(raw_value, 16)
            .map_err(|_| format!("Malformed DF value: {line}"))?;
        if matches!(kind, "motion" | "start") {
            if first.is_none() {
                first = Some(value);
            }
            println!("{case} {reference} {kind} {at} cell {value}");
        } else if kind == "irq" {
            let mask = value;
            if mask & 0x1020 != 0 {
                requests.push(format!("{at} request {:x}", mask & 0x1020));
            }
            if mask & 2 != 0 {
                bus.push(format!("{at} irq 2"));
            }
        } else {
            bus.push(event.to_owned());
        }
    }
    if let Some(expected) = initial
        && first != Some(expected)
    {
        return Err(format!(
            "{case}: expected initial cell {expected}, observed {}",
            first.map_or_else(|| "None".into(), |value| value.to_string())
        ));
    }
    Ok((bus, requests))
}

#[derive(Default)]
struct CandidateCase {
    cpu: Vec<String>,
    events: Vec<String>,
    requests: Vec<String>,
}

fn event_tick(line: &str) -> Result<u64, String> {
    line.split_whitespace()
        .next()
        .ok_or_else(|| format!("Malformed event row: {line}"))?
        .parse()
        .map_err(|_| format!("Malformed event tick: {line}"))
}

fn through_terminal(
    events: impl IntoIterator<Item = String>,
    rows: &[String],
) -> Result<Vec<String>, String> {
    let terminal = event_tick(rows.last().ok_or("Missing terminal dispatch")?)?;
    let mut window = Vec::new();
    for line in events {
        if event_tick(&line)? <= terminal {
            window.push(line);
        }
    }
    Ok(window)
}

fn request_verdict(case: &str, expected: &[String], actual: &[String]) -> bool {
    (!expected.is_empty() || !actual.is_empty())
        && verdict(case, "WinUAE VERTB/DSKSYN", expected, actual)
}

fn check_frozen(case: &str, expected: &[String], actual: &[String]) -> Result<(), String> {
    if let rumiga_conformance::compare::Verdict::Different {
        index,
        expected,
        actual,
        ..
    } = rumiga_conformance::compare::compare(expected, actual)
    {
        return Err(format!(
            "{case}: frozen window differs at line {} (expected {}, observed {})",
            index + 1,
            expected.map_or("<end>", String::as_str),
            actual.map_or("<end>", String::as_str)
        ));
    }
    if expected.is_empty() {
        return Err(format!("{case}: missing frozen window"));
    }
    Ok(())
}

// The ejection and CLXDAT probes both leave two readbacks in D0/D1.
pub fn readbacks(case: &str, stream: &str, expected: &str, actual: &str) -> Result<bool, String> {
    fn registers(row: &str) -> Result<[&str; 2], String> {
        let mut fields = row.split_whitespace().skip(6);
        Ok([
            fields.next().ok_or("Missing D0")?,
            fields.next().ok_or("Missing D1")?,
        ])
    }
    Ok(verdict(
        case,
        stream,
        &registers(expected)?,
        &registers(actual)?,
    ))
}

fn check_eject_origin(value: &Path) -> Result<(), String> {
    for row in super::rows(value)? {
        let row = row?;
        if row[0] == 1 {
            if u64::from(row[5]) * 4 != 564_784 {
                return Err("Unexpected eject field origin".into());
            }
            return Ok(());
        }
    }
    Err("Missing eject field marker".into())
}

fn win_disk(
    name: &str,
    capture: &Capture,
    fixture: &str,
    initial: u64,
    candidate: &CandidateCase,
) -> Result<bool, String> {
    let rows = dispatches(&capture.trace)?;
    let (bus, edges) = project_df_log(name, "WinUAE", &capture.log, Some(initial))?;
    let mut measured = compact(&rows)?;
    measured.extend_from_slice(&bus);
    check_frozen(
        name,
        &fixture.lines().map(str::to_owned).collect::<Vec<_>>(),
        &measured,
    )?;
    let mut different =
        request_verdict(name, &through_terminal(edges, &rows)?, &candidate.requests);
    different |= verdict(name, "WinUAE CPU", &rows, &candidate.cpu);
    if name == "eject" {
        check_eject_origin(&capture.trace)?;
        if !bus.is_empty() || !candidate.events.is_empty() {
            return Err("Unexpected DMA during eject".into());
        }
        different |= readbacks(
            name,
            "WinUAE CIA-A",
            terminal(&rows)?,
            terminal(&candidate.cpu)?,
        )?;
    } else {
        different |= verdict(name, "WinUAE disk", &bus, &candidate.events);
    }
    Ok(different)
}

fn terminal(rows: &[String]) -> Result<&str, String> {
    rows.last()
        .map(String::as_str)
        .ok_or_else(|| "Missing terminal dispatch".into())
}

fn fs_disk(
    name: &str,
    capture: &Capture,
    initial: u64,
    candidate: &CandidateCase,
) -> Result<bool, String> {
    let rows = dispatches(&capture.trace)?;
    let (bus, _) = project_df_log(name, "FS-UAE", &capture.log, Some(initial))?;
    let mut different = false;
    let left = terminal(&rows)?;
    let right = terminal(&candidate.cpu)?;
    if name == "eject" {
        different |= readbacks(name, "FS-UAE CIA-A", left, right)?;
    } else if bus.is_empty() {
        return Err("Missing FS-UAE DSKLEN probe".into());
    }
    different |= verdict(name, "FS-UAE CPU", &rows, &candidate.cpu);
    if name != "eject" {
        let selected = candidate
            .events
            .iter()
            .filter(|line| matches!(line.split_whitespace().nth(1), Some("len" | "ram")))
            .cloned()
            .collect::<Vec<_>>();
        different |= verdict(name, "FS-UAE DSKLEN/RAM", &bus, &selected);
    }
    println!("{name} FS-UAE grants UNOBSERVED terminal registers {left} candidate {right}");
    Ok(different)
}

pub fn df0(lab: &Lab) -> Result<bool, String> {
    let reader = if lab.has("--buffered") {
        df0::Reader::Buffered
    } else {
        df0::Reader::Spindle
    };
    let mut different = false;
    for (name, fixture) in df0::CASES {
        let rom = df0::program(name);
        let mut probe = Probe::new(
            &rom,
            if matches!(name, "eject" | "latches") {
                2
            } else {
                1
            },
        );
        if name == "eject" {
            probe.replay.swaps.push((1, super::native::Swap::Eject));
        }
        for &engine in &lab.engines {
            let cell = if engine == Engine::Win {
                df0::insertion_cell()
            } else {
                0
            };
            let (cpu, events, requests) = df0::observe(name, cell, reader);
            let candidate = CandidateCase {
                cpu,
                events,
                requests,
            };
            let capture = lab.paired(engine, &probe)?;
            different |= match engine {
                Engine::Win => win_disk(name, &capture, fixture, cell as u64, &candidate)?,
                Engine::Fs => fs_disk(name, &capture, cell as u64, &candidate)?,
            };
        }
    }
    Ok(different)
}

fn dma_event_lines(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.strip_prefix("DMA ").map(str::to_owned))
        .collect()
}

fn fs_details(name: &str, details: &[&str], bus: &mut Vec<String>) {
    let detail = |line: &String| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|k| details.contains(&k))
    };
    let extra: Vec<_> = bus.iter().filter(|line| detail(line)).cloned().collect();
    if !extra.is_empty() {
        println!("{name} FS-UAE detail {}", extra.join(" "));
        bus.retain(|line| !detail(line));
    }
}

fn fs_dma(name: &str, kind: &str, bus: &[String], candidate: &CandidateCase) -> bool {
    let events = candidate
        .events
        .iter()
        .filter(|line| line.split_whitespace().nth(1) == Some(kind))
        .cloned()
        .collect::<Vec<_>>();
    let label = if kind == "fetch" {
        "FS-UAE fetches"
    } else {
        "FS-UAE writes"
    };
    let different = verdict(name, label, bus, &events);
    if !events.is_empty() || !bus.is_empty() {
        // Keep the untimed values diagnostic independent of the strict bus verdict.
        let values = |items: &[String]| {
            items
                .iter()
                .map(|line| {
                    line.split_whitespace()
                        .skip(2)
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        verdict(name, "FS-UAE values", &values(bus), &values(&events));
    }
    different
}

pub fn dma(lab: &Lab) -> Result<bool, String> {
    type Observer = fn(&str) -> (Vec<String>, Vec<String>);
    type Image = fn(&str) -> Vec<u8>;
    let (programs, image, observe, fs_event): (Vec<_>, Image, Observer, &str) =
        match lab.suite.as_str() {
            "bitplanes" => (
                bitplanes::programs().collect(),
                bitplanes::image,
                bitplanes::observe,
                "fetch",
            ),
            "copper" => (
                copper::programs().collect(),
                copper::image,
                copper::observe,
                "move",
            ),
            "audio" => (
                audio::programs().collect(),
                |s| pal::program(s.split_whitespace()),
                audio::observe,
                "level",
            ),
            "blitter" => (
                blitter::programs().collect(),
                |s| pal::program(s.split_whitespace()),
                blitter::observe,
                "D",
            ),
            "sprites" => (
                sprites::programs().collect(),
                bitplanes::image,
                sprites::observe,
                "fetch",
            ),
            _ => return Err("Expected DMA suite".into()),
        };
    let mut frozen = Vec::new();
    let mut different = false;
    for (name, program) in programs {
        let rom = image(program);
        let (cpu, events) = observe(program);
        let candidate = CandidateCase {
            cpu,
            events,
            requests: Vec::new(),
        };
        for &engine in &lab.engines {
            let reference = engine.label();
            let capture = lab.paired(engine, &Probe::new(&rom, 2))?;
            let rows = dispatches(&capture.trace)?;
            let mut bus = through_terminal(dma_event_lines(&capture.log), &rows)?;
            if lab.suite == "audio" {
                audio::sort(&mut bus);
            }
            if engine == Engine::Win {
                frozen.push(name.to_owned());
                frozen.extend(compact(&rows)?);
                frozen.extend_from_slice(&bus);
            } else if lab.suite == "blitter" {
                fs_details(name, &["start", "init", "A"], &mut bus);
            }
            different |= verdict(name, &format!("{reference} CPU"), &rows, &candidate.cpu);
            if lab.suite == "sprites" {
                different |= readbacks(
                    name,
                    &format!("{reference} CLXDAT"),
                    terminal(&rows)?,
                    terminal(&candidate.cpu)?,
                )?;
            }
            different |= if reference == "WinUAE" {
                verdict(name, "WinUAE bus", &bus, &candidate.events)
            } else {
                fs_dma(name, fs_event, &bus, &candidate)
            };
        }
    }
    let fixture = super::read(
        &lab.paths
            .root
            .join("tools/conformance/cases")
            .join(&lab.suite)
            .join("windows.txt"),
    )?;
    check_frozen(
        "WinUAE measurements",
        &fixture.lines().map(str::to_owned).collect::<Vec<_>>(),
        &frozen,
    )?;
    Ok(different)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_matches_consecutive_nop_runs_and_keeps_empty_shape() {
        let rows = vec![
            "32 pc fc0008 2700 0 0 0 0 4000".into(),
            "48 pc fc000a 2700 0 0 0 0 4000".into(),
            "64 pc fc000c 2700 0 0 0 0 4000".into(),
            "96 pc fc000e 2700 0 0 0 0 4000".into(),
        ];
        assert_eq!(
            compact(&rows).unwrap(),
            [
                "3 32 pc fc0008 2700 0 0 0 0 4000",
                "1 96 pc fc000e 2700 0 0 0 0 4000",
            ]
        );
        assert_eq!(compact(&[]).unwrap(), ["0 None"]);
    }

    #[test]
    fn df_log_projection_preserves_disk_and_interrupt_boundaries() {
        let log = "DF 0 motion 3\nDF 12 motion 34\nDF 20 len 8006\nDF 28 irq 1022\nDF 36 irq 2\n";
        let (bus, requests) = project_df_log("read", "WinUAE", log, Some(0x34)).unwrap();
        assert_eq!(bus, ["20 len 8006", "28 irq 2", "36 irq 2"]);
        assert_eq!(requests, ["28 request 1020"]);
    }

    #[test]
    fn empty_vertb_streams_are_silent_but_nonempty_streams_compare() {
        assert!(!request_verdict("empty", &[], &[]));
        assert!(request_verdict(
            "difference",
            &["12 request 20".into()],
            &[]
        ));
    }

    #[test]
    fn frozen_windows_reject_any_difference() {
        assert!(check_frozen("probe", &["a".into()], &["a".into()]).is_ok());
        assert!(check_frozen("probe", &["a".into()], &["b".into()]).is_err());
    }
    #[test]
    fn late_writes_and_changed_collision_words_fail_independently() {
        let candidate = CandidateCase {
            events: vec!["24 fetch 1 3000 33".into()],
            ..CandidateCase::default()
        };
        assert!(!fs_dma("test", "fetch", &candidate.events, &candidate));
        assert!(fs_dma(
            "test",
            "fetch",
            &["28 fetch 1 3000 33".into()],
            &candidate
        ));
        let row = "24 pc fc0008 2700 0 0 0 1 4000";
        assert!(!readbacks("test", "CLXDAT", row, &row.replace("24", "28")).unwrap());
        assert!(readbacks("test", "CLXDAT", row, &row.replace("1 4000", "0 4000")).unwrap());
        assert!(readbacks("test", "CLXDAT", row, "").is_err());
    }
}
