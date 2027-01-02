//! Parsing and comparison of raw PAL video observations.
use super::lab::{Engine, Lab, Probe};
use rumiga_conformance::{bitplanes, denise, sprites};
use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const WIDTH: usize = denise::WIDTH;
const LINES: usize = denise::HEIGHT;
const PITCH: usize = WIDTH * 2;
const FIELD: usize = PITCH * LINES;
pub const DOUBLE_FIELD: usize = FIELD * 2;

fn rgb565_field(raw: &[u8]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(DOUBLE_FIELD);
    let (rows, _) = raw.as_chunks::<PITCH>();
    for row in rows {
        pixels.extend_from_slice(row);
        pixels.extend_from_slice(row);
    }
    pixels
}

fn pixel_difference(
    name: &str,
    label: &str,
    expected: &[u8],
    actual: &[u8],
) -> Result<usize, String> {
    if expected.len() != DOUBLE_FIELD || actual.len() != expected.len() {
        return Err(format!("{name}: wrong field size"));
    }
    if expected == actual {
        println!("{name} {label} EXACT");
        return Ok(0);
    }
    let mut count = 0;
    let mut first = None;
    let (expected_pixels, _) = expected.as_chunks::<2>();
    let (actual_pixels, _) = actual.as_chunks::<2>();
    for (i, (want, got)) in expected_pixels.iter().zip(actual_pixels).enumerate() {
        if want != got {
            count += 1;
            if first.is_none() {
                let previous = if i == 0 {
                    "none".to_owned()
                } else {
                    format!("{:02x}{:02x}", expected[2 * i - 1], expected[2 * i - 2])
                };
                let x = i % WIDTH;
                let y = i / WIDTH;
                first = Some(format!(
                    "previous={previous} x={x} y={y} VPOS={} expected={:02x}{:02x} actual={:02x}{:02x}",
                    26 + y / 2,
                    want[1],
                    want[0],
                    got[1],
                    got[0]
                ));
            }
        }
    }
    println!("{name} {label} DIFFERENT {count} {}", first.unwrap());
    Ok(count)
}

fn framed(image: &[u8]) -> Result<&[u8], String> {
    let [1, 0, 0, 0, bytes @ ..] = image else {
        return Err("Expected first non-interlaced field".into());
    };
    if bytes.len() != DOUBLE_FIELD {
        return Err("Wrong reference field length".into());
    }
    Ok(bytes)
}
pub fn fields(lab: &Lab) -> Result<bool, String> {
    let programs: Vec<_> = if lab.suite == "sprites" {
        sprites::programs().collect()
    } else {
        denise::programs().collect()
    };
    let mut different = false;
    for (name, program) in programs {
        let raw = denise::field(program)
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        if raw.len() != FIELD {
            return Err(format!("{name}: wrong candidate geometry"));
        }
        let actual = rgb565_field(&raw);
        let image = bitplanes::image(program);
        for &engine in &lab.engines {
            let mut probe = Probe::new(&image, 1);
            if engine == Engine::Fs {
                lab.paired(engine, &probe)?;
            }
            probe.pixels = true;
            let capture = lab.paired(engine, &probe)?;
            let frame = std::fs::read(capture.trace).map_err(|e| e.to_string())?;
            different |= pixel_difference(name, engine.label(), framed(&frame)?, &actual)? != 0;
        }
    }
    Ok(different)
}

/// First sampled line of both bytes and the distance between two bits.
#[derive(Clone, Copy)]
pub struct Bars {
    starts: [usize; 2],
    step: usize,
}
pub const TOD_BARS: Bars = Bars {
    starts: [50, 98],
    step: 4,
};
// ser*.s copper list, eight lines per bit from $30 and $80. Sample mid-bar.
pub const SERIAL_BARS: Bars = Bars {
    starts: [0x34, 0x84],
    step: 8,
};

fn bars(data: &[u8], doubled: bool, layout: Bars) -> Result<u16, String> {
    let rows = if doubled { 2 } else { 1 };
    if data.len() != rows * FIELD {
        return Err("Expected a complete PAL RGB565 field".into());
    }
    decode_bars(rows, layout, |offset| {
        Ok(u16::from_le_bytes([data[offset], data[offset + 1]]))
    })
}

// Each row contains eight bits, MSB first. The two formats differ only in vertical doubling.
fn decode_bars(
    rows: usize,
    layout: Bars,
    mut read: impl FnMut(usize) -> Result<u16, String>,
) -> Result<u16, String> {
    let mut word = 0_u16;
    for start in layout.starts {
        for line in (start..).step_by(layout.step).take(8) {
            let offset = (line - 26) * rows * PITCH + 360 * 2;
            match read(offset)? {
                0x3186 => word <<= 1,
                0xCE79 => word = (word << 1) | 1,
                pixel => return Err(format!("Unexpected bar colour {pixel:04x} at VPOS {line}")),
            }
        }
    }
    Ok(word)
}

