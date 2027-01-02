//! Validated cold boot captures from private, checksum-pinned media.

use super::lab;
use super::native::{self, BuildPaths, Controls, Extra, Machine, Replay};
use super::{markers, observe, read, write};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::Builder;
use toml::Value;

const CASES: &str = "tools/conformance/cases";
const ADF_BYTES: u64 = rumiga_conformance::df0::ADF_BYTES as u64;
const MEDIA_PREFIX: &str = "RUMIGA_MEDIA_";

#[derive(Clone, Debug, Eq, PartialEq)]
struct Case {
    name: String,
    board: String,
    disk: String,
    input: Option<String>,
    slow_kib: u32,
    checkpoints: Vec<u32>,
    swaps: Vec<(u32, u8)>,
}

#[derive(Clone, Debug)]
struct Definitions {
    media: BTreeMap<String, String>,
    cases: BTreeMap<String, Case>,
    case_order: Vec<String>,
    reserved: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum MediaError {
    Missing(String),
    Invalid(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Request {
    case: String,
    engine: String,
    prefix: Option<u32>,
    keep: bool,
    qualification: bool,
}

fn require(condition: bool, message: impl Into<String>) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

fn cases_root(root: &Path) -> PathBuf {
    root.join(CASES)
}

fn parse(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn table<'a>(value: &'a Value, key: &str) -> Result<&'a toml::map::Map<String, Value>, String> {
    value
        .get(key)
        .and_then(Value::as_table)
        .ok_or_else(|| format!("missing or invalid {key}"))
}

fn digest_shape(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn names_in_case_order(path: &Path) -> Result<Vec<String>, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let name = line.strip_prefix("[case.")?.strip_suffix(']')?;
            Some(name.trim_matches('"').to_owned())
        })
        .collect())
}

fn value_u32(value: Option<&Value>, context: &str) -> Result<u32, String> {
    value
        .and_then(Value::as_integer)
        .and_then(|number| u32::try_from(number).ok())
        .ok_or_else(|| format!("{context}: expected a non-negative integer"))
}

fn parse_case(name: &str, value: &Value, media: &BTreeMap<String, String>) -> Result<Case, String> {
    let board = value
        .get("board")
        .and_then(Value::as_str)
        .ok_or_else(|| name.to_owned())?;
    let disk = value
        .get("disk")
        .and_then(Value::as_str)
        .ok_or_else(|| name.to_owned())?;
    require(
        ["a500", "a600", "a1200"].contains(&board) && media.contains_key(disk),
        name,
    )?;
    let checkpoints = value
        .get("checkpoints")
        .and_then(Value::as_array)
        .filter(|points| !points.is_empty())
        .ok_or_else(|| name.to_owned())?
        .iter()
        .map(|point| value_u32(Some(point), name))
        .collect::<Result<Vec<_>, _>>()?;
    require(
        checkpoints.first() == Some(&1) && checkpoints.windows(2).all(|pair| pair[0] < pair[1]),
        name,
    )?;
    let input = value
        .get("input")
        .map(|input| {
            input
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("{name}: invalid input name"))
        })
        .transpose()?;
    let slow_kib = value
        .get("slow_kib")
        .map(|value| value_u32(Some(value), name))
        .transpose()?
        .unwrap_or(0);
    let mut swaps = Vec::new();
    if let Some(swap_values) = value.get("swaps") {
        let swap_values = swap_values
            .as_array()
            .ok_or_else(|| format!("{name}: invalid swaps"))?;
        let mut last = 0;
        let mut mounted = true;
        for swap in swap_values {
            let pair = swap
                .as_array()
                .filter(|pair| pair.len() == 2)
                .ok_or_else(|| format!("{name}: invalid swap"))?;
            let field = value_u32(pair.first(), name)?;
            let disk_number = value_u32(pair.get(1), name)?;
            require(
                last < field
                    && field < *checkpoints.last().unwrap_or(&0)
                    && checkpoints.binary_search(&field).is_ok()
                    && (disk_number != 0) != mounted
                    && [0, 1, 2, 6].contains(&disk_number),
                format!("{name}: invalid swap"),
            )?;
            last = field;
            mounted = disk_number != 0;
            let disk_number = u8::try_from(disk_number)
                .map_err(|error| format!("{name}: invalid swap number: {error}"))?;
            swaps.push((field, disk_number));
        }
    }
    Ok(Case {
        name: name.to_owned(),
        board: board.to_owned(),
        disk: disk.to_owned(),
        input,
        slow_kib,
        checkpoints,
        swaps,
    })
}

