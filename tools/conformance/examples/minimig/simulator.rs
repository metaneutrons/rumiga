use super::{Edge, Input, Result, verify};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

pub const REV: &str = "0173cfa67cb8f59e8bc6a2e51c78b99d80cb4bd3";
const SOURCES: [(&str, &str); 3] = [
    (
        "cia_int.v",
        "44394be7f576a6322ee2e72de030461e1cbbba13b07cd10391c58b0a843547b2",
    ),
    (
        "cia_timerd.v",
        "13d4276df5f594c89f5a85224504b6f573e5e4e1e55258cefad6389f16e482e0",
    ),
    (
        "paula_intcontroller.v",
        "48d06cfcd0e5ba93158a57eec1905ed4166b24b830974e77e9090ec17f24e2f7",
    ),
];

fn stage(work: &Path, source: &Path, fetch: bool) -> Result<()> {
    for (name, digest) in SOURCES {
        let path = source.join(name);
        let data = if fetch {
            let url = format!(
                "https://raw.githubusercontent.com/MiSTer-devel/Minimig-AGA_MiSTer/{REV}/rtl/{name}"
            );
            let output = Command::new("curl")
                .args([
                    "-qfsS",
                    "--proto",
                    "=https",
                    "--max-time",
                    "30",
                    "--max-filesize",
                    "65536",
                    &url,
                ])
                .output()?;
            if !output.status.success() {
                return Err(
                    format!("fetch {name}: {}", String::from_utf8_lossy(&output.stderr)).into(),
                );
            }
            output.stdout
        } else {
            fs::read(&path)
                .map_err(|e| format!("{}: {e}, use --fetch or --source DIR", path.display()))?
        };
        verify(name, &data, digest)?;
        fs::write(work.join(name), &data)?;
        if fetch {
            fs::create_dir_all(source)?;
            let mut tmp = tempfile::NamedTempFile::new_in(source)?;
            tmp.write_all(&data)?;
            tmp.persist(path)?;
        }
    }
    Ok(())
}

// Redirect output to files so a full pipe cannot block the timeout.
fn execute(command: &mut Command, work: &Path, seconds: u64) -> Result<()> {
    let mut child = command
        .current_dir(work)
        .spawn()
        .map_err(|e| format!("{command:?}: {e}"))?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(());
            }
            return Err(format!("{command:?}: {status}").into());
        }
        if start.elapsed() >= Duration::from_secs(seconds) {
            let _ = child.kill();
            child.wait()?;
            return Err(format!("{command:?} timed out").into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn simulate(work: &Path, filename: &str) -> Result<String> {
    let path = work.join(filename);
    execute(
        Command::new("vvp").arg("sim").stdout(File::create(&path)?),
        work,
        120,
    )?;
    Ok(fs::read_to_string(path)?)
}

pub fn vectors<'a>(rows: impl IntoIterator<Item = &'a Edge>) -> String {
    let mut text = String::new();
    for row in rows {
        text.push_str(&row.stimulus);
        text.push('\n');
    }
    text
}

fn check_reset(work: &Path, rows: &[Edge], raw: &str) -> Result<()> {
    // Change the preceding state without changing the order within each case.
    let lines: Vec<_> = raw.split_inclusive('\n').collect();
    if lines.len() != rows.len() {
        return Err("wrong number of RTL samples".into());
    }
    let paired: Vec<_> = rows.iter().zip(lines).collect();
    let reversed = paired.chunk_by(|a, b| a.0.name == b.0.name).rev().flatten();
    let inputs = vectors(reversed.clone().map(|(row, _)| *row));
    let expected: String = reversed.map(|(_, line)| *line).collect();
    let dir = tempfile::tempdir_in(work)?;
    fs::write(dir.path().join("vectors.txt"), inputs)?;
    fs::copy(work.join("sim"), dir.path().join("sim"))?;
    if simulate(dir.path(), "reversed.txt")? != expected {
        return Err("RTL output depends on case order".into());
    }
    Ok(())
}

pub fn capture(work: &Path, input: &Input, rows: &[Edge]) -> Result<String> {
    let cache = work.parent().unwrap().join(REV);
    let source = if let Input::Local(path) = input {
        path
    } else {
        &cache
    };
    stage(work, source, matches!(input, Input::Fetch))?;
    for tool in ["iverilog", "vvp"] {
        let version = File::create(work.join("version.txt"))?;
        execute(
            Command::new(tool)
                .arg("-V")
                .stdout(version.try_clone()?)
                .stderr(version),
            work,
            10,
        )?;
        println!(
            "{}",
            fs::read_to_string(work.join("version.txt"))?
                .lines()
                .next()
                .ok_or("missing tool version")?
        );
    }
    let bench = Path::new(env!("CARGO_MANIFEST_DIR")).join("cases/rtl/bench.sv");
    execute(
        Command::new("iverilog")
            .args(["-g2012", "-s", "bench", "-o", "sim"])
            .arg(bench)
            .args(SOURCES.map(|(name, _)| name)),
        work,
        30,
    )?;
    let raw = simulate(work, "minimig.txt")?;
    if raw != simulate(work, "repeat.txt")? {
        return Err("non-repeatable minimig.txt".into());
    }
    fs::remove_file(work.join("repeat.txt"))?;
    check_reset(work, rows, &raw)?;
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unverified_source_never_reaches_simulator() {
        let work = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let name = SOURCES[0].0;
        assert!(stage(work.path(), source.path(), false).is_err());
        fs::write(source.path().join(name), "modified").unwrap();
        let error = stage(work.path(), source.path(), false).unwrap_err();
        assert!(error.to_string().contains("SHA-256"));
        assert!(!work.path().join(name).exists());
    }
}