pub fn sample(data: &[u8], field: u64, path: &str, layout: Bars) -> Result<u16, String> {
    let marker = u64::from_le_bytes(data.get(..8).unwrap_or(&[]).try_into().unwrap_or([0; 8]));
    if marker != field {
        return Err(format!("Expected field {field} in {path}"));
    }
    bars(data.get(8..).unwrap_or_default(), false, layout)
}

/// Every field must show the photographed word. A program that completes one
/// byte in eight fields may show `completed` once per eight. A single
/// photograph does not decide those fields.
pub fn static_bars(
    name: &str,
    decoded: &[u16],
    photo: u16,
    completed: Option<u16>,
    first_field: u64,
) -> bool {
    let phase = decoded.iter().position(|v| Some(*v) == completed);
    let wrong = decoded
        .iter()
        .zip(first_field..)
        .enumerate()
        .find(|(i, (v, _))| {
            let expected = match (phase, completed) {
                (Some(p), Some(word)) if i % 8 == p % 8 => word,
                _ => photo,
            };
            **v != expected
        })
        .map(|(_, found)| found);
    let hits = decoded.iter().filter(|v| **v == photo).count();
    let first = wrong.map_or_else(String::new, |(value, field)| {
        format!(", first {field} shows {value:04X}")
    });
    println!(
        "{name} photo {photo:04X} hits {hits}/{}{first}",
        decoded.len()
    );
    decoded.is_empty() || wrong.is_some()
}

pub fn tod_regression(
    name: &str,
    decoded: &[u16],
    photo: u16,
    expected: u16,
    first_field: u64,
) -> Result<bool, String> {
    let first_hit = decoded
        .iter()
        .position(|value| *value == photo)
        .map(|index| first_field + index as u64);
    let hits = decoded.iter().filter(|value| **value == photo).count();
    let minimum = decoded.iter().min().ok_or("Missing TOD samples")?;
    let maximum = decoded.iter().max().ok_or("Missing TOD samples")?;
    let final_value = *decoded.last().ok_or("Missing TOD samples")?;
    println!(
        "{name} photo {photo:04X} first seen {}, hits {hits}, range {minimum:04X}..{maximum:04X} final {final_value:04X}",
        first_hit.map_or_else(|| "None".to_owned(), |field| field.to_string())
    );
    let failed = first_hit.is_none()
        || decoded.iter().any(|value| value >> 8 != photo >> 8)
        || final_value != expected;
    if final_value != expected {
        println!("{name} Rumiga regression, expected {expected:04X}");
    }
    Ok(failed)
}

fn bars_at(file: &mut File, image_at: u64, path: &str, layout: Bars) -> Result<u16, String> {
    decode_bars(2, layout, |offset| {
        let mut bytes = [0; 2];
        file.seek(SeekFrom::Start(image_at + offset as u64))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|error| format!("{path}: {error}"))?;
        Ok(u16::from_le_bytes(bytes))
    })
}

pub fn reference_file(
    path: &str,
    start: u64,
    count: usize,
    layout: Bars,
) -> Result<Vec<u16>, String> {
    let mut file = File::open(path).map_err(|error| format!("{path}: {error}"))?;
    let file_size = file
        .metadata()
        .map_err(|error| format!("{path}: {error}"))?
        .len();
    let record_size = (4 + 2 * FIELD) as u64;
    let mut words = Vec::new();
    for offset in 0..count {
        let field = start
            .checked_add(offset as u64)
            .ok_or_else(|| format!("Reference offset overflow in {path}"))?;
        let record = field
            .checked_sub(1)
            .and_then(|n| n.checked_mul(record_size))
            .ok_or_else(|| format!("Reference offset overflow in {path}"))?;
        file.seek(SeekFrom::Start(record))
            .map_err(|error| format!("{path}: {error}"))?;
        let mut marker = [0; 4];
        if file.read_exact(&mut marker).is_err() {
            return Err(format!("Expected reference marker {field} in {path}"));
        }
        let expected = u32::try_from(field)
            .map_err(|_| format!("Expected reference marker {field} in {path}"))?;
        if u32::from_le_bytes(marker) != expected {
            return Err(format!("Expected reference marker {field} in {path}"));
        }
        if file_size.saturating_sub(record) < record_size {
            return Err(format!(
                "Expected complete reference field {field} in {path}"
            ));
        }
        words.push(bars_at(&mut file, record + 4, path, layout)?);
    }
    Ok(words)
}

