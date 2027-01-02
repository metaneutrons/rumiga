use sha2::{Digest, Sha256};
use std::fmt::Write as FmtWrite;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; 8 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hex_digest(&digest.finalize()))
}

pub fn hex_digest(bytes: &[u8]) -> String {
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut result, "{byte:02x}").expect("String formatting is infallible");
    }
    result
}

pub fn insert_once(path: &Path, anchor: &str, inserted: &str) -> Result<(), String> {
    let contents =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let occurrences = contents.match_indices(anchor).count();
    if occurrences != 1 {
        return Err(format!(
            "Unexpected source hook count in {}: expected one, found {occurrences} for {anchor:?}",
            path.display()
        ));
    }
    let replacement = format!("{inserted}{anchor}");
    let updated = contents.replacen(anchor, &replacement, 1);
    std::fs::write(path, updated).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn replace_once(path: &Path, anchor: &str, replacement: &str) -> Result<(), String> {
    let contents =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let occurrences = contents.match_indices(anchor).count();
    if occurrences != 1 {
        return Err(format!(
            "Unexpected source location in {}: expected one, found {occurrences}",
            path.display()
        ));
    }
    let updated = contents.replacen(anchor, replacement, 1);
    std::fs::write(path, updated).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn checked_extract_tar(
    archive: &Path,
    destination: &Path,
    expected_top: Option<&str>,
) -> Result<(), String> {
    let listing = Command::new("tar")
        .arg("-tf")
        .arg(archive)
        .output()
        .map_err(|error| format!("Cannot inspect {} with tar: {error}", archive.display()))?;
    if !listing.status.success() {
        return Err(format!(
            "Cannot inspect {} with tar: {}",
            archive.display(),
            String::from_utf8_lossy(&listing.stderr).trim()
        ));
    }
    let names = std::str::from_utf8(&listing.stdout)
        .map_err(|_| format!("Non-UTF-8 member name in {}", archive.display()))?;
    if names.is_empty() {
        return Err(format!("Empty archive {}", archive.display()));
    }
    for name in names.lines() {
        validate_member_name(name, expected_top, archive)?;
    }
    std::fs::create_dir_all(destination)
        .map_err(|error| format!("{}: {error}", destination.display()))?;
    let extracted = Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(destination)
        .status()
        .map_err(|error| format!("Cannot extract {} with tar: {error}", archive.display()))?;
    if !extracted.success() {
        return Err(format!("Cannot extract {} with tar", archive.display()));
    }
    Ok(())
}

fn validate_member_name(
    name: &str,
    expected_top: Option<&str>,
    archive: &Path,
) -> Result<(), String> {
    let path = Path::new(name);
    let safe = !name.is_empty()
        && !path.is_absolute()
        && name
            .as_bytes()
            .iter()
            .all(|byte| *byte != 0 && *byte != b'\\')
        && path
            .components()
            .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    if !safe {
        return Err(format!(
            "Unsafe archive member {name:?} in {}",
            archive.display()
        ));
    }
    if let Some(expected) = expected_top {
        let first = path.components().next();
        if first != Some(Component::Normal(expected.as_ref())) {
            return Err(format!(
                "Unexpected archive member {name:?} in {}",
                archive.display()
            ));
        }
    }
    Ok(())
}

pub fn run_checked(command: &mut Command, label: &str) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|error| format!("{label} could not start: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{label} failed with {status}"))
    }
}

pub fn run_with_timeout(
    command: &mut Command,
    timeout: Duration,
    stdout: Stdio,
    stderr: Stdio,
    label: &str,
) -> Result<(), String> {
    let mut child = command
        .stdout(stdout)
        .stderr(stderr)
        .spawn()
        .map_err(|error| format!("{label} could not start: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("{label} failed with {status}")),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{label} timed out after {timeout:?}"));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("Could not wait for {label}: {error}"));
            }
        }
    }
}

pub fn command_output(command: &mut Command, label: &str) -> Result<Vec<u8>, String> {
    let output = command
        .output()
        .map_err(|error| format!("{label} could not start: {error}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(format!(
            "{label} failed with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

pub fn ensure_little_endian(label: &str) -> Result<(), String> {
    if cfg!(target_endian = "little") {
        Ok(())
    } else {
        Err(format!("{label} requires a little-endian host"))
    }
}

pub fn canonical_file(path: &Path, expected_size: Option<u64>) -> Result<PathBuf, String> {
    let resolved = path
        .canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let metadata =
        std::fs::metadata(&resolved).map_err(|error| format!("{}: {error}", resolved.display()))?;
    if !metadata.is_file() || expected_size.is_some_and(|size| metadata.len() != size) {
        return Err(format!(
            "Unexpected file size or type at {}",
            path.display()
        ));
    }
    Ok(resolved)
}

pub fn copy_file(source: &Path, destination: &Path) -> Result<(), String> {
    std::fs::copy(source, destination)
        .map(|_| ())
        .map_err(|error| format!("{} -> {}: {error}", source.display(), destination.display()))
}

pub fn write_text(path: &Path, value: &str) -> Result<(), String> {
    std::fs::write(path, value).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn read_text(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn read_exact_at(path: &Path, offset: u64, buffer: &mut [u8]) -> Result<(), String> {
    use std::io::{Seek, SeekFrom};
    let mut file = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    file.read_exact(buffer)
        .map_err(|error| format!("{}: {error}", path.display()))
}