fn definitions(root: &Path) -> Result<Definitions, String> {
    let folder = cases_root(root);
    let matrix_path = folder.join("matrix.toml");
    let reserved_path = folder.join("holdouts.toml");
    let matrix = parse(&matrix_path)?;
    let reserved = parse(&reserved_path)?;
    let mut media = BTreeMap::new();
    let mut case_values = BTreeMap::new();
    let mut case_order = names_in_case_order(&matrix_path)?;
    let matrix_media = table(&matrix, "media")?;
    let reserved_media = table(&reserved, "media")?;
    let matrix_cases = table(&matrix, "case")?;
    let reserved_cases = table(&reserved, "case")?;
    require(
        matrix_media
            .keys()
            .all(|key| !reserved_media.contains_key(key))
            && matrix_cases
                .keys()
                .all(|key| !reserved_cases.contains_key(key)),
        "Duplicate identity",
    )?;
    for (key, value) in matrix_media.iter().chain(reserved_media) {
        let digest = value
            .as_str()
            .ok_or_else(|| format!("{key}: invalid media digest"))?;
        media.insert(key.clone(), digest.to_owned());
    }
    for (key, value) in matrix_cases.iter().chain(reserved_cases) {
        case_values.insert(key.clone(), value.clone());
    }
    let input_values = table(&matrix, "inputs")?;
    let mut inputs = BTreeMap::new();
    for (key, value) in input_values {
        inputs.insert(
            key.clone(),
            value
                .as_str()
                .ok_or_else(|| format!("{key}: invalid input digest"))?
                .to_owned(),
        );
    }
    let unique_digests: BTreeSet<_> = media.values().collect();
    require(
        unique_digests.len() == media.len() && media.values().all(|digest| digest_shape(digest)),
        "Duplicate or invalid media digest",
    )?;
    require(
        inputs.values().all(|digest| digest_shape(digest)),
        "Invalid input digest",
    )?;

    let reserved_names: BTreeSet<_> = reserved_cases.keys().cloned().collect();
    let mut cases = BTreeMap::new();
    let mut seen_families = BTreeSet::new();
    for name in case_order.iter().chain(reserved_cases.keys()) {
        let value = case_values.get(name).ok_or_else(|| name.clone())?;
        let case = parse_case(name, value, &media)?;
        if reserved_names.contains(name) {
            seen_families.insert(if case.board == "a1200" { "020" } else { "000" });
            require(
                !case_values.iter().any(|(other_name, other)| {
                    if other_name == name {
                        return false;
                    }
                    other.get("disk").and_then(Value::as_str) == Some(&case.disk)
                }),
                "Holdout reused",
            )?;
        }
        if let Some(input) = &case.input {
            let expected = inputs
                .get(input)
                .ok_or_else(|| format!("{name}: input digest"))?;
            let input_path = folder.join("inputs").join(format!("{input}.input"));
            require(
                lab::digest(&input_path)? == *expected,
                format!("{name}: input digest"),
            )?;
        }
        cases.insert(name.clone(), case);
    }
    require(
        seen_families == BTreeSet::from(["000", "020"]),
        "Missing CPU family",
    )?;
    case_order.extend(reserved_cases.keys().cloned());
    Ok(Definitions {
        media,
        cases,
        case_order,
        reserved: reserved_names,
    })
}

fn expected_size(id: &str) -> u64 {
    match id {
        "a500" => Machine::a500().rom_size,
        "a600" => Machine::a600().rom_size,
        "a1200" => Machine::a1200().rom_size,
        _ => ADF_BYTES,
    }
}