/// Non-black runs of a raw RGB565 field in Hires dots, one row per line.
/// Only the lines that the photographs resolve are listed.
pub fn bar_runs(data: &[u8]) -> Result<Vec<String>, String> {
    if data.len() != FIELD {
        return Err("Expected a complete PAL RGB565 field".into());
    }
    let (rows, _) = data.as_chunks::<PITCH>();
    let mut listed = Vec::new();
    for line in 0x58..0xb8 {
        let (dots, _) = rows[line - 26].as_chunks::<2>();
        let lit = |x: usize| dots.get(x).is_some_and(|dot| *dot != [0, 0]);
        let mut text = format!("{line:02x}");
        let mut start = 0;
        for x in 0..=WIDTH {
            let before = x > 0 && lit(x - 1);
            if lit(x) && !before {
                start = x;
            } else if before && !lit(x) {
                let _ = write!(text, " {start}-{x}");
            }
        }
        if text.len() > 2 {
            listed.push(text);
        }
    }
    Ok(listed)
}

/// Undo the line doubling of one recorded reference field.
pub fn reference_field(path: &Path, field: u32) -> Result<Vec<u8>, String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    let mut file = File::open(path).map_err(fail)?;
    let record = (4 + DOUBLE_FIELD) as u64;
    file.seek(SeekFrom::Start(u64::from(field - 1) * record))
        .map_err(fail)?;
    let mut marker = [0; 4];
    file.read_exact(&mut marker).map_err(fail)?;
    if u32::from_le_bytes(marker) != field {
        return Err(format!("Expected reference marker {field}"));
    }
    let mut bytes = vec![0; DOUBLE_FIELD];
    file.read_exact(&mut bytes).map_err(fail)?;
    let (rows, _) = bytes.as_chunks::<PITCH>();
    Ok(rows.iter().step_by(2).flatten().copied().collect())
}

/// Strict comparison of complete lines, with the first difference.
pub fn compare_runs(name: &str, label: &str, expected: &[String], actual: &[String]) -> bool {
    if expected == actual && !actual.is_empty() {
        println!("{name} {label} EXACT {}", actual.len());
        return false;
    }
    let only = |a: &[String], b: &[String]| a.iter().filter(|row| !b.contains(row)).count();
    let first = (0..expected.len().max(actual.len()))
        .find(|&i| expected.get(i) != actual.get(i))
        .map_or_else(String::new, |i| {
            format!(
                ", first {:?} Rumiga {:?}",
                expected.get(i).map_or("none", String::as_str),
                actual.get(i).map_or("none", String::as_str)
            )
        });
    println!(
        "{name} {label} DIFFERENT {} of {} lines{first}",
        only(expected, actual).max(only(actual, expected)),
        expected.len()
    );
    true
}

pub fn compare_tod(
    name: &str,
    label: &str,
    values: &[u16],
    observed: &[u16],
    photo: u16,
    fields: usize,
) -> Result<bool, String> {
    if values.len() != observed.len() {
        let direction = if values.len() > observed.len() {
            "shorter"
        } else {
            "longer"
        };
        return Err(format!("zip() argument 2 is {direction} than argument 1"));
    }
    if observed.is_empty() {
        return Err("No TOD observations".into());
    }
    let mut differences = Vec::new();
    let mut hits = 0;
    let mut final_value = 0_u16;
    for (index, (actual, expected)) in values.iter().zip(observed).enumerate() {
        if *expected == photo {
            hits += 1;
        }
        final_value = *expected;
        if actual != expected {
            differences.push((fields + index, actual, expected));
        }
    }
    let first = differences
        .first()
        .map_or_else(String::new, |(field, actual, expected)| {
            format!(", first {field} (Rumiga {actual:04X}, {label} {expected:04X})")
        });
    println!(
        "{name} {label} {} {}/{} different{first} photo hits {hits}, final {final_value:04X}",
        if differences.is_empty() {
            "EXACT"
        } else {
            "DIFFERENT"
        },
        differences.len(),
        values.len()
    );
    Ok(!differences.is_empty())
}

