//! Run the pinned Minimig bench or replay a verified RTL recording.
mod simulator;

use rumiga_conformance::rtl::{Edge, compare_capture, traces};
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const VECTORS: &str = "48edb259c23cb1313f4d6646493c1190da2842e4bd10929c1b95bf8885ba76ed";
const CAPTURE: &str = "c09e5f6e9da323a970e90ac82a2596f319cdbe593b571a42a789ee10648867ce";
const USAGE: &str = "cargo run --locked --example minimig -- [--fetch | --source DIR | --replay FILE] [--keep] [--checkpoints-only]";

#[derive(Default)]
enum Input {
    #[default]
    Cache,
    Fetch,
    Local(PathBuf),
    Replay(PathBuf),
}

#[derive(Default)]
struct Options {
    input: Input,
    keep: bool,
    checkpoints_only: bool,
}

fn options(mut args: impl Iterator<Item = OsString>) -> Result<Options> {
    let mut opts = Options::default();
    while let Some(arg) = args.next() {
        let free = matches!(opts.input, Input::Cache);
        match arg.to_str().ok_or(USAGE)? {
            "--keep" => opts.keep = true,
            "--checkpoints-only" => opts.checkpoints_only = true,
            "--fetch" if free => opts.input = Input::Fetch,
            "--source" if free => opts.input = Input::Local(args.next().ok_or(USAGE)?.into()),
            "--replay" if free => opts.input = Input::Replay(args.next().ok_or(USAGE)?.into()),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(opts)
}

fn verify(label: &str, data: &[u8], expected: &str) -> Result<()> {
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        write!(digest, "{byte:02x}")?;
    }
    if digest != expected {
        return Err(format!("{label} SHA-256 {digest}, expected {expected}").into());
    }
    Ok(())
}

fn record(rows: &[Edge]) -> String {
    let mut text = String::new();
    for row in rows {
        writeln!(text, "{row}").unwrap();
    }
    text
}

fn run(work: &Path, opts: &Options) -> Result<u8> {
    println!("Minimig {}", simulator::REV);
    let rows = traces();
    let candidate = record(&rows);
    fs::write(work.join("rumiga.txt"), &candidate)?;
    if candidate != record(&traces()) {
        return Err("non-repeatable rumiga.txt".into());
    }
    let vectors = simulator::vectors(&rows);
    fs::write(work.join("vectors.txt"), &vectors)?;
    verify("vectors", vectors.as_bytes(), VECTORS)?;
    let raw = if let Input::Replay(path) = &opts.input {
        let data = fs::read_to_string(path)?;
        fs::write(work.join("minimig.txt"), &data)?;
        data
    } else {
        simulator::capture(work, &opts.input, &rows)?
    };
    let report = compare_capture(&rows, &raw)?;
    fs::write(work.join("checkpoints.txt"), &report.fixture)?;
    verify("RTL capture", raw.as_bytes(), CAPTURE)?;
    if report.fixture != include_str!("../../cases/rtl/checkpoints.txt") {
        return Err("RTL differs from the frozen checkpoint fixture".into());
    }
    print!("{}", report.summary);
    Ok(report.exit_code(opts.checkpoints_only))
}

fn execute() -> Result<u8> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--help") {
        println!("{USAGE}");
        return Ok(0);
    }
    let opts = options(args)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rtl");
    fs::create_dir_all(&root)?;
    let dir = tempfile::tempdir_in(root.canonicalize()?)?;
    let result = run(dir.path(), &opts);
    if opts.keep {
        println!("Run directory: {}", dir.keep().display());
    }
    result
}

fn main() -> ExitCode {
    match execute() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("RTL comparison failed: {error}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_rejects_a_candidate_disguised_as_a_reference() {
        // Even a perfectly aligned trace with no differences needs independent provenance.
        let dir = tempfile::tempdir().unwrap();
        let recording = dir.path().join("untrusted.txt");
        let mut synthetic = String::new();
        for row in traces() {
            writeln!(synthetic, "{} {}", row.tick, row.pins).unwrap();
        }
        fs::write(&recording, synthetic).unwrap();
        let opts = Options {
            input: Input::Replay(recording),
            checkpoints_only: true,
            keep: false,
        };
        let error = run(dir.path(), &opts).unwrap_err();
        assert!(error.to_string().contains("RTL capture SHA-256"));
    }

    #[test]
    fn exclusive_inputs() {
        for args in [
            "--replay",
            "--source",
            "--fetch --source x",
            "--replay x --fetch",
            "--unknown",
        ] {
            assert!(options(args.split_whitespace().map(OsString::from)).is_err());
        }
    }
}