fn checked_media_path(
    definitions: &Definitions,
    id: &str,
    source: Option<&Path>,
) -> Result<PathBuf, MediaError> {
    let expected = definitions
        .media
        .get(id)
        .ok_or_else(|| MediaError::Invalid(format!("unknown media {id}")))?;
    let variable = format!("{MEDIA_PREFIX}{}", id.to_uppercase());
    let Some(source) = source else {
        return Err(MediaError::Missing(format!("Set {variable} to {id}")));
    };
    if !source.is_file() {
        return Err(MediaError::Missing(format!("Set {variable} to {id}")));
    }
    let source = source
        .canonicalize()
        .map_err(|error| MediaError::Invalid(format!("{variable}: {error}")))?;
    let size = fs::metadata(&source)
        .map_err(|error| MediaError::Invalid(format!("{variable}: {error}")))?
        .len();
    let expected_size = expected_size(id);
    if expected_size != size {
        return Err(MediaError::Invalid(format!(
            "{variable}: unexpected size, expected {expected_size} bytes, found {size}"
        )));
    }
    let actual = lab::digest(&source)
        .map_err(|error| MediaError::Invalid(format!("{variable}: {error}")))?;
    if actual != *expected {
        return Err(MediaError::Invalid(format!(
            "{variable}: unexpected SHA-256"
        )));
    }
    Ok(source)
}

fn media_path(definitions: &Definitions, id: &str) -> Result<PathBuf, MediaError> {
    let variable = format!("{MEDIA_PREFIX}{}", id.to_uppercase());
    let source = env::var_os(&variable).map(PathBuf::from);
    checked_media_path(definitions, id, source.as_deref())
}

fn case_media_with<F>(
    definitions: &Definitions,
    case: &Case,
    mut resolve: F,
) -> Result<BTreeMap<String, PathBuf>, MediaError>
where
    F: FnMut(&Definitions, &str) -> Result<PathBuf, MediaError>,
{
    let mut keys = BTreeSet::from([case.board.clone(), case.disk.clone()]);
    keys.extend(
        case.swaps
            .iter()
            .filter(|(_, disk)| *disk != 0)
            .map(|(_, disk)| format!("ssd{disk}")),
    );
    let mut files = BTreeMap::new();
    for key in keys {
        files.insert(key.clone(), resolve(definitions, &key)?);
    }
    Ok(files)
}

fn case_media(
    definitions: &Definitions,
    case: &Case,
) -> Result<BTreeMap<String, PathBuf>, MediaError> {
    case_media_with(definitions, case, media_path)
}

fn media_at(root: &Path, id: &str) -> Result<PathBuf, String> {
    let definitions = definitions(root)?;
    media_path(&definitions, id).map_err(|error| match error {
        MediaError::Missing(message) | MediaError::Invalid(message) => message,
    })
}

/// Verify one private media file against its manifest digest and image-size contract.
pub fn media(id: &str) -> Result<PathBuf, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    media_at(&root, id)
}

fn stock_at(root: &Path) -> Result<(PathBuf, PathBuf, Vec<u32>), String> {
    stock_with(root, media_path)
}

fn stock_with<F>(root: &Path, resolve: F) -> Result<(PathBuf, PathBuf, Vec<u32>), String>
where
    F: FnMut(&Definitions, &str) -> Result<PathBuf, MediaError>,
{
    let matrix = definitions(root)?;
    let case = matrix.cases.get("stock").ok_or("Missing stock case")?;
    let files = case_media_with(&matrix, case, resolve).map_err(|error| match error {
        MediaError::Missing(message) | MediaError::Invalid(message) => message,
    })?;
    let input = case
        .input
        .as_deref()
        .ok_or("Stock case has no event input")?;
    let events = cases_root(root)
        .join("inputs")
        .join(format!("{input}.input"));
    Ok((
        files.get(&case.disk).cloned().ok_or("Missing stock disk")?,
        events,
        case.checkpoints.clone(),
    ))
}

/// Return the checked stock disk, event file and checkpoint list used by boot probes.
pub fn stock() -> Result<(PathBuf, PathBuf, Vec<u32>), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    stock_at(&root)
}

