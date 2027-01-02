//! Input samples use the destination register at the following dispatch.
use super::{text, verdict};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fmt::Write;

fn reads(program: &str, rows: &[Value]) -> Result<Vec<Value>, String> {
    let words: Vec<_> = program.split_whitespace().collect();
    let mut samples = Vec::new();
    for pair in rows.windows(2) {
        let pc = pair[0]
            .as_str()
            .and_then(|s| s.split_whitespace().nth(2))
            .ok_or("Missing PC")?;
        let offset = usize::from_str_radix(pc, 16)
            .ok()
            .and_then(|a| a.checked_sub(0x00fc_0008))
            .ok_or("PC outside input ROM")?;
        let op = words.get(offset / 2).ok_or("PC outside input ROM")?;
        let (reg, mask) = match *op {
            "4e71" | "13fc" | "33fc" | "0279" => continue,
            "1039" => (6, 0xff),
            "1239" => (7, 0xff),
            "3039" => (6, 0xffff),
            "3239" => (7, 0xffff),
            _ => return Err(format!("{pc} unexpected opcode {op}")),
        };
        let value = pair[1]
            .as_str()
            .and_then(|s| s.split_whitespace().nth(reg))
            .ok_or("Missing MOVE result")?;
        let sample = u32::from_str_radix(value, 16).map_err(|e| e.to_string())? & mask;
        samples.push(Value::String(format!("{pc} {sample:x}")));
    }
    if samples.is_empty() {
        return Err("Missing input reads".into());
    }
    Ok(samples)
}

fn events(lines: &[Value]) -> Result<Vec<String>, String> {
    let mut loaded = false;
    let mut result = Vec::new();
    for line in lines {
        let Some(event) = line.as_str().and_then(|s| s.strip_prefix("KT ")) else {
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

fn windows(data: &Value) -> Result<(), String> {
    let revision = text(data, "revision")?;
    let suite = text(data, "suite")?;
    let actual = super::array(data, "rows")?;
    let valid = if revision == text(data, "baseline")? {
        text(data, "fixture")?
            .lines()
            .map(Value::from)
            .eq(actual.iter().cloned())
    } else if suite == "sync" && revision == text(data, "continuous")? {
        // This revision changes four rows. Bind the entire ordered suite.
        let mut digest = Sha256::new();
        for row in actual {
            digest.update(row.as_str().ok_or("Invalid compact row")?);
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

fn compare(data: &Value, expected: &[Value]) -> Result<bool, String> {
    let name = text(data, "name")?;
    let label = text(data, "label")?;
    let actual = super::array(data, "actual")?;
    let program = text(data, "program")?;
    let mut different = verdict(name, &format!("{label} CPU"), expected, actual);
    let samples = reads(program, expected)?;
    different |= verdict(
        name,
        &format!("{label} reads"),
        &samples,
        &reads(program, actual)?,
    );
    if let Some(floating) = data["floating"].as_array() {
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

fn candidate(data: &Value) -> Result<Value, String> {
    let names = super::array(data, "programs")?;
    let mut cases = std::collections::BTreeMap::<&str, Vec<&str>>::new();
    let mut last = None;
    for line in text(data, "output")?.lines() {
        let (name, row) = line.split_once(' ').ok_or("Malformed input sample")?;
        if last != Some(name) {
            if names.get(cases.len()).and_then(Value::as_str) != Some(name)
                || cases.contains_key(name)
            {
                return Err(format!("Missing or reordered case at {name}"));
            }
            last = Some(name);
        }
        cases.entry(name).or_default().push(row);
    }
    if cases.is_empty() || cases.len() != names.len() {
        return Err("Missing input cases".into());
    }
    Ok(json!(cases))
}

pub fn evaluate(op: &str, data: &Value) -> Result<Value, String> {
    match op {
        "inputs.events" => Ok(json!(events(super::array(data, "lines")?)?)),
        "inputs.reads" => Ok(Value::Array(reads(
            text(data, "program")?,
            super::array(data, "rows")?,
        )?)),
        "inputs.capture" => {
            let reference = super::disk::dispatches(&data["cpu"])?;
            let mut window = Vec::new();
            if text(data, "label")? == "WinUAE" {
                window.push(text(data, "name")?.to_owned());
                window.extend(super::disk::compact(&reference)?);
            }
            let expected: Vec<_> = reference.into_iter().map(Value::String).collect();
            Ok(json!({"different":compare(data,&expected)?, "window":window}))
        }
        "inputs.verify" => {
            windows(data)?;
            Ok(Value::Null)
        }
        "inputs.candidate" => candidate(data),
        "inputs.mcu" => {
            let samples = super::array(data, "reads")?;
            let display = |values: &[Value]| {
                values
                    .iter()
                    .map(|v| v.as_str().unwrap_or_default())
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            println!("Synthetic MCU {}", display(samples));
            if data["observed"] != data["fixture"]
                || data["reads"] != json!(["fc1014 4", "fc101a 88", "fc219c 2", "fc21a2 88"])
            {
                return Err(format!(
                    "Unexpected keyboard window\n{}",
                    display(super::array(data, "observed")?)
                ));
            }
            println!("Exact KCLK, SDR, IRQ, PORTS and handshake window");
            Ok(Value::Null)
        }
        _ => Err(format!("Unknown input operation {op}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn read_width_register_and_rmw_are_distinct() {
        let rows = json!([
            "32 pc fc0008 2700 0 0 0 0 4000",
            "152 pc fc000e 2708 0 0 abcd55 0 4000",
            "224 pc fc0014 2708 0 0 abcd55 12fabc 4000"
        ]);
        let input = rows.as_array().unwrap();
        assert_eq!(
            reads("1039 00bf ec01 3239 00df f012", input).unwrap(),
            ["fc0008 55", "fc000e fabc"]
        );
        assert_eq!(reads("0279 0 0 1239 0 0", input).unwrap(), ["fc000e bc"]);
        assert!(reads("1039 00bf ec01 4e75", input).is_err());
    }
    #[test]
    fn a_sensitivity_control_cannot_rescue_or_fail_a_primary_read() {
        let a = json!(["32 pc fc0008 0 0 0 0 0 0", "48 pc fc000e 0 0 0 1 0 0"]);
        let b = json!(["32 pc fc0008 0 0 0 0 0 0", "48 pc fc000e 0 0 0 2 0 0"]);
        let mut data = json!({"name":"buttons","label":"FS-UAE","program":"1039 0 0","expected":a,"actual":a,"floating":b});
        assert!(!compare(&data, a.as_array().unwrap()).unwrap());
        data["actual"] = b;
        data["floating"] = a.clone();
        assert!(compare(&data, a.as_array().unwrap()).unwrap());
    }
    #[test]
    fn input_windows_stay_in_manifest_order() {
        let check = |output: &str| candidate(&json!({"programs":["a","b"],"output":output}));
        assert_eq!(
            check("a x\na y\nb z").unwrap(),
            json!({"a":["x","y"],"b":["z"]})
        );
        for missing in ["", "a x", "b z\na x", "a x\nb z\na y"] {
            assert!(check(missing).is_err());
        }
    }
}
