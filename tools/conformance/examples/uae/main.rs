//! Host-only reference runner. Captures and comparisons share typed Rust values.
use rumiga_conformance::compare::{Verdict, compare};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, ExitCode, Output};

mod boot;
mod cold;
mod cpu;
mod disk;
mod inputs;
mod lab;
mod native;
mod observe;
mod taps;
mod video;
mod workloads;

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}
fn write(path: &Path, body: impl AsRef<[u8]>) -> Result<(), String> {
    std::fs::write(path, body).map_err(|e| format!("{}: {e}", path.display()))
}
fn run(cmd: &mut Command) -> Result<Output, String> {
    let out = cmd.output().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{cmd:?} returned {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(out)
}

fn main() -> ExitCode {
    match lab::execute(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(different) => ExitCode::from(u8::from(different)),
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

type CpuRow = [u32; 29];
const ROW_BYTES: usize = size_of::<CpuRow>();

fn open_trace(path: &Path) -> Result<(File, u64), String> {
    let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if !size.is_multiple_of(ROW_BYTES as u64) {
        return Err(format!(
            "Truncated 29-word UAE record in {}",
            path.display()
        ));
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

fn rows(path: &Path) -> Result<impl Iterator<Item = Result<CpuRow, String>> + use<>, String> {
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

fn one<T: std::fmt::Debug>(item: Option<&T>) -> String {
    item.map_or_else(|| "[]".into(), |v| format!("[{v:?}]").replace('"', "'"))
}

// A declared empty bus window (e.g. DMA disabled) is an observed absence.
// Missing instrumentation must be rejected by the corresponding probe.
fn verdict<T: PartialEq + std::fmt::Debug>(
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

fn end_tick(path: &Path, fields: u32, label: &str) -> Result<u64, String> {
    let (mut trace, count) = open_trace(path)?;
    let last = count.checked_sub(1).ok_or("Empty CPU trace")?;
    trace
        .seek(SeekFrom::Start(last * ROW_BYTES as u64))
        .map_err(|e| e.to_string())?;
    let row = read_row(&mut trace)?;
    if fields == 0
        || row[0] != fields
        || row[1] == 0
        || count != u64::from(fields) + u64::from(row[1])
    {
        return Err(format!("Incomplete {label} CPU trace"));
    }
    println!(
        "{label} MEASURED {fields} markers {} records {}",
        row[1],
        lab::digest(path)?
    );
    Ok(u64::from(row[5]) * 4)
}

fn markers(path: &Path, fields: u32) -> Result<Vec<u32>, String> {
    let mut result = Vec::new();
    let mut count = 0u64;
    for row in rows(path)? {
        let row = row?;
        if row[0] == 0 {
            count += 1;
        } else if row[0] as usize == result.len() + 1 && u64::from(row[1]) == count {
            result.push(row[1]);
        } else {
            return Err("Lost or reordered field".into());
        }
    }
    if result.len() != fields as usize
        || count == 0
        || result.last().copied().map(u64::from) != Some(count)
    {
        return Err("Truncated recording".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_trace_rejects_bad_counts_and_truncated_rows() {
        let trace = tempfile::NamedTempFile::new().unwrap();
        let path = trace.path();
        let mut words = [0u32; 58];
        words[2] = 8;
        words[5] = 8;
        words[29] = 1;
        words[30] = 1;
        words[34] = u32::MAX;
        let bytes = words
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        write(path, &bytes).unwrap();
        assert_eq!(markers(path, 1).unwrap(), [1]);
        assert_eq!(
            end_tick(path, 1, "WinUAE").unwrap(),
            4 * u64::from(u32::MAX)
        );
        assert_eq!(
            dispatch(&rows(path).unwrap().next().unwrap().unwrap()),
            "32 pc 8 0 0 0 0 0 0"
        );
        for bad in [
            &bytes[..0],
            &bytes[ROW_BYTES..],
            &bytes[1..],
            &bytes[..ROW_BYTES],
        ] {
            write(path, bad).unwrap();
            assert!(end_tick(path, 1, "WinUAE").is_err());
            assert!(markers(path, 1).is_err());
        }
    }
}