/// Ensure the capture volume can hold the requested trace and one GiB of headroom.
pub fn space(root: &Path, fields: u32) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root.display()))?;
    let result = Command::new("df")
        .arg("-Pk")
        .arg(root)
        .output()
        .map_err(|error| format!("{}: {error}", root.display()))?;
    require(
        result.status.success(),
        String::from_utf8_lossy(&result.stderr).trim().to_owned(),
    )?;
    let report = String::from_utf8(result.stdout).map_err(|error| error.to_string())?;
    let available_kib = report
        .lines()
        .nth(1)
        .and_then(|line| line.split_whitespace().nth(3))
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| "Could not read available disk space".to_owned())?;
    let required = u64::from(fields)
        .checked_mul(16 * 1024 * 1024)
        .and_then(|bytes| bytes.checked_add(1024 * 1024 * 1024))
        .ok_or_else(|| "Insufficient space for full CPU recording".to_owned())?;
    require(
        available_kib.saturating_mul(1024) >= required,
        "Insufficient space for full CPU recording",
    )
}

fn parse_request(args: &[String]) -> Result<Request, String> {
    require(
        args.len() >= 2 && args[0] == "record",
        "Expected record CASE --engine winuae|fsuae",
    )?;
    let case = args[1].clone();
    let mut engine = None;
    let mut prefix = None;
    let mut keep = false;
    let mut qualification = false;
    let mut seen = BTreeSet::new();
    let mut position = 2;
    while position < args.len() {
        let option = args[position].as_str();
        require(seen.insert(option), format!("Repeated option {option}"))?;
        match option {
            "--engine" | "--prefix" => {
                position += 1;
                let value = args
                    .get(position)
                    .ok_or_else(|| format!("Missing value for {option}"))?;
                if option == "--engine" {
                    require(
                        ["winuae", "fsuae"].contains(&value.as_str()),
                        "Expected WinUAE or FS-UAE",
                    )?;
                    engine = Some(value.clone());
                } else {
                    prefix = Some(
                        value
                            .parse::<u32>()
                            .map_err(|_| "Invalid field limit".to_owned())?,
                    );
                }
            }
            "--keep" => keep = true,
            "--qualification" => qualification = true,
            _ => return Err(format!("Unknown option {option}")),
        }
        position += 1;
    }
    Ok(Request {
        case,
        engine: engine.ok_or("Choose --engine winuae|fsuae")?,
        prefix,
        keep,
        qualification,
    })
}

fn validate_request<'a>(
    definitions: &'a Definitions,
    request: &Request,
) -> Result<&'a Case, String> {
    let case = definitions
        .cases
        .get(&request.case)
        .ok_or_else(|| format!("Unknown case {}", request.case))?;
    let end = *case.checkpoints.last().ok_or("Case has no checkpoints")?;
    let fields = request.prefix.unwrap_or(end);
    require((1..=end).contains(&fields), "Invalid field limit")?;
    if definitions.reserved.contains(&request.case) {
        require(
            request.qualification && request.prefix.is_none(),
            "Reserve runs require full --qualification",
        )?;
    }
    Ok(case)
}

fn event_subset(path: &Path, fields: u32, destination: &Path) -> Result<Option<PathBuf>, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut lines = text.lines();
    let header = lines.next().ok_or("Empty event file")?;
    let mut selected = Vec::new();
    for line in lines {
        let first = line
            .split_whitespace()
            .next()
            .ok_or_else(|| format!("Invalid event line {line:?}"))?;
        let field = first
            .parse::<u32>()
            .map_err(|_| format!("Invalid event line {line:?}"))?;
        if field < fields {
            selected.push(line);
        }
    }
    if selected.is_empty() {
        return Ok(None);
    }
    let output = destination.join("actions.input");
    let mut subset = String::new();
    subset.push_str(header);
    subset.push('\n');
    for line in selected {
        subset.push_str(line);
        subset.push('\n');
    }
    write(&output, subset)?;
    Ok(Some(output))
}

fn patched_slow_probe(source: &str) -> Result<String, String> {
    let key = "|| p.bogomem.size\n";
    require(
        source.matches(key).count() == 1,
        "Unexpected WinUAE profile validation",
    )?;
    Ok(source.replace(key, "|| p.bogomem.size != 524288\n"))
}

fn machine_for(case: &Case, files: &BTreeMap<String, PathBuf>) -> Result<Machine, String> {
    let mut machine = match case.board.as_str() {
        "a500" => Machine::a500(),
        "a600" => Machine::a600(),
        "a1200" => Machine::a1200(),
        _ => return Err(format!("Unsupported board {}", case.board)),
    };
    machine.rom = files
        .get(&case.board)
        .cloned()
        .ok_or_else(|| format!("Missing {} ROM", case.board))?;
    machine.slow_kib = case.slow_kib;
    Ok(machine)
}

