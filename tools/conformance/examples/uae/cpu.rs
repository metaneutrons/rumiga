//! Synthetic CPU windows. `WinUAE` exposes STOP polling, `FS-UAE` only the endpoints.
use super::{dispatch, file, number, rows, text};
use rumiga_conformance::compare::{Verdict, compare};
use serde_json::{Value, json};
use std::fmt::Write;

use super::CpuRow as Row;

fn window(data: &Value) -> Result<String, String> {
    let name = text(data, "name")?;
    let start = number(data, "start")?;
    let count = usize::try_from(number(data, "count")?).map_err(|e| e.to_string())?;
    let mut events = Vec::new();
    for line in text(data, "log")?
        .lines()
        .filter_map(|s| s.strip_prefix("M2 "))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [coarse, kind, address, remainder] = fields[..] else {
            return Err(format!("Malformed M2 event {line}"));
        };
        let remainder = remainder.parse::<i64>().map_err(|e| e.to_string())?;
        if remainder % 64 != 0 {
            return Err("Sub-tick observation".into());
        }
        let tick = coarse.parse::<i64>().map_err(|e| e.to_string())? + remainder / 64;
        events.push((
            tick,
            kind,
            u64::from_str_radix(address, 16).map_err(|e| e.to_string())?,
        ));
    }
    let warm = name == "warm";
    let begin = events
        .iter()
        .enumerate()
        .filter(|(_, (_, kind, addr))| *kind == "pc" && *addr == start)
        .nth(if warm { 2 } else { 0 })
        .ok_or("Missing window entry")?
        .0;
    let end = events
        .iter()
        .enumerate()
        .skip(begin)
        .filter(|(_, (_, kind, _))| *kind == "pc")
        .nth(count)
        .ok_or("Truncated CPU window")?
        .0;
    let origin = if warm { events[begin].0 } else { 0 };
    let mut out = name.to_owned();
    for &(tick, kind, addr) in &events[if name == "cold" { 0 } else { begin }..=end] {
        if matches!(kind, "pc" | "strobe") || matches!(name, "cold" | "warm") {
            write!(out, " {}:{kind}:{addr:x}", tick - origin).unwrap();
        }
    }
    Ok(out)
}

fn prelude() -> impl Iterator<Item = String> {
    (0..600).map(|i| {
        format!(
            "{} pc {:x} 2700 0 0 0 0 4000",
            32 + 16 * i,
            0x00fc_0008 + 2 * i
        )
    })
}

fn extract(cpu: &[Row], log: &str) -> Result<Vec<String>, String> {
    let mut iter = cpu.iter();
    for (i, want) in prelude().enumerate() {
        let row = iter.next().ok_or("Truncated reset prelude")?;
        if row[3] != 0x4e71 || dispatch(row) != want {
            return Err(format!("Reset NOP divergence at {i}"));
        }
    }
    let mut result = Vec::new();
    loop {
        let row = iter.next().ok_or("Handler did not complete")?;
        result.push(dispatch(row));
        if row[3] == 0x60fe {
            if row[2] != 0x00fc_0520 {
                return Err("Handler did not complete".into());
            }
            break;
        }
    }
    for line in log.lines().filter_map(|s| s.strip_prefix("M3 ")) {
        if line.ends_with(" bus 0") {
            return Err("CIA access without cycle-accurate mode".into());
        }
        result.push(line.to_owned());
    }
    Ok(result)
}

fn entry(data: &Value, cpu: &[Row]) -> Result<bool, String> {
    let name = text(data, "name")?;
    let pc = number(data, "pc")?;
    let start = number(data, "start")?;
    let handler = number(data, "handler")?;
    let stop = pc.checked_sub(6).ok_or("invalid handler PC")?;
    if data["op"] == "cpu.fs_entry" {
        let mut iter = cpu.iter();
        let mut different = false;
        for (addr, expected) in [(stop, start), (pc, handler)] {
            let time = iter
                .find(|row| row[0] == 0 && u64::from(row[2]) == addr)
                .map(|r| u64::from(r[5]) * 4);
            if time != Some(expected) {
                let actual = time.map_or_else(|| "None".into(), |n| n.to_string());
                println!("{name} DIFFERENT at {addr:x}, WinUAE {expected}, FS-UAE {actual}");
                different = true;
            }
        }
        return Ok(different);
    }
    let index = cpu
        .iter()
        .position(|row| row[3] == 0x4e72)
        .ok_or("No STOP dispatch")?;
    let waits = usize::try_from(number(data, "waits")?).map_err(|e| e.to_string())?;
    let edges = if waits == 0 {
        json!([0])
    } else {
        json!([0, index + 1, index + 1 + waits])
    };
    let request = if name.starts_with('a') { "8" } else { "2000" };
    let log = text(data, "log")?;
    let stack = text(data, "stack")?;
    let events = [
        format!("M3 10704 irq {request}"),
        format!("M3 10712 ext {request}"),
        format!("M3 {stack} bus 3ffe"),
    ];
    let actual = cpu[index..]
        .iter()
        .take(waits + 2)
        .map(|r| (u64::from(r[2]), u64::from(r[5]) * 4));
    let expected = (0..=waits)
        .map(|i| (stop, start + 16 * i as u64))
        .chain([(pc, handler)]);
    if data["edges"] != edges
        || actual.ne(expected)
        || events.iter().any(|e| !log.lines().any(|line| line == e))
    {
        return Err(format!("{name}: unexpected STOP entry window"));
    }
    println!("{name}: exact STOP entry, full CPU trace unchanged");
    Ok(false)
}

