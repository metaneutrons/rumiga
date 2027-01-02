//! Disk and shared DMA analysis for captured UAE traces.
use super::{array, text, verdict};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn strings(data: &Value, key: &str) -> Result<Vec<String>, String> {
    data.get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("Missing {key}"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("Invalid {key} entry"))
        })
        .collect()
}

pub fn dispatches(value: &Value) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let mut terminal = false;
    for row in super::rows(super::file(value)?)? {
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

fn parse_df_candidate(raw: &str) -> Result<(u64, BTreeMap<String, CandidateCase>), String> {
    let mut lines = raw.lines();
    let first = lines.next().ok_or("Missing candidate cell")?;
    let initial = first
        .strip_prefix("cell ")
        .ok_or_else(|| format!("Unexpected candidate heading {first}"))?
        .parse::<u64>()
        .map_err(|_| "Invalid candidate cell")?;
    Ok((initial, parse_cases(lines)?))
}

fn parse_cases<'a>(
    lines: impl Iterator<Item = &'a str>,
) -> Result<BTreeMap<String, CandidateCase>, String> {
    let mut cases = BTreeMap::<String, CandidateCase>::new();
    for line in lines {
        let (name, row) = line
            .split_once(' ')
            .ok_or_else(|| format!("Malformed candidate row {line}"))?;
        let case = cases.entry(name.into()).or_default();
        match row
            .split_whitespace()
            .nth(1)
            .ok_or("Malformed candidate row")?
        {
            "request" => case.requests.push(row.to_owned()),
            "pc" => case.cpu.push(row.to_owned()),
            _ => case.events.push(row.to_owned()),
        }
    }
    if cases.is_empty() || cases.values().any(|case| case.cpu.is_empty()) {
        return Err("Missing candidate dispatches".into());
    }
    Ok(cases)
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

fn check_eject_origin(value: &Value) -> Result<(), String> {
    for row in super::rows(super::file(value)?)? {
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

fn observed_cpu(item: &Value, plain: &str, tapped: &str) -> Result<Vec<String>, String> {
    let base = &item[plain];
    if super::bytes(base)? != super::bytes(&item[tapped])? {
        return Err(format!(
            "{}: {tapped} changed dispatches",
            text(item, "name")?
        ));
    }
    dispatches(base)
}

fn win_disk(item: &Value, initial: u64, candidate: &CandidateCase) -> Result<bool, String> {
    let name = text(item, "name")?;
    let rows = observed_cpu(item, "baseline", "win_trace")?;
    let (bus, edges) = project_df_log(name, "WinUAE", text(item, "win_log")?, Some(initial))?;
    let mut measured = compact(&rows)?;
    measured.extend_from_slice(&bus);
    check_frozen(name, &strings(item, "frozen")?, &measured)?;
    let mut different =
        request_verdict(name, &through_terminal(edges, &rows)?, &candidate.requests);
    different |= verdict(name, "WinUAE CPU", &rows, &candidate.cpu);
    if name == "eject" {
        check_eject_origin(&item["baseline"])?;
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

fn fs_disk(item: &Value, initial: u64, candidate: &CandidateCase) -> Result<bool, String> {
    let name = text(item, "name")?;
    let rows = observed_cpu(item, "fs_baseline", "fs_trace")?;
    let (bus, _) = project_df_log(name, "FS-UAE", text(item, "fs_log")?, Some(initial))?;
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

fn compare_df0(data: &Value) -> Result<Value, String> {
    let (initial, mut win) = parse_df_candidate(text(data, "win_output")?)?;
    let fs = data
        .get("fs_output")
        .filter(|v| !v.is_null())
        .map(|_| parse_df_candidate(text(data, "fs_output")?))
        .transpose()?;
    if let Some((_, cases)) = &fs
        && cases.keys().ne(win.keys())
    {
        return Err("Different candidate program sets".into());
    }
    let mut different = false;
    for item in array(data, "observations")? {
        let name = text(item, "name")?;
        let candidate = win
            .remove(name)
            .ok_or_else(|| format!("Missing or repeated candidate case {name}"))?;
        different |= win_disk(item, initial, &candidate)?;
        if let Some((index, cases)) = &fs {
            different |= fs_disk(item, *index, &cases[name])?;
        }
    }
    if !win.is_empty() {
        return Err(format!("Unobserved candidate cases {:?}", win.keys()));
    }
    Ok(json!(different))
}

fn dma_event_lines(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.strip_prefix("DMA ").map(str::to_owned))
        .collect()
}

fn fs_details(name: &str, details: &[String], bus: &mut Vec<String>) {
    let detail = |line: &String| {
        line.split_whitespace()
            .nth(1)
            .is_some_and(|k| details.iter().any(|d| d == k))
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
                .map(|line| json!(line.split_whitespace().skip(2).collect::<Vec<_>>()))
                .collect::<Vec<_>>()
        };
        verdict(name, "FS-UAE values", &values(bus), &values(&events));
    }
    different
}

fn compare_dma(data: &Value) -> Result<Value, String> {
    let candidates = parse_cases(text(data, "candidate")?.lines())?;
    let fs_event = text(data, "fs_event")?;
    let details = strings(data, "fs_detail")?;
    let mut used = BTreeSet::new();
    let mut frozen = Vec::new();
    let mut different = false;
    let collisions = data["collisions"]
        .as_bool()
        .ok_or("Missing collision mode")?;
    let fs = data["fs"].as_bool().ok_or("Missing reference set")?;
    for item in array(data, "observations")? {
        let name = text(item, "name")?;
        let reference = text(item, "reference")?;
        if !(reference == "WinUAE" || fs && reference == "FS-UAE")
            || !used.insert((name, reference))
        {
            return Err(format!("Unexpected DMA observation {name} {reference}"));
        }
        let candidate = candidates
            .get(name)
            .ok_or_else(|| format!("Missing candidate case {name}"))?;
        let rows = observed_cpu(item, "baseline", "repeat")?;
        let mut bus = through_terminal(dma_event_lines(text(item, "log")?), &rows)?;
        if reference == "WinUAE" {
            frozen.push(name.to_owned());
            frozen.extend(compact(&rows)?);
            frozen.extend_from_slice(&bus);
        } else {
            fs_details(name, &details, &mut bus);
        }
        different |= verdict(name, &format!("{reference} CPU"), &rows, &candidate.cpu);
        if collisions {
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
            fs_dma(name, fs_event, &bus, candidate)
        };
    }
    if used.len() != candidates.len() * (1 + usize::from(fs)) {
        return Err("Missing DMA observations".into());
    }
    check_frozen("WinUAE measurements", &strings(data, "frozen")?, &frozen)?;
    Ok(json!(different))
}

pub fn evaluate(op: &str, data: &Value) -> Result<Value, String> {
    match op {
        "disk.dispatches" => Ok(json!(dispatches(&data["cpu"])?)),
        "disk.df0.compare" => compare_df0(data),
        "disk.dma.compare" => compare_dma(data),
        _ => Err(format!("Unknown operation {op}")),
    }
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
    fn candidate_parser_splits_cpu_disk_and_request_streams() {
        let (_, cases) = parse_df_candidate(
            "cell 17\nread 20 pc fc0008 2700 0 0 0 0 4000\nread 28 len 8006\nread 36 request 20\n",
        )
        .unwrap();
        let case = &cases["read"];
        assert_eq!(case.cpu.len(), 1);
        assert_eq!(case.events, ["28 len 8006"]);
        assert_eq!(case.requests, ["36 request 20"]);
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
    fn both_engines_must_supply_every_dma_window_once() {
        let path = tempfile::NamedTempFile::new().unwrap();
        let mut row = [0u32; 29];
        row[2] = 0x00fc_0008;
        row[3] = 0x60fe;
        row[5] = 8;
        std::fs::write(
            path.path(),
            row.into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
        )
        .unwrap();
        let sample = |reference| {
            json!({"name":"probe","reference":reference,
            "baseline":path.path(), "repeat":path.path(),"log":"DMA 24 fetch 1 3000 33\nDMA 40 fetch 2 3002 44"})
        };
        let mut data = json!({
            "candidate":"probe 32 pc fc0008 0 0 0 0 0 0\nprobe 24 fetch 1 3000 33",
            "fs_event":"fetch", "fs_detail":[], "collisions":false, "fs":true,
            "observations":[sample("WinUAE"),sample("FS-UAE")],
            "frozen":["probe","1 32 pc fc0008 0 0 0 0 0 0","24 fetch 1 3000 33"]
        });
        assert_eq!(compare_dma(&data).unwrap(), json!(false));
        // FS-UAE still sees the same word. A late write must fail the timed comparison.
        data["observations"][1]["log"] = json!("DMA 28 fetch 1 3000 33");
        assert_eq!(compare_dma(&data).unwrap(), json!(true));
        data["observations"][1] = sample("WinUAE");
        assert!(compare_dma(&data).is_err());
        data["observations"] = json!([sample("WinUAE")]);
        assert!(compare_dma(&data).is_err());
    }
}