struct PreparedRecord {
    machine: Machine,
    media_disk: PathBuf,
    replay: Replay,
}

fn prepare_record(
    paths: &BuildPaths,
    case: &Case,
    files: &BTreeMap<String, PathBuf>,
    root: &Path,
    fields: u32,
) -> Result<PreparedRecord, String> {
    let media_disk = files
        .get(&case.disk)
        .cloned()
        .ok_or_else(|| format!("Missing disk {}", case.disk))?;
    let mut swaps = Vec::new();
    for &(field, number) in &case.swaps {
        if field >= fields {
            break;
        }
        let swap = match number {
            0 => native::Swap::Eject,
            1 => native::Swap::Boot,
            _ => {
                let key = format!("ssd{number}");
                native::Swap::Insert(
                    files
                        .get(&key)
                        .cloned()
                        .ok_or_else(|| format!("Missing swap image {key}"))?,
                )
            }
        };
        swaps.push((field, swap));
    }
    let input_path = case.input.as_ref().map(|input| {
        cases_root(&paths.root)
            .join("inputs")
            .join(format!("{input}.input"))
    });
    let events = input_path
        .as_deref()
        .map(|path| event_subset(path, fields, root))
        .transpose()?
        .flatten();
    let machine = machine_for(case, files)?;
    let replay = Replay {
        path: events,
        fields,
        swaps,
    };
    Ok(PreparedRecord {
        machine,
        media_disk,
        replay,
    })
}

fn capture_reference(
    paths: &BuildPaths,
    engine: &str,
    root: &Path,
    machine: &Machine,
    media_disk: &Path,
    replay: &Replay,
) -> Result<(PathBuf, PathBuf), String> {
    let mut extra = Extra::default();
    match engine {
        "winuae" => {
            extra
                .settings
                .push(format!("bogomem_size={}", machine.slow_kib / 256));
            extra.synchronous_denise = true;
            let baseline = native::verify_winuae(paths)?;
            let binary = if machine.slow_kib == 0 {
                baseline
            } else {
                let source = read(&paths.winuae_out.join("src/rumiga.inc"))?;
                let observer = root.join("observer");
                fs::create_dir_all(&observer).map_err(|error| error.to_string())?;
                write(&observer.join("rumiga.inc"), patched_slow_probe(&source)?)?;
                observe::win(&paths.winuae_out, &observer, "slow")?
            };
            let trace = native::capture_winuae(
                &binary, root, root, machine, media_disk, replay, false, &extra, None,
            )?;
            Ok((binary, trace))
        }
        "fsuae" => {
            let trace = native::record_fsuae(
                root,
                machine,
                Some(media_disk),
                replay,
                false,
                Controls::default(),
                None,
                &paths.fsuae_out,
                paths,
                &extra,
            )?
            .ok_or("Missing FS-UAE capture")?;
            Ok((native::fsuae_executable(&paths.fsuae_out), trace))
        }
        _ => Err("Expected WinUAE or FS-UAE".into()),
    }
}

