//! Parsing and comparison of raw PAL video observations.
use serde_json::{Value, json};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

const WIDTH: usize = 752;
const LINES: usize = 286;
const PITCH: usize = WIDTH * 2;
const FIELD: usize = PITCH * LINES;
const DOUBLE_FIELD: usize = FIELD * 2;

fn usize_value(data: &Value, key: &str) -> Result<usize, String> {
    usize::try_from(super::number(data, key)?).map_err(|_| format!("Invalid {key}"))
}

fn rgb565_field(raw: &[u8]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(DOUBLE_FIELD);
    let (rows, _) = raw.as_chunks::<PITCH>();
    for row in rows {
        pixels.extend_from_slice(row);
        pixels.extend_from_slice(row);
    }
    pixels
}

fn candidate_fields<'a>(
    data: &[u8],
    names: &'a [Value],
) -> Result<Vec<(&'a str, Vec<u8>)>, String> {
    if names.is_empty() {
        return Err("Missing video probes".into());
    }
    let mut fields = Vec::with_capacity(names.len());
    let mut at = 0;
    for name in names {
        let name = name.as_str().ok_or("Invalid video probe name")?;
        let line_end = data[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map(|offset| at + offset)
            .ok_or_else(|| format!("{name}: invalid candidate order"))?;
        let candidate_name = std::str::from_utf8(&data[at..line_end])
            .map_err(|_| format!("{name}: invalid candidate order"))?;
        if candidate_name != name {
            return Err(format!("{name}: invalid candidate order"));
        }
        at = line_end + 1;
        let end = at
            .checked_add(FIELD)
            .ok_or_else(|| format!("{name}: truncated candidate"))?;
        let raw = data
            .get(at..end)
            .ok_or_else(|| format!("{name}: truncated candidate"))?;
        fields.push((name, rgb565_field(raw)));
        at = end;
    }
    if at != data.len() {
        return Err("Unexpected candidate data".into());
    }
    Ok(fields)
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

fn compare_fields(data: &Value) -> Result<Value, String> {
    let raw = super::bytes(&data["candidate"])?;
    let fields = candidate_fields(&raw, super::array(data, "names")?)?;
    let observations = data["observations"]
        .as_array()
        .ok_or("Missing observations")?;
    let labels = data["labels"].as_array().ok_or("Missing labels")?;
    if labels.is_empty() {
        return Err("Missing video references".into());
    }
    let mut observation = observations.iter();
    let mut different = false;
    for (case, actual) in fields {
        for label in labels {
            let label = label.as_str().ok_or("Invalid label")?;
            let item = observation
                .next()
                .ok_or_else(|| format!("{case}: missing or unordered {label} field"))?;
            if item["case"].as_str() != Some(case) || item["label"].as_str() != Some(label) {
                return Err(format!("{case}: missing or unordered {label} field"));
            }
            let framed = super::bytes(&item["pixels"])?;
            if framed.get(..4) != Some(&[1, 0, 0, 0][..]) {
                return Err("Expected first non-interlaced field".into());
            }
            let expected = &framed[4..];
            different |= pixel_difference(case, label, expected, &actual)? != 0;
        }
    }
    if observation.next().is_some() {
        return Err("Extra observation".into());
    }
    Ok(json!(u8::from(different)))
}

fn bars(data: &[u8], doubled: bool) -> Result<u16, String> {
    let rows = if doubled { 2 } else { 1 };
    if data.len() != rows * FIELD {
        return Err("Expected a complete PAL RGB565 field".into());
    }
    decode_bars(rows, |offset| {
        Ok(u16::from_le_bytes([data[offset], data[offset + 1]]))
    })
}

// Each row contains eight TOD bits. The two formats differ only in vertical doubling.
fn decode_bars(
    rows: usize,
    mut read: impl FnMut(usize) -> Result<u16, String>,
) -> Result<u16, String> {
    let mut word = 0_u16;
    for start in [50, 98] {
        for line in (start..start + 32).step_by(4) {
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

fn sample(data: &[u8], field: u64, path: &str) -> Result<u16, String> {
    let marker = u64::from_le_bytes(data.get(..8).unwrap_or(&[]).try_into().unwrap_or([0; 8]));
    if marker != field {
        return Err(format!("Expected field {field} in {path}"));
    }
    bars(data.get(8..).unwrap_or_default(), false)
}

fn tod_samples(data: &Value) -> Result<Value, String> {
    let samples = data["samples"].as_array().ok_or("Missing samples")?;
    let mut values = Vec::with_capacity(samples.len());
    for item in samples {
        let path = super::file(&item["path"])?;
        let image = super::bytes(&item["path"])?;
        values.push(json!(sample(&image, super::number(item, "field")?, path)?));
    }
    Ok(json!(values))
}

fn tod_regression(data: &Value) -> Result<Value, String> {
    let name = super::text(data, "name")?;
    let values = data["values"].as_array().ok_or("Missing values")?;
    if values.is_empty() {
        return Err("Missing TOD samples".into());
    }
    let photo = u16::try_from(super::number(data, "photo")?).map_err(|_| "Invalid photo")?;
    let expected =
        u16::try_from(super::number(data, "expected")?).map_err(|_| "Invalid expected value")?;
    let first_field = super::number(data, "first_field")?;
    let decoded = values
        .iter()
        .map(|value| {
            u16::try_from(value.as_u64().ok_or("Invalid TOD sample")?)
                .map_err(|_| "Invalid TOD sample")
        })
        .collect::<Result<Vec<_>, _>>()?;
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
    Ok(json!(failed))
}

fn bars_at(file: &mut File, image_at: u64, path: &str) -> Result<u16, String> {
    decode_bars(2, |offset| {
        let mut bytes = [0; 2];
        file.seek(SeekFrom::Start(image_at + offset as u64))
            .and_then(|_| file.read_exact(&mut bytes))
            .map_err(|error| format!("{path}: {error}"))?;
        Ok(u16::from_le_bytes(bytes))
    })
}

fn reference_file(path: &str, start: u64, count: usize) -> Result<Vec<u16>, String> {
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
        words.push(bars_at(&mut file, record + 4, path)?);
    }
    Ok(words)
}

fn compare_tod(data: &Value) -> Result<Value, String> {
    let name = super::text(data, "name")?;
    let label = super::text(data, "label")?;
    let values = data["values"].as_array().ok_or("Missing values")?;
    let observed = data["observed"].as_array().ok_or("Missing observed")?;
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
    let fields = usize_value(data, "first_field")?;
    let photo = u16::try_from(super::number(data, "photo")?).map_err(|_| "Invalid photo")?;
    let mut differences = Vec::new();
    let mut hits = 0;
    let mut final_value = 0_u16;
    for (index, (actual, expected)) in values.iter().zip(observed).enumerate() {
        let actual = actual.as_u64().ok_or("Invalid Rumiga value")?;
        let expected = expected.as_u64().ok_or("Invalid reference value")?;
        if expected == u64::from(photo) {
            hits += 1;
        }
        final_value = u16::try_from(expected).map_err(|_| "Invalid reference value")?;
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
    Ok(json!(!differences.is_empty()))
}

fn boot_video(data: &Value) -> Result<Value, String> {
    let output = super::bytes(&data["output"])?;
    let fields = super::number(data, "fields")?;
    let number = u64::from_le_bytes(output.get(..8).unwrap_or(&[]).try_into().unwrap_or([0; 8]));
    if number != fields || output.len() != 8 + FIELD {
        println!("Video DIFFERENT, expected complete window {fields} got {number}");
        return Ok(json!(true));
    }
    let actual = rgb565_field(&output[8..]);
    let paths = super::array(data, "paths")?;
    if paths.is_empty() {
        return Err("Missing video references".into());
    }
    let mut different = false;
    for entry in paths {
        let label = super::text(entry, "label")?;
        let path = super::file(&entry["path"])?;
        let mut reference = File::open(path).map_err(|error| format!("{path}: {error}"))?;
        let record_size = 4 + DOUBLE_FIELD;
        let offset = fields
            .checked_sub(1)
            .and_then(|field| usize::try_from(field).ok())
            .and_then(|field| field.checked_mul(record_size))
            .ok_or_else(|| "Video reference offset overflow".to_owned())?;
        reference
            .seek(SeekFrom::Start(offset as u64))
            .map_err(|error| format!("{path}: {error}"))?;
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
    Ok(json!(different))
}

fn collisions(data: &Value) -> Result<Value, String> {
    let terminal = |key| {
        super::array(data, key)?
            .last()
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Missing {key} collision row"))
    };
    Ok(json!(super::disk::readbacks(
        super::text(data, "case")?,
        super::text(data, "stream")?,
        terminal("expected")?,
        terminal("actual")?
    )?))
}

pub fn evaluate(op: &str, data: &Value) -> Result<Value, String> {
    match op {
        "video.compare_fields" => compare_fields(data),
        "video.verdict" => {
            let expected = super::bytes(&data["expected"])?;
            let actual = super::bytes(&data["actual"])?;
            let count = pixel_difference(
                super::text(data, "name")?,
                super::text(data, "label")?,
                &expected,
                &actual,
            )?;
            Ok(json!(count))
        }
        "video.bars" => {
            let image = super::bytes(&data["data"])?;
            Ok(json!(bars(
                &image,
                data["doubled"].as_bool().unwrap_or(false)
            )?))
        }
        "video.sample" => {
            let path = super::file(&data["data"])?;
            let image = super::bytes(&data["data"])?;
            Ok(json!(sample(&image, super::number(data, "field")?, path)?))
        }
        "video.tod_samples" => tod_samples(data),
        "video.tod_regression" => tod_regression(data),
        "video.reference" => {
            let path = super::file(&data["path"])?;
            Ok(json!(reference_file(
                path,
                super::number(data, "start")?,
                usize_value(data, "count")?,
            )?))
        }
        "video.compare_tod" => compare_tod(data),
        "video.boot_compare" => boot_video(data),
        "video.collisions" => collisions(data),
        _ => Err(format!("Unknown operation {op}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> Vec<u8> {
        vec![0; FIELD]
    }

    #[test]
    fn candidate_framing_projects_each_scanline_twice() {
        let name = "probe";
        let mut raw = format!("{name}\n").into_bytes();
        let mut field = image();
        field[..2].copy_from_slice(&0x1234_u16.to_le_bytes());
        field[FIELD - 2..].copy_from_slice(&0x5678_u16.to_le_bytes());
        raw.extend_from_slice(&field);
        let names = [json!(name)];
        let projected = candidate_fields(&raw, &names).unwrap();
        assert_eq!(projected.len(), 1);
        assert_eq!(&projected[0].1[..2], &[0x34, 0x12]);
        assert_eq!(&projected[0].1[PITCH..PITCH + 2], &[0x34, 0x12]);
        assert_eq!(&projected[0].1[DOUBLE_FIELD - 2..], &[0x78, 0x56]);
    }

    #[test]
    fn candidate_rejects_bad_order_short_fields_and_trailing_bytes() {
        let name = "probe";
        let names = [json!(name)];
        assert!(
            candidate_fields(b"wrong\n", &names)
                .unwrap_err()
                .contains("order")
        );
        let name = names[0].as_str().unwrap();
        let mut short = name.as_bytes().to_vec();
        short.push(b'\n');
        assert!(
            candidate_fields(&short, &names)
                .unwrap_err()
                .contains("truncated")
        );
        let mut trailing = format!("{name}\n").into_bytes();
        trailing.resize(trailing.len() + FIELD + 1, 0);
        assert!(
            candidate_fields(&trailing, &names)
                .unwrap_err()
                .contains("Unexpected")
        );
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
        assert_eq!(bars(&field, false).unwrap(), 0x05CF);
        assert!(
            bars(&field[..FIELD - 1], false)
                .unwrap_err()
                .contains("complete")
        );
        field[(126 - 26) * PITCH + 720] = 0;
        assert!(bars(&field, false).unwrap_err().contains("bar colour"));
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
            reference_file(path.path().to_str().unwrap(), 2, 2).unwrap(),
            vec![0; 2]
        );
        data[record_size] = 0;
        std::fs::write(path.path(), &data).unwrap();
        assert!(
            reference_file(path.path().to_str().unwrap(), 2, 1)
                .unwrap_err()
                .contains("marker 2")
        );
        data[record_size] = 2;
        std::fs::write(path.path(), &data[..2 * record_size + 8]).unwrap();
        assert!(
            reference_file(path.path().to_str().unwrap(), 2, 2)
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
        let request = json!({
            "output": output.path().to_string_lossy(),
            "fields": 2,
            "paths": [{"label": "reference", "path": reference.path().to_string_lossy()}]
        });
        assert_eq!(boot_video(&request).unwrap(), json!(false));
        record[offset + 4 + DOUBLE_FIELD - 1] = 1;
        std::fs::write(reference.path(), record).unwrap();
        assert_eq!(boot_video(&request).unwrap(), json!(true));
    }

    #[test]
    fn candidate_reference_comparison_uses_the_production_parser() {
        let candidate_file = tempfile::NamedTempFile::new().unwrap();
        let reference_file = tempfile::NamedTempFile::new().unwrap();
        let mut candidate = b"probe\n".to_vec();
        candidate.resize(candidate.len() + FIELD, 0);
        std::fs::write(candidate_file.path(), candidate).unwrap();
        let mut framed = vec![0; 4 + DOUBLE_FIELD];
        framed[..4].copy_from_slice(&1_u32.to_le_bytes());
        std::fs::write(reference_file.path(), &framed).unwrap();
        let request = json!({
            "candidate": {"file": candidate_file.path().to_string_lossy()},
            "names": ["probe"],
            "labels": ["WinUAE"],
            "observations": [{
                "case": "probe",
                "label": "WinUAE",
                "pixels": {"file": reference_file.path().to_string_lossy()}
            }]
        });
        assert_eq!(compare_fields(&request).unwrap(), json!(0));
        let last = framed.len() - 1;
        framed[last] = 1;
        std::fs::write(reference_file.path(), &framed).unwrap();
        assert_eq!(compare_fields(&request).unwrap(), json!(1));
    }

    #[test]
    fn tod_photo_regression_and_reference_summary_match_expected_rules() {
        let regression = json!({
            "name": "probe",
            "values": [0x05CE, 0x05CF, 0x05CF],
            "photo": 0x05CF,
            "expected": 0x05CF,
            "first_field": 200
        });
        assert_eq!(tod_regression(&regression).unwrap(), json!(false));
        let failed = json!({
            "name": "probe",
            "values": [0x04CE, 0x04CF, 0x04CF],
            "photo": 0x05CF,
            "expected": 0x05CE,
            "first_field": 200
        });
        assert_eq!(tod_regression(&failed).unwrap(), json!(true));
        let compare = json!({
            "name": "probe",
            "label": "ref",
            "values": [1, 2, 3],
            "observed": [1, 4, 3],
            "photo": 4,
            "first_field": 200
        });
        assert_eq!(compare_tod(&compare).unwrap(), json!(true));
    }
}
