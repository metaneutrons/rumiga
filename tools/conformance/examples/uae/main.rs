//! Host-only evaluator for independently recorded UAE observations.
//! One request per invocation. Human diagnostics precede the final JSON result.
use rumiga_conformance::compare::{Verdict, compare};
use serde_json::Value;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::process::ExitCode;

fn bytes(value: &Value) -> Result<Vec<u8>, String> {
    let path = file(value)?;
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

fn file(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .or_else(|| value["file"].as_str())
        .ok_or_else(|| "Missing recording path".into())
}

type CpuRow = [u32; 29];
const ROW_BYTES: usize = size_of::<CpuRow>();

fn open_trace(path: &str) -> Result<(File, u64), String> {
    let file = File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if !size.is_multiple_of(ROW_BYTES as u64) {
        return Err(format!("Truncated 29-word UAE record in {path}"));
    }
    Ok((file, size / ROW_BYTES as u64))
}

fn read_row(reader: &mut impl Read) -> Result<CpuRow, String> {
    let mut buf = [0; ROW_BYTES];
    reader.read_exact(&mut buf).map_err(|e| e.to_string())?;
    Ok(std::array::from_fn(|i| {
        u32::from_le_bytes(buf[4 * i..4 * i + 4].try_into().unwrap())
    }))
}

fn rows(path: &str) -> Result<impl Iterator<Item = Result<CpuRow, String>> + use<>, String> {
    let (file, count) = open_trace(path)?;
    let mut reader = BufReader::with_capacity(ROW_BYTES * 1024, file);
    Ok((0..count).map(move |_| read_row(&mut reader)))
}

fn dispatch(row: &[u32]) -> String {
    format!(
        "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
        u64::from(row[5]) * 4,
        row[2],
        row[4],
        row[7],
        row[8],
        row[13],
        row[14],
        row[28]
    )
}

fn repr(value: &Value) -> String {
    match value {
        Value::Array(values) => format!(
            "[{}]",
            values.iter().map(repr).collect::<Vec<_>>().join(", ")
        ),
        Value::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Null => "None".into(),
        _ => value.to_string(),
    }
}

fn one<T: Clone + Into<Value>>(item: Option<&T>) -> String {
    item.map_or_else(|| "[]".into(), |v| format!("[{}]", repr(&v.clone().into())))
}

// A declared empty bus window (e.g. DMA disabled) is an observed absence.
// Missing instrumentation must be rejected by the corresponding probe.
fn verdict<T: PartialEq + Clone + Into<Value>>(
    case: &str,
    stream: &str,
    expected: &[T],
    actual: &[T],
) -> bool {
    if let Verdict::Different {
        index,
        last_equal,
        expected: want,
        actual: got,
    } = compare(expected, actual)
    {
        let count = expected.len().abs_diff(actual.len())
            + expected.iter().zip(actual).filter(|(a, b)| a != b).count();
        println!(
            "{case} {stream} DIFFERENT {count} first {index} previous {} reference {} candidate {}",
            one(last_equal),
            one(want),
            one(got)
        );
        true
    } else {
        println!("{case} {stream} EXACT {}", actual.len());
        false
    }
}

fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str, String> {
    data[key]
        .as_str()
        .ok_or_else(|| format!("Missing string {key}"))
}

fn array<'a>(data: &'a Value, key: &str) -> Result<&'a [Value], String> {
    data[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| format!("Missing array {key}"))
}

fn number(data: &Value, key: &str) -> Result<u64, String> {
    data[key]
        .as_u64()
        .ok_or_else(|| format!("Missing number {key}"))
}

fn evaluate(data: &Value) -> Result<Value, String> {
    let op = data["op"].as_str().ok_or("Missing operation")?;
    match op.split('.').next() {
        Some("inputs") => inputs::evaluate(op, data),
        Some("cpu") => cpu::evaluate(op, data),
        Some("control") => control(op, data),
        Some("boot") => boot::evaluate(op, data),
        Some("disk") => disk::evaluate(op, data),
        Some("video") => video::evaluate(op, data),
        _ => Err(format!("Unknown operation {op}")),
    }
}

mod boot;
mod cpu;
mod disk;
mod inputs;
mod video;