fn record_case(
    paths: &BuildPaths,
    definitions: &Definitions,
    request: &Request,
) -> Result<(), String> {
    let case = validate_request(definitions, request)?;
    let end = *case.checkpoints.last().ok_or("Case has no checkpoints")?;
    let fields = request.prefix.unwrap_or(end);
    let files = case_media(definitions, case).map_err(|error| match error {
        MediaError::Missing(message) | MediaError::Invalid(message) => message,
    })?;
    let target = paths.root.join("target");
    space(&target, fields)?;
    let scratch = Builder::new()
        .prefix("rumiga-cold-")
        .tempdir_in(&target)
        .map_err(|error| format!("{}: {error}", target.display()))?;
    let root = scratch.path();
    let prepared = prepare_record(paths, case, &files, root, fields)?;
    let (binary, trace) = capture_reference(
        paths,
        &request.engine,
        root,
        &prepared.machine,
        &prepared.media_disk,
        &prepared.replay,
    )?;
    let dispatches = markers(&trace, fields)?;
    let selected = case
        .checkpoints
        .iter()
        .filter(|field| **field <= fields)
        .map(|field| format!("{field}: {}", dispatches[*field as usize - 1]))
        .collect::<Vec<_>>()
        .join(", ");
    println!(
        "{} {} MEASURED {} binary {} CPU {}",
        request.case,
        request.engine,
        fields,
        lab::digest(&binary)?,
        lab::digest(&trace)?
    );
    println!("dispatches {{{selected}}}");
    if request.keep {
        let destination = target
            .join("private")
            .join(format!("{}-{}-{fields}.bin", request.case, request.engine));
        fs::create_dir_all(destination.parent().ok_or("Missing output parent")?)
            .map_err(|error| error.to_string())?;
        fs::hard_link(&trace, &destination).map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn discover_with<F>(definitions: &Definitions, mut resolve: F) -> Result<Vec<String>, String>
where
    F: FnMut(&Definitions, &str) -> Result<PathBuf, MediaError>,
{
    let mut output = Vec::new();
    for name in &definitions.case_order {
        let case = definitions.cases.get(name).ok_or_else(|| name.clone())?;
        match case_media_with(definitions, case, &mut resolve) {
            Ok(_) => output.push(format!("{name} VERIFIED")),
            Err(MediaError::Missing(reason)) => output.push(format!("{name} SKIP {reason}")),
            Err(MediaError::Invalid(reason)) => return Err(reason),
        }
    }
    Ok(output)
}

fn discover(definitions: &Definitions) -> Result<(), String> {
    for line in discover_with(definitions, media_path)? {
        println!("{line}");
    }
    Ok(())
}

/// Execute private-media discovery or a checked reference capture.
///
/// The returned boolean follows the comparison command convention and is false on success.
pub fn execute(paths: &BuildPaths, args: &[String]) -> Result<bool, String> {
    let definitions = definitions(&paths.root)?;
    match args.first().map(String::as_str) {
        Some("discover") if args.len() == 1 => {
            discover(&definitions)?;
            Ok(false)
        }
        Some("record") => {
            let request = parse_request(args)?;
            record_case(paths, &definitions, &request)?;
            Ok(false)
        }
        _ => {
            Err("Expected reference discover or reference record CASE --engine winuae|fsuae".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(path, contents).expect("write fixture");
    }

    fn write_image(path: &Path, size: usize, fill: u8) -> String {
        fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        fs::write(path, vec![fill; size]).expect("write image");
        lab::digest(path).expect("image digest")
    }

    fn fixture() -> tempfile::TempDir {
        let root = tempfile::tempdir().expect("root");
        let base = cases_root(root.path());
        let input = base.join("inputs/keys.input");
        write(&input, "RUMIGA_INPUT_V1\n2 key\n5 key\n");
        let input_sha = lab::digest(&input).expect("input digest");
        let media = [
            ("a500", 262_144, 0x11),
            ("a600", 524_288, 0x12),
            ("a1200", 524_288, 0x13),
            ("stockdisk", rumiga_conformance::df0::ADF_BYTES, 0x14),
            ("hold000", rumiga_conformance::df0::ADF_BYTES, 0x15),
            ("hold020", rumiga_conformance::df0::ADF_BYTES, 0x16),
        ]
        .into_iter()
        .map(|(name, size, fill)| {
            let digest = write_image(&base.join("private").join(name), size, fill);
            (name, digest)
        })
        .collect::<BTreeMap<_, _>>();
        write(
            &base.join("matrix.toml"),
            &format!(
                "[media]\na500 = \"{}\"\na600 = \"{}\"\na1200 = \"{}\"\nstockdisk = \"{}\"\n[inputs]\nkeys = \"{}\"\n[case.stock]\nboard = \"a500\"\ndisk = \"stockdisk\"\ninput = \"keys\"\ncheckpoints = [1, 4, 8]\n[case.dev000]\nboard = \"a600\"\ndisk = \"stockdisk\"\ncheckpoints = [1, 4]\n[case.dev020]\nboard = \"a1200\"\ndisk = \"stockdisk\"\ncheckpoints = [1, 4]\n",
                media["a500"], media["a600"], media["a1200"], media["stockdisk"], input_sha
            ),
        );
        write(
            &base.join("holdouts.toml"),
            &format!(
                "[media]\nhold000 = \"{}\"\nhold020 = \"{}\"\n[case.reserve000]\nboard = \"a600\"\ndisk = \"hold000\"\ncheckpoints = [1, 4]\n[case.reserve020]\nboard = \"a1200\"\ndisk = \"hold020\"\ncheckpoints = [1, 4]\n",
                media["hold000"], media["hold020"]
            ),
        );
        root
    }

    fn fixture_media(root: &Path) -> BTreeMap<String, PathBuf> {
        ["a500", "a600", "a1200", "stockdisk", "hold000", "hold020"]
            .into_iter()
            .map(|id| {
                (
                    id.to_owned(),
                    cases_root(root)
                        .join("private")
                        .join(id)
                        .canonicalize()
                        .expect("fixture media exists"),
                )
            })
            .collect()
    }

    #[test]
    fn definitions_preserve_case_order_and_reject_invalid_contracts() {
        let root = fixture();
        let definition = definitions(root.path()).expect("valid definitions");
        assert_eq!(
            definition.case_order,
            ["stock", "dev000", "dev020", "reserve000", "reserve020"]
        );
        assert_eq!(definition.cases["stock"].checkpoints, [1, 4, 8]);
        assert!(definition.reserved.contains("reserve000"));
        let matrix_path = cases_root(root.path()).join("matrix.toml");
        let original = fs::read_to_string(&matrix_path).expect("matrix");
        let invalid = original.replace("checkpoints = [1, 4, 8]", "checkpoints = [1, 4, 4]");
        write(&matrix_path, &invalid);
        assert!(definitions(root.path()).is_err());
        write(
            &matrix_path,
            &original.replace("disk = \"stockdisk\"", "disk = \"missing\""),
        );
        assert!(definitions(root.path()).is_err());
    }

    #[test]
    fn swap_and_holdout_validation_reject_reuse_and_bad_order() {
        let root = fixture();
        let matrix_path = cases_root(root.path()).join("matrix.toml");
        let original = fs::read_to_string(&matrix_path).expect("matrix");
        let with_swap = original.replace(
            "checkpoints = [1, 4, 8]\n",
            "checkpoints = [1, 4, 8]\nswaps = [[4, 0], [8, 2]]\n",
        );
        write(&matrix_path, &with_swap);
        assert!(definitions(root.path()).is_err());
        let holdout_path = cases_root(root.path()).join("holdouts.toml");
        let original_holdouts = fs::read_to_string(&holdout_path).expect("holdouts");
        write(
            &holdout_path,
            &original_holdouts.replace("disk = \"hold020\"", "disk = \"hold000\""),
        );
        assert!(definitions(root.path()).is_err());
    }

    #[test]
    fn request_parser_enforces_engine_options_and_no_partial_holdout() {
        let request = parse_request(&[
            "record".into(),
            "stock".into(),
            "--engine".into(),
            "winuae".into(),
            "--prefix".into(),
            "4".into(),
            "--keep".into(),
        ])
        .expect("valid request");
        assert_eq!(request.engine, "winuae");
        assert_eq!(request.prefix, Some(4));
        assert!(request.keep);
        assert!(parse_request(&["record".into(), "stock".into()]).is_err());
        assert!(
            parse_request(&[
                "record".into(),
                "stock".into(),
                "--engine".into(),
                "bad".into()
            ])
            .is_err()
        );
        assert!(
            parse_request(&[
                "record".into(),
                "stock".into(),
                "--engine".into(),
                "fsuae".into(),
                "--keep".into(),
                "--keep".into()
            ])
            .is_err()
        );
        let reserve = Request {
            case: "reserve020".into(),
            engine: "fsuae".into(),
            prefix: Some(4),
            keep: false,
            qualification: true,
        };
        let root = fixture();
        let defs = definitions(root.path()).expect("definitions");
        assert!(
            validate_request(&defs, &reserve)
                .expect_err("reserved prefix blocked")
                .contains("full --qualification")
        );
        let full = Request {
            prefix: None,
            ..reserve
        };
        assert_eq!(
            validate_request(&defs, &full)
                .expect("qualified reserve")
                .name,
            "reserve020"
        );
        let no_qualification = Request {
            qualification: false,
            ..full
        };
        assert!(validate_request(&defs, &no_qualification).is_err());
    }

    #[test]
    fn event_subset_and_slow_probe_patch_preserve_determinism() {
        let root = tempfile::tempdir().expect("root");
        let input = root.path().join("source.input");
        write(&input, "RUMIGA_INPUT_V1\n2 key\n5 key\n");
        let selected = event_subset(&input, 5, root.path())
            .expect("subset")
            .expect("one event");
        assert_eq!(
            fs::read_to_string(selected).expect("subset contents"),
            "RUMIGA_INPUT_V1\n2 key\n"
        );
        assert!(
            event_subset(&input, 1, root.path())
                .expect("empty subset")
                .is_none()
        );
        assert_eq!(
            patched_slow_probe("p.bogomem.size || p.bogomem.size\n"),
            Ok("p.bogomem.size || p.bogomem.size != 524288\n".to_owned())
        );
        assert!(patched_slow_probe("no guard\n").is_err());
        assert!(patched_slow_probe("|| p.bogomem.size\n|| p.bogomem.size\n").is_err());
    }

    #[test]
    fn media_helper_checks_manifest_digest_and_rom_or_adf_size() {
        let root = fixture();
        let definitions = definitions(root.path()).expect("definitions");
        assert_eq!(expected_size("a500"), 262_144);
        assert_eq!(expected_size("a1200"), 524_288);
        assert_eq!(expected_size("stockdisk"), ADF_BYTES);
        let files = fixture_media(root.path());
        let resolved = case_media_with(&definitions, &definitions.cases["stock"], |defs, id| {
            checked_media_path(defs, id, files.get(id).map(PathBuf::as_path))
        })
        .expect("checked stock media");
        assert_eq!(resolved["a500"], files["a500"]);
        assert_eq!(resolved["stockdisk"], files["stockdisk"]);
        assert_eq!(
            checked_media_path(&definitions, "a500", None).expect_err("missing private file"),
            MediaError::Missing("Set RUMIGA_MEDIA_A500 to a500".to_owned())
        );
        assert!(checked_media_path(&definitions, "not-listed", None).is_err());
        let too_small = root.path().join("private/too-small");
        write(&too_small, "not a ROM");
        let size_error = format!(
            "{:?}",
            checked_media_path(&definitions, "a500", Some(&too_small)).expect_err("bad ROM size")
        );
        assert!(size_error.contains("unexpected size"));
        let wrong_hash = root.path().join("private/wrong-hash");
        let _wrong_hash_digest = write_image(&wrong_hash, 262_144, 0x77);
        let digest_error = format!(
            "{:?}",
            checked_media_path(&definitions, "a500", Some(&wrong_hash)).expect_err("bad ROM hash")
        );
        assert!(digest_error.contains("unexpected SHA-256"));
        assert_eq!(
            discover_with(&definitions, |defs, id| {
                checked_media_path(defs, id, files.get(id).map(PathBuf::as_path))
            })
            .expect("fully available fixture")
            .len(),
            5
        );
        assert!(
            discover_with(&definitions, |defs, id| checked_media_path(defs, id, None))
                .expect("missing media is a skip")
                .iter()
                .all(|line| line.contains(" SKIP Set RUMIGA_MEDIA_"))
        );
        assert!(digest_shape(&"a".repeat(64)));
        assert!(!digest_shape("bad"));
    }

    #[test]
    fn free_space_guard_accepts_small_capture_and_rejects_overflow() {
        let root = tempfile::tempdir().expect("target");
        space(root.path(), 1).expect("one-field headroom");
        assert!(
            space(root.path(), u32::MAX)
                .expect_err("large capture does not fit")
                .contains("Insufficient space")
        );
    }

    #[test]
    fn stock_interface_returns_validated_paths_from_fixture() {
        let root = fixture();
        let files = fixture_media(root.path());
        let (disk, events, checkpoints) = stock_with(root.path(), |defs, id| {
            checked_media_path(defs, id, files.get(id).map(PathBuf::as_path))
        })
        .expect("validated stock paths");
        assert_eq!(disk, files["stockdisk"]);
        assert_eq!(events, cases_root(root.path()).join("inputs/keys.input"));
        assert_eq!(checkpoints, [1, 4, 8]);
    }
}
