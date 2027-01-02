//! Shared UAE capture contract. The case loader has already verified media.
use super::super::ROW_BYTES as ROW_SIZE;
use super::util::{copy_file, read_exact_at};
use super::{Replay, Swap};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::Path;

const ROW_BYTES: u64 = ROW_SIZE as u64;
const PIXEL_FIELD_BYTES: u64 = 4 + super::super::video::DOUBLE_FIELD as u64;

pub fn trace_environment(
    replay: &Replay,
    run: &Path,
) -> Result<BTreeMap<OsString, OsString>, String> {
    let mut environment = std::env::vars_os()
        .filter(|(key, _)| host_environment_key_allowed(key))
        .collect::<BTreeMap<_, _>>();
    if let Some(path) = &replay.path {
        environment.insert("RUMIGA_MOUSE_INPUT".into(), path.as_os_str().to_os_string());
    }
    environment.insert("RUMIGA_FIELDS".into(), replay.fields.to_string().into());
    for (field, swap) in &replay.swaps {
        let image = match swap {
            Swap::Eject => String::new(),
            Swap::Boot => "boot.adf".to_owned(),
            Swap::Insert(source) => {
                let name = format!("swap-{field}.adf");
                copy_file(source, &run.join(&name))?;
                name
            }
        };
        environment.insert(format!("RUMIGA_DF0_AT_{field}").into(), image.into());
    }
    Ok(environment)
}
fn host_environment_key_allowed(key: &std::ffi::OsStr) -> bool {
    let key = key.to_string_lossy();
    matches!(
        key.as_ref(),
        "PATH"
            | "TMPDIR"
            | "TMP"
            | "TEMP"
            | "LANG"
            | "LC_ALL"
            | "LC_CTYPE"
            | "LC_MESSAGES"
            | "TZ"
            | "LD_LIBRARY_PATH"
            | "DYLD_LIBRARY_PATH"
            | "DYLD_FALLBACK_LIBRARY_PATH"
            | "DISPLAY"
            | "WAYLAND_DISPLAY"
            | "XAUTHORITY"
            | "XDG_RUNTIME_DIR"
            | "DBUS_SESSION_BUS_ADDRESS"
            | "SDL_VIDEODRIVER"
            | "SDL_AUDIODRIVER"
            | "SDL_VIDEO_DRIVER"
            | "SDL_AUDIO_DRIVER"
            | "SDL_RENDER_DRIVER"
            | "SYSTEMROOT"
            | "WINDIR"
            | "COMSPEC"
            | "PATHEXT"
    ) || key.starts_with("LC_")
}

pub fn check_trace(trace: &Path, fields: u32, label: &str) -> Result<(), String> {
    let size = fs::metadata(trace)
        .map_err(|error| format!("{}: {error}", trace.display()))?
        .len();
    if size < ROW_BYTES {
        return Err(format!("Empty {label} trace"));
    }
    let mut row = [0_u8; ROW_SIZE];
    read_exact_at(trace, size - ROW_BYTES, &mut row)?;
    let frame = u32::from_le_bytes(row[0..4].try_into().expect("fixed slice"));
    let count = u32::from_le_bytes(row[4..8].try_into().expect("fixed slice"));
    if frame != fields || count == 0 || size != (u64::from(count) + u64::from(fields)) * ROW_BYTES {
        return Err(format!("Incomplete {label} trace"));
    }
    Ok(())
}

pub fn check_pixels(trace: &Path, fields: u32, label: &str) -> Result<(), String> {
    let size = fs::metadata(trace)
        .map_err(|error| format!("{}: {error}", trace.display()))?
        .len();
    if size != u64::from(fields) * PIXEL_FIELD_BYTES {
        return Err(format!("Incorrect {label} pixel trace size"));
    }
    let mut first = [0_u8; 4];
    for index in 0..fields {
        read_exact_at(trace, u64::from(index) * PIXEL_FIELD_BYTES, &mut first)?;
        let marker = u32::from_le_bytes(first) & 0x7fff_ffff;
        if marker != index + 1 {
            return Err(format!("Nonconsecutive {label} pixel field {}", index + 1));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, Write};
    use tempfile::NamedTempFile;

    fn write_row(file: &mut impl Write, first: u32, second: u32) {
        file.write_all(&first.to_le_bytes()).unwrap();
        file.write_all(&second.to_le_bytes()).unwrap();
        file.write_all(&[0; ROW_SIZE - 8]).unwrap();
    }

    #[test]
    fn trace_validation_matches_full_trace_contract() {
        let mut trace = NamedTempFile::new().unwrap();
        write_row(&mut trace, 0, 0);
        write_row(&mut trace, 1, 0);
        write_row(&mut trace, 2, 1);
        assert!(check_trace(trace.path(), 2, "Synthetic").is_ok());
        trace.as_file_mut().set_len(ROW_BYTES * 3 - 1).unwrap();
        assert!(check_trace(trace.path(), 2, "Synthetic").is_err());
    }

    #[test]
    fn pixel_validation_checks_field_count_and_interlace_bit() {
        let mut trace = NamedTempFile::new().unwrap();
        for marker in [0x8000_0001_u32, 2] {
            trace.write_all(&marker.to_le_bytes()).unwrap();
            trace
                .write_all(&vec![0; usize::try_from(PIXEL_FIELD_BYTES).unwrap() - 4])
                .unwrap();
        }
        assert!(check_pixels(trace.path(), 2, "Synthetic").is_ok());
        let first = 0x8000_0003_u32.to_le_bytes();
        trace
            .as_file_mut()
            .seek(std::io::SeekFrom::Start(0))
            .unwrap();
        trace.as_file_mut().write_all(&first).unwrap();
        assert!(check_pixels(trace.path(), 2, "Synthetic").is_err());
    }

    #[test]
    fn swaps_use_only_validated_inputs_and_isolated_copies() {
        let scratch = tempfile::tempdir().unwrap();
        let image = scratch.path().join("original.adf");
        fs::write(&image, b"private input").unwrap();
        let mut replay = Replay::new(8);
        replay.swaps = vec![
            (1, Swap::Eject),
            (2, Swap::Insert(image.clone())),
            (4, Swap::Eject),
            (5, Swap::Boot),
        ];
        let env = trace_environment(&replay, scratch.path()).unwrap();
        for (field, expected) in [(1, ""), (2, "swap-2.adf"), (4, ""), (5, "boot.adf")] {
            assert_eq!(
                env[&OsString::from(format!("RUMIGA_DF0_AT_{field}"))],
                expected
            );
        }
        let copy = scratch.path().join("swap-2.adf");
        assert_eq!(fs::read(&copy).unwrap(), b"private input");
        fs::write(copy, b"changed").unwrap();
        assert_eq!(fs::read(image).unwrap(), b"private input");
        for key in ["RUMIGA_FIELDS", "RUMIGA_DF0_AT_2", "GH_TOKEN"] {
            assert!(!host_environment_key_allowed(key.as_ref()));
        }
    }
}