fn intreq(data: &Value, cpu: &[Row]) -> Result<(), String> {
    let mut changes = Vec::new();
    let mut strobes = Vec::new();
    for line in text(data, "log")?
        .lines()
        .filter_map(|s| s.strip_prefix("M3 "))
    {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [tick, kind, value] = fields[..] else {
            return Err("Malformed M3 event".into());
        };
        let tick = tick.parse::<u64>().map_err(|e| e.to_string())?;
        match (kind, value) {
            ("bus", "0") => return Err("CIA access without cycle-accurate mode".into()),
            ("bus", "dff01e") => strobes.push(tick),
            ("irq" | "ext", _) if strobes.is_empty() => changes.push((
                tick,
                kind,
                u32::from_str_radix(value, 16).map_err(|e| e.to_string())?,
            )),
            _ => (),
        }
    }
    if changes
        != [
            (10424, "irq", 8),
            (10432, "ext", 8),
            (10784, "irq", 0x2000),
            (10792, "ext", 0x2000),
        ]
    {
        return Err(format!("unexpected CIA and Paula edges: {changes:?}"));
    }
    let end = cpu
        .iter()
        .position(|r| r[3] == 0x60fe)
        .ok_or("INTREQR program did not reach the terminal branch")?;
    let reads: Vec<_> = cpu[..=end]
        .windows(2)
        .filter(|p| p[0][3] == 0x3039)
        .map(|p| u64::from(p[1][13]))
        .collect();
    if strobes != [11008, number(data, "tick")?] || reads != [0x2008, number(data, "value")?] {
        return Err(format!(
            "unexpected INTREQR strobes {strobes:?}, data {reads:?}"
        ));
    }
    Ok(())
}

fn fs_case(name: &str, cpu: &[Row], fixture: &str) -> bool {
    let expected: Vec<_> = prelude()
        .chain(
            fixture
                .lines()
                .filter(|s| s.contains(" pc "))
                .map(str::to_owned),
        )
        .collect();
    let mut rows = Vec::new();
    for row in cpu.iter().take_while(|r| r[0] == 0) {
        rows.push(row);
        if row[2] == 0x00fc_0520 {
            break;
        }
    }
    let observed: Vec<_> = rows.iter().map(|r| dispatch(*r)).collect();
    let difference = compare(&expected, &observed);
    if let Verdict::Different {
        index,
        last_equal,
        expected,
        actual,
    } = &difference
    {
        let show = |v: Option<&String>| v.cloned().unwrap_or_else(|| "None".into());
        println!(
            "{name} DIFFERENT at dispatch {index}, previous {}, WinUAE {}, FS-UAE {}",
            show(*last_equal),
            show(*expected),
            show(*actual)
        );
    } else {
        println!("{name} exact CPU dispatch stream");
    }
    for pc in [0x00fc_04c0, 0x00fc_04fe, 0x00fc_0504] {
        let sample = rows
            .iter()
            .find(|r| r[2] == pc)
            .map_or_else(|| format!("unobserved {pc:x}"), |r| dispatch(*r));
        println!("{name} {sample}");
    }
    difference != Verdict::Exact
}

fn entries(cpu: &[Row]) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    for row in cpu.iter().take_while(|r| r[0] == 0) {
        if matches!(row[2], 0x00fc_033a | 0x00fc_0338) {
            result.push(dispatch(row));
        }
        if row[2] == 0x00fc_0338 {
            return Ok(result);
        }
    }
    Err("Missing terminal branch after TOD handler".into())
}