pub fn boot_video(output: &Path, paths: &[(&str, PathBuf)], fields: u64) -> Result<bool, String> {
    let output = std::fs::read(output).map_err(|e| e.to_string())?;
    let number = u64::from_le_bytes(output.get(..8).unwrap_or(&[]).try_into().unwrap_or([0; 8]));
    if number != fields || output.len() != 8 + FIELD {
        println!("Video DIFFERENT, expected complete window {fields} got {number}");
        return Ok(true);
    }
    let actual = rgb565_field(&output[8..]);

    if paths.is_empty() {
        return Err("Missing video references".into());
    }
    let mut different = false;
    for (label, path) in paths {
        let mut reference =
            File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let record_size = 4 + DOUBLE_FIELD;
        let offset = fields
            .checked_sub(1)
            .and_then(|field| usize::try_from(field).ok())
            .and_then(|field| field.checked_mul(record_size))
            .ok_or_else(|| "Video reference offset overflow".to_owned())?;
        reference
            .seek(SeekFrom::Start(offset as u64))
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut marker = [0; 4];
        if reference.read_exact(&mut marker).is_err() {
            return Err(format!("{label} missing or interlaced field"));
        }
        let expected_marker =
            u32::try_from(fields).map_err(|_| format!("{label} missing or interlaced field"))?;
        if u32::from_le_bytes(marker) != expected_marker {
            return Err(format!("{label} missing or interlaced field"));
        }
        let mut expected = vec![0; DOUBLE_FIELD];
        if reference.read_exact(&mut expected).is_err() {
            return Err(format!("{label}: wrong field size"));
        }
        different |=
            pixel_difference(&format!("RGB565 field {number}"), label, &expected, &actual)? != 0;
    }
    Ok(different)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Vec<u8> {
        vec![0; FIELD]
    }

    #[test]
    fn field_framing_and_doubled_scanlines() {
        let mut field = image();
        field[..2].copy_from_slice(&0x1234_u16.to_le_bytes());
        field[FIELD - 2..].copy_from_slice(&0x5678_u16.to_le_bytes());
        let projected = rgb565_field(&field);
        assert_eq!(&projected[PITCH..PITCH + 2], &[0x34, 0x12]);
        assert_eq!(&projected[DOUBLE_FIELD - 2..], &[0x78, 0x56]);
        let mut frame = vec![1, 0, 0, 0];
        frame.extend(projected);
        assert!(framed(&frame).is_ok());
        assert!(framed(&frame[1..]).is_err());
        frame.push(0);
        assert!(framed(&frame).is_err());
    }
    #[test]
    fn tod_bars_preserve_bit_order_and_reject_bad_colour_or_length() {
        let mut field = image();
        for (index, bit) in "0000010111001111".bytes().enumerate() {
            let line = 24 + (index / 8) * 48 + (index % 8) * 4;
            let offset = line * PITCH + 720;
            let colour: u16 = if bit == b'0' { 0x3186 } else { 0xCE79 };
            field[offset..offset + 2].copy_from_slice(&colour.to_le_bytes());
        }
        assert_eq!(bars(&field, false, TOD_BARS).unwrap(), 0x05CF);
        assert!(
            bars(&field[..FIELD - 1], false, TOD_BARS)
                .unwrap_err()
                .contains("complete")
        );
        field[(126 - 26) * PITCH + 720] = 0;
        assert!(
            bars(&field, false, TOD_BARS)
                .unwrap_err()
                .contains("bar colour")
        );
    }

    #[test]
    fn bar_runs_list_lines_and_reject_a_shifted_bar() {
        let mut field = vec![0; FIELD];
        let mut paint = |line: usize, dots: std::ops::Range<usize>| {
            for x in dots {
                field[(line - 26) * PITCH + 2 * x] = 0xff;
            }
        };
        paint(0x57, 0..10);
        paint(0x60, 48..128);
        paint(0x60, 744..752);
        paint(0xb7, 0..4);
        let rows = bar_runs(&field).unwrap();
        assert_eq!(rows, ["60 48-128 744-752", "b7 0-4"]);
        assert!(bar_runs(&field[1..]).is_err());
        assert!(!compare_runs("test", "photo", &rows, &rows));
        assert!(compare_runs("test", "photo", &rows, &rows[..1]));
        assert!(compare_runs("test", "photo", &[], &[]));
        field[(0x60 - 26) * PITCH + 2 * 47] = 1;
        assert!(compare_runs(
            "test",
            "photo",
            &rows,
            &bar_runs(&field).unwrap()
        ));

        let file = tempfile::NamedTempFile::new().unwrap();
        let mut bytes = 1_u32.to_le_bytes().to_vec();
        bytes.extend(rgb565_field(&field));
        std::fs::write(file.path(), &bytes).unwrap();
        assert_eq!(reference_field(file.path(), 1).unwrap(), field);
        assert!(reference_field(file.path(), 2).is_err());
    }

    #[test]
    fn serial_bars_read_icr_above_sdr_and_every_field_counts() {
        let mut field = image();
        for (index, bit) in "0000100001001011".bytes().enumerate() {
            let line = 0x30 + (index / 8) * 0x50 + (index % 8) * 8 + 4 - 26;
            let offset = line * PITCH + 720;
            let colour: u16 = if bit == b'0' { 0x3186 } else { 0xCE79 };
            field[offset..offset + 2].copy_from_slice(&colour.to_le_bytes());
        }
        assert_eq!(bars(&field, false, SERIAL_BARS).unwrap(), 0x084B);
        assert!(!static_bars("test", &[0xa5, 0xa5], 0xa5, None, 200));
        assert!(static_bars("test", &[0xa5, 0x8a5], 0xa5, None, 200));
        assert!(static_bars("test", &[], 0xa5, None, 200));
        let mut slow = [0xaa; 20];
        assert!(!static_bars("test", &slow, 0xaa, Some(0x8aa), 200));
        for i in [3, 11, 19] {
            slow[i] = 0x8aa;
        }
        assert!(!static_bars("test", &slow, 0xaa, Some(0x8aa), 200));
        slow[12] = 0x8aa;
        assert!(static_bars("test", &slow, 0xaa, Some(0x8aa), 200));
    }

    #[test]
    fn pixel_difference_counts_every_pixel_and_reports_expected_geometry() {
        let expected = vec![0; DOUBLE_FIELD];
        let mut actual = expected.clone();
        actual[DOUBLE_FIELD - 1] = 1;
        assert_eq!(
            pixel_difference("case", "ref", &expected, &actual).unwrap(),
            1
        );
        assert!(pixel_difference("case", "ref", &expected[..FIELD], &actual).is_err());
    }

    #[test]
    fn indexed_reference_checks_markers_and_full_records() {
        let record_size = 4 + 2 * FIELD;
        let mut data = vec![0; 3 * record_size];
        for field in 1_u32..=3 {
            let offset = (field as usize - 1) * record_size;
            data[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
            for pixel in data[offset + 4..offset + record_size]
                .as_chunks_mut::<2>()
                .0
            {
                pixel.copy_from_slice(&0x3186_u16.to_le_bytes());
            }
        }
        let path = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(path.path(), &data).unwrap();
        assert_eq!(
            reference_file(path.path().to_str().unwrap(), 2, 2, TOD_BARS).unwrap(),
            vec![0; 2]
        );
        data[record_size] = 0;
        std::fs::write(path.path(), &data).unwrap();
        assert!(
            reference_file(path.path().to_str().unwrap(), 2, 1, TOD_BARS)
                .unwrap_err()
                .contains("marker 2")
        );
        data[record_size] = 2;
        std::fs::write(path.path(), &data[..2 * record_size + 8]).unwrap();
        assert!(
            reference_file(path.path().to_str().unwrap(), 2, 2, TOD_BARS)
                .unwrap_err()
                .contains("complete")
        );
    }

    #[test]
    fn boot_checkpoint_comparison_seeks_one_field_and_rejects_mismatch() {
        let output = tempfile::NamedTempFile::new().unwrap();
        let reference = tempfile::NamedTempFile::new().unwrap();
        let mut candidate = 2_u64.to_le_bytes().to_vec();
        candidate.resize(8 + FIELD, 0);
        std::fs::write(output.path(), candidate).unwrap();
        let mut record = vec![0; 2 * (4 + DOUBLE_FIELD)];
        let offset = 4 + DOUBLE_FIELD;
        record[offset..offset + 4].copy_from_slice(&2_u32.to_le_bytes());
        std::fs::write(reference.path(), &record).unwrap();
        let paths = [("reference", reference.path().to_path_buf())];
        assert!(!boot_video(output.path(), &paths, 2).unwrap());
        record[offset + 4 + DOUBLE_FIELD - 1] = 1;
        std::fs::write(reference.path(), record).unwrap();
        assert!(boot_video(output.path(), &paths, 2).unwrap());
        assert!(boot_video(output.path(), &paths, 1).unwrap());
    }
    #[test]
    fn final_value_does_not_hide_earlier_difference() {
        assert!(!tod_regression("test", &[0x571, 0x570], 0x571, 0x570, 200).unwrap());
        assert!(tod_regression("test", &[0x671, 0x570], 0x571, 0x570, 200).unwrap());
        assert!(compare_tod("test", "ref", &[0x571, 0x570], &[0x570, 0x570], 0x571, 200).unwrap());
        assert!(compare_tod("test", "ref", &[1], &[], 0, 200).is_err());
    }
}