fn main() -> ExitCode {
    let input = serde_json::from_reader(io::stdin().lock()).map_err(|e| e.to_string());
    match input.and_then(|data| evaluate(&data)) {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

fn control(op: &str, data: &Value) -> Result<Value, String> {
    match op {
        "control.identity" => {
            let first = text(data, "first")?;
            if first.is_empty() || first != text(data, "second")? {
                return Err(text(data, "reason")?.to_owned());
            }
        }
        "control.end" => {
            let (mut trace, count) = open_trace(file(&data["trace"])?)?;
            let fields = number(data, "fields")?;
            let last = count.checked_sub(1).ok_or("Empty CPU trace")?;
            trace
                .seek(SeekFrom::Start(last * ROW_BYTES as u64))
                .map_err(|e| e.to_string())?;
            let row = read_row(&mut trace)?;
            if fields == 0
                || u64::from(row[0]) != fields
                || row[1] == 0
                || count != fields + u64::from(row[1])
            {
                return Err("Incomplete CPU trace".into());
            }
            return Ok(serde_json::json!([row[1], u64::from(row[5]) * 4]));
        }
        "control.repeat" => {
            let first = bytes(&data["first"])?;
            if first.is_empty() || first != bytes(&data["second"])? {
                return Err(text(data, "reason")?.to_owned());
            }
        }
        "control.windows" => {
            let actual = data["actual"].as_array().ok_or("Missing windows")?;
            let fixture: Vec<_> = text(data, "fixture")?.lines().map(Value::from).collect();
            let result = compare(&fixture, actual);
            if result != Verdict::Exact {
                return Err(format!("WinUAE window mismatch: {result:?}"));
            }
            println!("{} exact windows, full CPU traces unchanged", actual.len());
        }
        "control.markers" => {
            let mut markers = Vec::new();
            for row in rows(file(&data["trace"])?)? {
                let row = row?;
                if row[0] != 0 {
                    if row[0] as usize != markers.len() + 1
                        || markers.last().is_some_and(|&last| last > row[1])
                    {
                        return Err("Lost or reordered field".into());
                    }
                    markers.push(row[1]);
                }
            }
            if markers.len() as u64 != number(data, "fields")? {
                return Err("Truncated recording".into());
            }
            return Ok(serde_json::json!(markers));
        }
        _ => return Err(format!("Unknown control {op}")),
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recorder_keeps_little_endian_words_and_rejects_partial_rows() {
        let path = tempfile::NamedTempFile::new().unwrap();
        let path = path.path().to_str().unwrap();
        let mut row = [0_u32; 29];
        row[0] = 1;
        row[1] = 1234;
        row[2] = 0x1200;
        row[5] = u32::MAX;
        let mut bytes = row
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        std::fs::write(path, &bytes).unwrap();
        assert_eq!(rows(path).unwrap().next().unwrap().unwrap(), row);
        assert!(dispatch(&row).starts_with("17179869180 pc 1200 "));
        let request = json!({"op":"control.markers","trace":path,"fields":1});
        assert_eq!(evaluate(&request).unwrap(), json!([1234]));
        bytes.extend_from_within(..);
        std::fs::write(path, &bytes).unwrap();
        assert!(evaluate(&request).is_err());
        std::fs::write(path, &bytes[1..]).unwrap();
        assert!(rows(path).is_err());
    }

    #[test]
    fn end_tick_requires_a_matching_final_record_count() {
        let path = tempfile::NamedTempFile::new().unwrap();
        let data = json!({"op":"control.end", "trace":path.path(), "fields":1});
        let mut words = [0u32; 58];
        words[29] = 1;
        words[30] = 1;
        words[34] = u32::MAX;
        let bytes = words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        std::fs::write(path.path(), &bytes).unwrap();
        assert_eq!(
            evaluate(&data).unwrap(),
            json!([1, 4 * u64::from(u32::MAX)])
        );
        std::fs::write(path.path(), &bytes[ROW_BYTES..]).unwrap();
        assert!(evaluate(&data).is_err());
    }

    #[test]
    fn ordered_windows_reject_reconvergence_and_truncation() {
        let data = json!({"op":"control.windows","fixture":"first\nend","actual":["first","end"]});
        assert!(evaluate(&data).is_ok());
        for rows in [json!(["bad", "end"]), json!(["first"]), json!([])] {
            let mut bad = data.clone();
            bad["actual"] = rows;
            assert!(evaluate(&bad).is_err());
        }
    }
}