pub fn evaluate(op: &str, data: &Value) -> Result<Value, String> {
    if op == "cpu.window" {
        return window(data).map(Value::String);
    }
    let cpu = rows(file(&data["cpu"])?)?.collect::<Result<Vec<_>, _>>()?;
    match op {
        "cpu.fs_entry" | "cpu.entry" => Ok(json!(entry(data, &cpu)?)),
        "cpu.fs_case" => Ok(json!(fs_case(
            text(data, "name")?,
            &cpu,
            text(data, "fixture")?
        ))),
        "cpu.intreq" => {
            intreq(data, &cpu)?;
            Ok(Value::Null)
        }
        "cpu.irq" => {
            let case = text(data, "name")?;
            let edges = if case.starts_with("movem") {
                json!([0])
            } else {
                json!([0, 609, if case.ends_with('3') { 623 } else { 626 }])
            };
            if data["edges"] != edges {
                return Err(format!("{case}: unexpected STOP latch interval"));
            }
            let observed = extract(&cpu, text(data, "log")?)?;
            let expected: Vec<_> = text(data, "fixture")?.lines().collect();
            if observed != expected {
                return Err(format!(
                    "{case}: unexpected interrupt window at {:?}",
                    compare(
                        &expected,
                        &observed.iter().map(String::as_str).collect::<Vec<_>>()
                    )
                ));
            }
            println!("{case}: exact, full CPU trace unchanged");
            Ok(Value::Null)
        }
        "cpu.entries" => Ok(json!(entries(&cpu)?)),
        "cpu.ack" => {
            let rows = entries(&cpu)?;
            let different = data["expected"] != json!(rows);
            println!(
                "{} | {} | {} | {}",
                text(data, "name")?,
                text(data, "label")?,
                if different { "DIFFERENT" } else { "EXACT" },
                rows.join(" | ")
            );
            Ok(json!(different))
        }
        _ => Err(format!("Unknown CPU operation {op}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(pc: u32, tick: u32) -> Row {
        let mut row = [0; 29];
        row[2] = pc;
        row[5] = tick / 4;
        row
    }

    #[test]
    fn cold_keeps_initial_fetch_and_warm_uses_third_entry() {
        let mut data = json!({"name":"cold","start":8,"count":1,
            "log":"M2 4 miss 8 0\nM2 16 pc 8 0\nM2 20 pc 8 64\nM2 40 pc 8 0\nM2 44 hit 10 64\nM2 48 pc a 0"});
        assert_eq!(window(&data).unwrap(), "cold 4:miss:8 16:pc:8 21:pc:8");
        data["name"] = json!("warm");
        assert_eq!(window(&data).unwrap(), "warm 0:pc:8 5:hit:10 8:pc:a");
        data["log"] = json!("M2 4 pc 8 1");
        assert_eq!(window(&data).unwrap_err(), "Sub-tick observation");
        data["log"] = json!("M2 4 pc 8 0");
        assert!(window(&data).is_err());
    }

    #[test]
    fn stop_endpoints_do_not_imply_observed_polls() {
        let mut data = json!({"name":"a3","pc":16,"start":32,"handler":80,"waits":1,"stack":"52",
            "op":"cpu.fs_entry","edges":[0,1,2],"log":"M3 10704 irq 8\nM3 10712 ext 8\nM3 52 bus 3ffe"});
        let mut stop = cpu(10, 32);
        stop[3] = 0x4e72;
        assert!(!entry(&data, &[stop, cpu(16, 80)]).unwrap());
        assert!(entry(&data, &[stop, cpu(16, 84)]).unwrap());
        data["op"] = json!("cpu.entry");
        assert!(entry(&data, &[stop, cpu(16, 80)]).is_err());
        assert!(!entry(&data, &[stop, cpu(10, 48), cpu(16, 80)]).unwrap());
        data["edges"] = json!([0]);
        assert!(entry(&data, &[stop, cpu(10, 48), cpu(16, 80)]).is_err());
    }

    #[test]
    fn compare_fs_prelude_before_handler_including_transient_registers() {
        let mut trace: Vec<_> = (0..600)
            .map(|i| {
                let mut r = cpu(0x00fc_0008 + 2 * i, 32 + 16 * i);
                r[3] = 0x4e71;
                r[4] = 0x2700;
                r[28] = 0x4000;
                r
            })
            .collect();
        let mut end = cpu(0x00fc_0520, 10_000);
        end[3] = 0x60fe;
        trace.push(end);
        let fixture = "10000 pc fc0520 0 0 0 0 0 0\n10704 irq 8";
        assert_eq!(
            extract(&trace, "M3 10704 irq 8").unwrap(),
            fixture.lines().collect::<Vec<_>>()
        );
        assert!(!fs_case("a3", &trace, fixture));
        trace[1][8] = 0x20;
        assert!(fs_case("a3", &trace, fixture));
        assert!(extract(&trace, "").is_err());
    }
}
