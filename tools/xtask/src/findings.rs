//! Offline validation and deterministic rendering of the conformance findings.

use regex::Regex;
use serde_json::Value as JsonValue;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Component, Path};
use std::process::Command;
use toml::Value;

const FOLDER: &str = "tools/conformance/findings";
const INDEX: &str = "FINDINGS.md";
const HELP: &str = "Validate and render the evidence register\n\nUsage: cargo xtask findings [check|render|show ID] [--base COMMIT] [--cpu-tests]";
const ID_PATTERN: &str = r"^[A-Z][A-Z0-9]*-[0-9]{3,}$";

const KINDS: &[&str] = &[
    "implementation-defect",
    "reference-defect",
    "reference-disagreement",
    "hardware-unknown",
    "measurement-defect",
    "missing-behavior",
    "architecture-debt",
];
const STATES: &[&str] = &[
    "open",
    "investigating",
    "blocked",
    "deferred",
    "resolved",
    "verified",
];
const SCOPES: &[(&str, &str)] = &[
    ("current", "Current board"),
    ("exploratory", "Exploratory observations"),
    ("external", "External integrations"),
];
const VERDICTS: &[&str] = &[
    "EXACT",
    "DIFFERENT",
    "UNOBSERVED",
    "SKIP",
    "ERROR",
    "MEASURED",
];
const REQUIRED: &[&str] = &[
    "id",
    "title",
    "scope",
    "priority",
    "kind",
    "status",
    "profile",
    "baseline",
    "probe",
    "evidence",
    "first",
    "decision",
    "close_when",
    "results",
];
const OPTIONAL: &[&str] = &["next", "test", "issues", "related", "resolution"];

#[derive(Debug)]
struct Register {
    catalog: Value,
    records: BTreeMap<String, Value>,
}

#[derive(Debug, Default)]
struct Options {
    action: Option<String>,
    id: Option<String>,
    base: Option<String>,
    cpu_tests: bool,
    help: bool,
}

fn require(condition: bool, message: impl Into<String>) -> Result<(), String> {
    if condition {
        Ok(())
    } else {
        Err(message.into())
    }
}

fn regex_is_match(pattern: &str, value: &str) -> Result<bool, String> {
    Regex::new(pattern)
        .map(|regex| regex.is_match(value))
        .map_err(|error| error.to_string())
}

fn string_value(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn valid_string(value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| !text.is_empty() && text.trim() == text && !text.contains('\n'))
}

fn string_field<'a>(record: &'a Value, key: &str) -> Result<&'a str, String> {
    record
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("invalid {key}"))
}

fn read_toml(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
    toml::from_str(&text).map_err(|error| error.to_string())
}

fn slug_heading(heading: &str) -> Result<String, String> {
    let lowercase = heading.to_lowercase();
    let without_punctuation = Regex::new(r"[^\w -]")
        .map_err(|error| error.to_string())?
        .replace_all(&lowercase, "");
    Ok(without_punctuation.replace(' ', "-"))
}

fn check_link(root: &Path, link: &str, test: bool) -> Result<(), String> {
    require(
        !link.is_empty() && link.trim() == link && !link.contains('\n'),
        format!("invalid link {link:?}"),
    )?;
    if !test && link.starts_with("https://") {
        let authority = link[8..].split(['/', '?', '#']).next().unwrap_or_default();
        let hostname = authority.rsplit('@').next().unwrap_or_default();
        require(
            !hostname.is_empty() && !authority.contains('@'),
            format!("invalid URL {link}"),
        )?;
        return Ok(());
    }
    if test && link.starts_with("m68k:") {
        require(
            regex_is_match(r"^m68k:(?:src|tests)/(?:\w+/)*\w+\.rs#\w+$", link)?,
            format!("invalid CPU test {link}"),
        )?;
        return Ok(());
    }

    let (name, anchor) = link.split_once('#').unwrap_or((link, ""));
    let relative = Path::new(name);
    let parts: Vec<_> = relative.components().collect();
    let has_bad_component = parts.iter().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    });
    let first_is_target = parts.first().is_some_and(|component| {
        matches!(component, Component::Normal(value) if value.to_str() == Some("target"))
    });
    let resolved_root = root.canonicalize().map_err(|error| error.to_string())?;
    let candidate = root.join(relative);
    let resolved_candidate = candidate.canonicalize().ok();
    require(
        !parts.is_empty()
            && !relative.is_absolute()
            && !has_bad_component
            && !first_is_target
            && resolved_candidate
                .as_ref()
                .is_some_and(|path| path.starts_with(&resolved_root) && path.is_file()),
        format!("missing or nonportable path {link}"),
    )?;

    if test {
        let path =
            resolved_candidate.ok_or_else(|| format!("missing or nonportable path {link}"))?;
        let source = fs::read_to_string(path).map_err(|error| error.to_string())?;
        let pattern = format!(
            r"#\[test\]\s*(?:#\[[^\n]+\]\s*)*fn\s+{}\s*\(",
            regex::escape(anchor)
        );
        require(
            relative
                .extension()
                .is_some_and(|extension| extension == "rs")
                && regex_is_match(r"^\w+$", anchor)?
                && regex_is_match(&pattern, &source)?,
            format!("missing Rust test {link}"),
        )?;
    } else if !anchor.is_empty() {
        let path =
            resolved_candidate.ok_or_else(|| format!("missing or nonportable path {link}"))?;
        let contents = fs::read_to_string(path).map_err(|error| error.to_string())?;
        let heading_re = Regex::new(r"(?m)^#+ (.+)$").map_err(|error| error.to_string())?;
        let mut found = false;
        for captures in heading_re.captures_iter(&contents) {
            if slug_heading(&captures[1])? == anchor {
                found = true;
                break;
            }
        }
        require(found, format!("missing heading {link}"))?;
    }
    Ok(())
}

fn as_table<'a>(
    value: &'a Value,
    message: &str,
) -> Result<&'a toml::map::Map<String, Value>, String> {
    value.as_table().ok_or_else(|| message.to_owned())
}

fn check_catalog(root: &Path, catalog: &Value) -> Result<(), String> {
    let sections = as_table(catalog, "invalid catalog sections")?;
    require(
        sections.keys().map(String::as_str).collect::<BTreeSet<_>>()
            == BTreeSet::from(["probes", "references"]),
        "invalid catalog sections",
    )?;
    let references = catalog
        .get("references")
        .and_then(Value::as_table)
        .filter(|table| !table.is_empty())
        .ok_or_else(|| "empty catalog group".to_owned())?;
    let probes = catalog
        .get("probes")
        .and_then(Value::as_table)
        .filter(|table| !table.is_empty())
        .ok_or_else(|| "empty catalog group".to_owned())?;
    for link in references.values() {
        let link = link
            .as_str()
            .ok_or_else(|| format!("invalid link {link:?}"))?;
        check_link(root, link, false)?;
    }
    for (name, spec) in probes {
        let spec = as_table(spec, &format!("invalid probe {name}"))?;
        require(
            spec.keys().map(String::as_str).collect::<BTreeSet<_>>()
                == BTreeSet::from(["command", "guide"]),
            format!("invalid probe {name}"),
        )?;
        let guide = spec
            .get("guide")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("invalid probe {name}"))?;
        let command = spec
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("invalid probe {name}"))?;
        require(
            valid_string(&Value::String(command.to_owned())),
            format!("invalid probe {name}"),
        )?;
        check_link(root, guide, false)?;
        check_probe_command(root, command)?;
    }
    Ok(())
}

fn check_probe_command(root: &Path, command: &str) -> Result<(), String> {
    let words: Vec<_> = command.split_whitespace().collect();
    if !words.starts_with(&["cargo", "xtask", "compare"]) {
        return Ok(());
    }
    let suite = words.get(3).ok_or("missing compare suite")?;
    let registry = fs::read_to_string(root.join("tools/conformance/suites.txt"))
        .map_err(|error| error.to_string())?;
    require(
        registry.lines().any(|supported| supported == *suite),
        format!("unknown compare suite {suite}"),
    )
}

fn validate_keys_and_strings(record: &Value) -> Result<(), String> {
    let fields = as_table(record, "invalid record")?;
    let keys: BTreeSet<_> = fields.keys().map(String::as_str).collect();
    let allowed: BTreeSet<_> = REQUIRED.iter().chain(OPTIONAL).copied().collect();
    let required: BTreeSet<_> = REQUIRED.iter().copied().collect();
    require(
        required.is_subset(&keys) && keys.is_subset(&allowed),
        format!(
            "missing {:?}, unknown {:?}",
            required.difference(&keys).copied().collect::<Vec<_>>(),
            keys.difference(&allowed).copied().collect::<Vec<_>>()
        ),
    )?;
    for (key, value) in fields {
        if !["results", "related", "issues"].contains(&key.as_str()) {
            require(valid_string(value), format!("invalid {key}"))?;
        }
    }
    Ok(())
}

fn validate_results(record: &Value, catalog: &Value) -> Result<(), String> {
    let results = record
        .get("results")
        .and_then(Value::as_table)
        .filter(|results| !results.is_empty())
        .ok_or_else(|| "missing results".to_owned())?;
    let references = catalog
        .get("references")
        .and_then(Value::as_table)
        .ok_or_else(|| "invalid catalog sections".to_owned())?;
    for (reference, observation) in results {
        require(
            references.contains_key(reference),
            format!("unknown reference {reference}"),
        )?;
        let observation = observation
            .as_str()
            .ok_or_else(|| format!("invalid observation for {reference}"))?;
        let (verdict, detail) = observation.split_once(' ').unwrap_or((observation, ""));
        require(
            valid_string(&Value::String(observation.to_owned()))
                && VERDICTS.contains(&verdict)
                && !detail.is_empty()
                && detail.trim() == detail,
            format!("invalid observation for {reference}"),
        )?;
    }
    Ok(())
}

fn validate_issue_links_and_relations(record: &Value) -> Result<(), String> {
    for key in ["issues", "related"] {
        if let Some(value) = record.get(key) {
            let items = value
                .as_array()
                .filter(|items| !items.is_empty())
                .ok_or_else(|| format!("invalid {key}"))?;
            let mut unique = BTreeSet::new();
            for item in items {
                require(valid_string(item), format!("invalid {key}"))?;
                let item = item.as_str().ok_or_else(|| format!("invalid {key}"))?;
                require(unique.insert(item), format!("invalid {key}"))?;
            }
        }
    }
    if let Some(issues) = record.get("issues") {
        for issue in issues.as_array().into_iter().flatten() {
            let issue = issue.as_str().unwrap_or_default();
            require(
                regex_is_match(
                    r"^https://github\.com/[\w.-]+/[\w.-]+/(issues|pull)/[1-9]\d*$",
                    issue,
                )?,
                format!("invalid issue link {issue}"),
            )?;
        }
    }
    Ok(())
}

fn validate_closure(record: &Value, kind: &str, status: &str) -> Result<(), String> {
    if status != "verified" {
        require(record.get("next").is_some(), "missing next investigation")?;
    }
    if ["resolved", "verified"].contains(&status) {
        require(record.get("resolution").is_some(), "missing resolution")?;
        if kind == "implementation-defect" {
            require(
                record.get("test").is_some(),
                "a fixed implementation defect needs a regression test",
            )?;
        }
    }
    if status == "verified" {
        require(
            record.get("next").is_none(),
            "verified findings cannot have pending steps",
        )?;
    }
    Ok(())
}

fn validate(root: &Path, record: &Value, catalog: &Value) -> Result<(), String> {
    validate_keys_and_strings(record)?;
    let id = string_field(record, "id")?;
    require(regex_is_match(ID_PATTERN, id)?, "invalid ID")?;
    require(
        regex_is_match(r"^[0-9a-f]{40}$", string_field(record, "baseline")?)?,
        "expected full baseline SHA",
    )?;
    let kind = string_field(record, "kind")?;
    let status = string_field(record, "status")?;
    require(
        KINDS.contains(&kind) && STATES.contains(&status),
        "invalid kind or status",
    )?;
    let scope = string_field(record, "scope")?;
    require(
        SCOPES.iter().any(|(value, _)| *value == scope)
            && ["P0", "P1", "P2", "P3"].contains(&string_field(record, "priority")?),
        "invalid scope or priority",
    )?;
    let probe = string_field(record, "probe")?;
    require(
        catalog
            .get("probes")
            .and_then(Value::as_table)
            .is_some_and(|probes| probes.contains_key(probe)),
        "unknown probe",
    )?;
    validate_results(record, catalog)?;
    validate_issue_links_and_relations(record)?;
    check_link(root, string_field(record, "evidence")?, false)?;
    if let Some(test) = record.get("test") {
        let test = test.as_str().ok_or_else(|| "invalid test".to_owned())?;
        check_link(root, test, true)?;
    }
    validate_closure(record, kind, status)
}

fn load(root: &Path) -> Result<Register, String> {
    let folder = root.join(FOLDER);
    let catalog = read_toml(&folder.join("catalog.toml"))?;
    check_catalog(root, &catalog)?;
    let mut paths = fs::read_dir(&folder)
        .map_err(|error| error.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "toml")
        })
        .filter(|path| path.file_name().is_none_or(|name| name != "catalog.toml"))
        .collect::<Vec<_>>();
    paths.sort();
    let mut records = BTreeMap::new();
    for path in paths {
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let loaded = read_toml(&path).and_then(|row| {
            validate(root, &row, &catalog)?;
            let key = string_field(&row, "id")?.to_owned();
            require(!records.contains_key(&key), format!("duplicate {key}"))?;
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default();
            require(stem == key, "filename must match ID")?;
            Ok((key, row))
        });
        let (key, row) = loaded.map_err(|error| format!("{filename}: {error}"))?;
        records.insert(key, row);
    }
    require(!records.is_empty(), "empty register")?;
    for (key, row) in &records {
        if let Some(related) = row.get("related").and_then(Value::as_array) {
            for other in related {
                let other = other.as_str().unwrap_or_default();
                require(
                    other != key && records.contains_key(other),
                    format!("{key}: invalid related ID {other}"),
                )?;
            }
        }
    }
    Ok(Register { catalog, records })
}

fn command_output(command: &mut Command) -> Result<Vec<u8>, String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr)
            .trim_end()
            .to_owned())
    }
}

fn check_history(root: &Path, records: &BTreeMap<String, Value>, base: &str) -> Result<(), String> {
    require(
        regex_is_match(r"^[0-9a-f]{40}$", base)?,
        "expected a full base commit",
    )?;
    let old = command_output(Command::new("git").current_dir(root).args([
        "ls-tree",
        "-r",
        "--name-only",
        base,
        "--",
        FOLDER,
    ]))?;
    let old = String::from_utf8(old).map_err(|error| error.to_string())?;
    let missing: BTreeSet<_> = old
        .lines()
        .filter_map(|line| Path::new(line).file_stem()?.to_str())
        .filter(|stem| regex_is_match(ID_PATTERN, stem).unwrap_or(false))
        .filter(|stem| !records.contains_key(*stem))
        .collect();
    require(
        missing.is_empty(),
        format!("findings removed since base: {missing:?}"),
    )
}

fn check_cpu_tests(root: &Path, records: &BTreeMap<String, Value>) -> Result<(), String> {
    let metadata = command_output(Command::new("cargo").current_dir(root).args([
        "metadata",
        "--locked",
        "--offline",
        "--format-version",
        "1",
    ]))?;
    let metadata: JsonValue =
        serde_json::from_slice(&metadata).map_err(|error| error.to_string())?;
    let packages: Vec<_> = metadata
        .get("packages")
        .and_then(JsonValue::as_array)
        .into_iter()
        .flatten()
        .filter(|package| package.get("name").and_then(JsonValue::as_str) == Some("m68k"))
        .collect();
    require(packages.len() == 1, "expected one locked m68k dependency")?;
    let manifest = packages[0]
        .get("manifest_path")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| "expected one locked m68k dependency".to_owned())?;
    let cpu_root = Path::new(manifest)
        .canonicalize()
        .map_err(|error| error.to_string())?
        .parent()
        .ok_or_else(|| "expected one locked m68k dependency".to_owned())?
        .to_path_buf();
    for row in records.values() {
        let Some(test) = row.get("test").and_then(Value::as_str) else {
            continue;
        };
        if let Some(link) = test.strip_prefix("m68k:") {
            check_link(&cpu_root, link, true)?;
        }
    }
    Ok(())
}

fn ordered(records: &BTreeMap<String, Value>) -> Vec<&Value> {
    let mut rows: Vec<_> = records.values().collect();
    rows.sort_by(|left, right| {
        let left_priority = string_value(left.get("priority")).unwrap_or_default();
        let right_priority = string_value(right.get("priority")).unwrap_or_default();
        let left_id = string_value(left.get("id")).unwrap_or_default();
        let right_id = string_value(right.get("id")).unwrap_or_default();
        (left_priority, left_id).cmp(&(right_priority, right_id))
    });
    rows
}

fn render(records: &BTreeMap<String, Value>) -> Result<String, String> {
    let mut lines = vec![
        "# Rumiga findings".to_owned(),
        String::new(),
        "Generated by `cargo xtask findings render`. Select an ID for the record or a title for the evidence.".to_owned(),
        String::new(),
        format!("[Workflow and schema]({FOLDER}/README.md) · [Sources and reproductions]({FOLDER}/catalog.toml)"),
        String::new(),
        "Verified items are retained below. Reference disagreements remain visible even after a fix.".to_owned(),
        "An exploratory or external observation needs reproduction on the current board.".to_owned(),
        String::new(),
    ];
    let rows = ordered(records);
    let mut groups: Vec<(String, Vec<&Value>)> = SCOPES
        .iter()
        .map(|(scope, title)| {
            (
                (*title).to_owned(),
                rows.iter()
                    .copied()
                    .filter(|row| {
                        string_value(row.get("scope")) == Some(scope)
                            && string_value(row.get("status")) != Some("verified")
                    })
                    .collect(),
            )
        })
        .collect();
    groups.push((
        "Verified".to_owned(),
        rows.iter()
            .copied()
            .filter(|row| string_value(row.get("status")) == Some("verified"))
            .collect(),
    ));
    for (label, group) in groups {
        if group.is_empty() {
            continue;
        }
        let verified = label == "Verified";
        let column = if verified { "Scope" } else { "Status" };
        lines.extend([
            format!("## {label} ({})", group.len()),
            String::new(),
            format!("| ID | Priority | {column} | Finding | Classification | Upstream |"),
            "| --- | --- | --- | --- | --- | --- |".to_owned(),
        ]);
        for row in group {
            let id = string_field(row, "id")?;
            let priority = string_field(row, "priority")?;
            let scope = string_field(row, "scope")?;
            let status = string_field(row, "status")?;
            let value = if verified {
                SCOPES
                    .iter()
                    .find(|(key, _)| *key == scope)
                    .map(|(_, label)| *label)
                    .unwrap_or_default()
            } else {
                status
            };
            let title = string_field(row, "title")?.replace('|', r"\|");
            let kind = string_field(row, "kind")?;
            let evidence = string_field(row, "evidence")?;
            let issues = row
                .get("issues")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|url| {
                    let parts: Vec<_> = url.split('/').collect();
                    let repo = parts.get(4).copied().unwrap_or_default();
                    let number = parts.last().copied().unwrap_or_default();
                    format!("[{repo}#{number}]({url})")
                })
                .collect::<Vec<_>>()
                .join(" ");
            lines.push(format!(
                "| [{id}]({FOLDER}/{id}.toml) | {priority} | {value} | [{title}]({evidence}) | {kind} | {issues} |"
            ));
        }
        lines.push(String::new());
    }
    Ok(lines.join("\n"))
}

fn check_pr(body: &str, records: &BTreeMap<String, Value>) -> Result<(), String> {
    let declarations: Vec<Vec<String>> = body
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed
                .strip_prefix("Findings:")
                .map(|declaration| declaration.replace(',', " "))
        })
        .map(|declaration| declaration.split_whitespace().map(str::to_owned).collect())
        .collect();
    require(declarations.len() <= 1, "use one Findings: line")?;
    let mut ids = Vec::new();
    if let Some(declaration) = declarations.first()
        && declaration.as_slice() != ["none"]
    {
        ids.clone_from(declaration);
        let unique: BTreeSet<_> = ids.iter().collect();
        require(
            !ids.is_empty()
                && ids.len() == unique.len()
                && ids.iter().all(|id| records.contains_key(id)),
            "unknown, missing or duplicate finding ID",
        )?;
    }
    require(
        !regex_is_match(r"\b(DIFFERENT|UNOBSERVED)\b", body)? || !ids.is_empty(),
        "declare Findings: <ID> for reported differences or missing measurements",
    )
}

fn check_index(root: &Path, records: &BTreeMap<String, Value>) -> Result<(), String> {
    let existing = fs::read_to_string(root.join(INDEX)).map_err(|error| error.to_string())?;
    require(
        existing == render(records)?,
        "stale FINDINGS.md, run the render command",
    )
}

fn result_order(source: &str) -> Vec<String> {
    let mut in_results = false;
    let mut keys = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_results = trimmed == "[results]";
            continue;
        }
        if !in_results || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=') {
            keys.push(key.trim().trim_matches('"').to_owned());
        }
    }
    keys
}

fn show_text(root: &Path, register: &Register, id: &str) -> Result<String, String> {
    let record = register
        .records
        .get(id)
        .ok_or_else(|| "supply an existing finding ID".to_owned())?;
    let path = root.join(FOLDER).join(format!("{id}.toml"));
    let source = fs::read_to_string(path).map_err(|error| error.to_string())?;
    let probe = string_field(record, "probe")?;
    let spec = register
        .catalog
        .get("probes")
        .and_then(Value::as_table)
        .and_then(|probes| probes.get(probe))
        .ok_or_else(|| format!("unknown probe {probe}"))?;
    let mut output = source;
    output.push('\n');
    output.push_str("Guide ");
    output.push_str(string_field(spec, "guide")?);
    output.push('\n');
    output.push_str("Reproduce ");
    output.push_str(string_field(spec, "command")?);
    output.push('\n');
    if let Some(results) = record.get("results").and_then(Value::as_table) {
        for reference in result_order(&output) {
            if results.contains_key(&reference)
                && let Some(link) = register
                    .catalog
                    .get("references")
                    .and_then(Value::as_table)
                    .and_then(|references| references.get(&reference))
                    .and_then(Value::as_str)
            {
                output.push_str(&reference);
                output.push(' ');
                output.push_str(link);
                output.push('\n');
            }
        }
    }
    Ok(output)
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut positionals = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--help" | "-h" => options.help = true,
            "--cpu-tests" => options.cpu_tests = true,
            "--base" => {
                index += 1;
                let base = args
                    .get(index)
                    .ok_or_else(|| "argument --base: expected one argument".to_owned())?;
                options.base = Some(base.clone());
            }
            value if value.starts_with("--base=") => {
                options.base = Some(value[7..].to_owned());
            }
            value if value.starts_with('-') => {
                return Err(format!("unrecognized arguments: {value}"));
            }
            value => positionals.push(value.to_owned()),
        }
        index += 1;
    }
    if options.help {
        return Ok(options);
    }
    require(positionals.len() <= 2, "unrecognized extra arguments")?;
    if let Some(action) = positionals.first() {
        require(
            ["check", "render", "show"].contains(&action.as_str()),
            format!("invalid choice: '{action}' (choose from 'check', 'render', 'show')"),
        )?;
        options.action = Some(action.clone());
    }
    options.id = positionals.get(1).cloned();
    Ok(options)
}

pub fn run(args: &[String]) -> Result<(), String> {
    let options = parse_options(args)?;
    if options.help {
        println!("{HELP}");
        return Ok(());
    }
    let root = env::current_dir().map_err(|error| error.to_string())?;
    run_at(&root, &options)
}

fn run_at(root: &Path, options: &Options) -> Result<(), String> {
    let register = load(root)?;
    let action = options.action.as_deref().unwrap_or("check");
    if action == "show" {
        let id = options
            .id
            .as_deref()
            .filter(|id| register.records.contains_key(*id))
            .ok_or_else(|| "supply an existing finding ID".to_owned())?;
        print!("{}", show_text(root, &register, id)?);
        return Ok(());
    }
    require(options.id.is_none(), "unexpected finding ID")?;
    if let Some(base) = &options.base {
        check_history(root, &register.records, base)?;
    }
    if options.cpu_tests {
        check_cpu_tests(root, &register.records)?;
    }
    let body = env::var("PR_BODY").unwrap_or_default();
    check_pr(&body, &register.records)?;
    if action == "render" {
        fs::write(root.join(INDEX), render(&register.records)?)
            .map_err(|error| error.to_string())?;
    } else {
        require(action == "check", "invalid action")?;
        check_index(root, &register.records)?;
    }
    println!("Checked {} findings", register.records.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use tempfile::TempDir;

    fn fixture() -> (TempDir, Value, Value) {
        let temp = tempfile::tempdir().expect("temporary root");
        let root = temp.path();
        let folder = root.join(FOLDER);
        fs::create_dir_all(&folder).expect("findings folder");
        fs::write(
            folder.join("catalog.toml"),
            "[references]\nboard = \"case.md\"\n[probes.edge]\nguide = \"case.md#first-edge\"\ncommand = \"cargo test --locked\"\n",
        )
        .expect("catalog");
        fs::write(root.join("tools/conformance/suites.txt"), "edge\n").expect("suite registry");
        fs::write(root.join("case.md"), "## First edge\n").expect("case");
        fs::write(
            root.join("test.rs"),
            "#[test]\n#[allow(dead_code)]\nfn at_edge() {}\nfn helper() {}\n",
        )
        .expect("test source");
        let catalog = read_toml(&folder.join("catalog.toml")).expect("parse catalog");
        let record: Value = toml::from_str(
            r#"
id = "CIA-001"
title = "Read | sample"
priority = "P1"
kind = "implementation-defect"
status = "open"
scope = "current"
baseline = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
profile = "A500"
probe = "edge"
evidence = "case.md#first-edge"
first = "IRQ before read"
decision = "Check phase"
next = "Sample either side"
close_when = "Read within one CCK"
[results]
board = "DIFFERENT one tick"
"#,
        )
        .expect("parse record");
        fs::write(
            folder.join("CIA-001.toml"),
            toml::to_string(&record).expect("serialize record"),
        )
        .expect("record");
        (temp, catalog, record)
    }

    fn table_insert(record: &mut Value, key: &str, value: Value) {
        record
            .as_table_mut()
            .expect("record table")
            .insert(key.to_owned(), value);
    }

    fn strings(values: &[&str]) -> Value {
        Value::Array(
            values
                .iter()
                .map(|value| Value::String((*value).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn record_validates_and_rejects_all_invalid_field_families() {
        let (temp, catalog, record) = fixture();
        validate(temp.path(), &record, &catalog).expect("valid record");
        let invalid = [
            ("id", Value::String("CIA-1".to_owned())),
            ("priority", Value::String("high".to_owned())),
            ("baseline", Value::String("main".to_owned())),
            ("status", Value::String("fixed".to_owned())),
            ("kind", Value::String("timing".to_owned())),
            ("scope", Value::String("private".to_owned())),
            ("probe", Value::String("missing".to_owned())),
            ("next", Value::String(String::new())),
            ("evidence", Value::String("#empty".to_owned())),
            ("evidence", Value::String("case.md#wrong".to_owned())),
            ("evidence", Value::String("../case.md".to_owned())),
            ("evidence", Value::String("/etc/passwd".to_owned())),
            ("test", Value::String("test.rs#helper".to_owned())),
            ("test", Value::String("m68k:../test.rs#at_edge".to_owned())),
            ("issues", strings(&["http://example.org"])),
            ("related", strings(&[])),
            ("waiver", Value::Boolean(true)),
        ];
        for (key, value) in invalid {
            let mut changed = record.clone();
            table_insert(&mut changed, key, value);
            assert!(validate(temp.path(), &changed, &catalog).is_err(), "{key}");
        }
        let mut changed = record.clone();
        table_insert(&mut changed, "results", Value::Table(toml::map::Map::new()));
        assert!(validate(temp.path(), &changed, &catalog).is_err());
        let mut changed = record.clone();
        let mut results = toml::map::Map::new();
        results.insert("unknown".to_owned(), Value::String("EXACT test".to_owned()));
        table_insert(&mut changed, "results", Value::Table(results));
        assert!(validate(temp.path(), &changed, &catalog).is_err());
        for observation in ["PASS test", "MEASURED", "EXACT  test"] {
            let mut changed = record.clone();
            let mut results = toml::map::Map::new();
            results.insert("board".to_owned(), Value::String(observation.to_owned()));
            table_insert(&mut changed, "results", Value::Table(results));
            assert!(
                validate(temp.path(), &changed, &catalog).is_err(),
                "{observation}"
            );
        }
        let mut changed = record;
        changed.as_table_mut().expect("table").remove("next");
        assert!(
            validate(temp.path(), &changed, &catalog)
                .expect_err("next is required")
                .contains("missing next")
        );
    }

    #[test]
    fn closure_and_verified_rules_have_positive_and_negative_controls() {
        let (temp, catalog, record) = fixture();
        let mut resolved = record;
        table_insert(
            &mut resolved,
            "status",
            Value::String("resolved".to_owned()),
        );
        table_insert(
            &mut resolved,
            "resolution",
            Value::String("Hold IRQ".to_owned()),
        );
        assert!(
            validate(temp.path(), &resolved, &catalog)
                .expect_err("regression missing")
                .contains("regression")
        );
        table_insert(
            &mut resolved,
            "test",
            Value::String("test.rs#at_edge".to_owned()),
        );
        validate(temp.path(), &resolved, &catalog).expect("resolved with regression");
        let mut verified = resolved.clone();
        table_insert(
            &mut verified,
            "status",
            Value::String("verified".to_owned()),
        );
        assert!(
            validate(temp.path(), &verified, &catalog)
                .expect_err("verified still needs next removed")
                .contains("pending")
        );
        verified.as_table_mut().expect("table").remove("next");
        validate(temp.path(), &verified, &catalog).expect("verified closure");
        let rendered = render(&BTreeMap::from([("CIA-001".to_owned(), verified.clone())]))
            .expect("render verified");
        assert!(rendered.contains("## Verified (1)"));
        verified.as_table_mut().expect("table").remove("resolution");
        assert!(
            validate(temp.path(), &verified, &catalog)
                .expect_err("resolution missing")
                .contains("resolution")
        );
        table_insert(
            &mut verified,
            "resolution",
            Value::String("Done".to_owned()),
        );
        table_insert(
            &mut verified,
            "kind",
            Value::String("hardware-unknown".to_owned()),
        );
        validate(temp.path(), &verified, &catalog)
            .expect("non-defect verified without regression link");
    }

    #[test]
    fn link_validation_checks_cpu_tests_urls_headings_and_safe_paths() {
        let (temp, _, _) = fixture();
        check_link(temp.path(), "https://example.test/a", false).expect("https URL");
        assert!(check_link(temp.path(), "https://user@example.test/a", false).is_err());
        check_link(temp.path(), "test.rs#", false).expect("existing link without anchor");
        check_link(temp.path(), "test.rs#at_edge", true).expect("rust test");
        check_link(temp.path(), "m68k:tests/cpu.rs#step", true).expect("CPU path form");
        for bad in ["m68k:src/cpu.rs", "m68k:../cpu.rs#step"] {
            assert!(check_link(temp.path(), bad, true).is_err());
        }
        assert!(check_link(temp.path(), "target/cache.md", false).is_err());
        assert!(check_link(temp.path(), "case.md#missing", false).is_err());
        assert!(check_link(temp.path(), "case.md\n", false).is_err());
        assert_eq!(slug_heading("First edge!"), Ok("first-edge".to_owned()));
    }

    #[test]
    fn catalog_and_load_reject_malformed_metadata_and_identity_errors() {
        let (temp, catalog, record) = fixture();
        let root = temp.path();
        check_catalog(root, &catalog).expect("valid catalog");
        check_probe_command(root, "cargo xtask compare edge --fields 1")
            .expect("registered compare suite");
        assert!(check_probe_command(root, "cargo xtask compare unknown").is_err());
        for text in [
            "[references]\nboard = \"case.md\"\n[probes.edge]\nguide = \"case.md\"\ncommand = \"cargo test\"\nextra = \"x\"\n",
            "[references]\nboard = \"../escape\"\n[probes.edge]\nguide = \"case.md\"\ncommand = \"cargo test\"\n",
            "[references]\nboard = \"case.md\"\n[probes.edge]\nguide = \"case.md\"\ncommand = \"cargo xtask compare missing\"\n",
        ] {
            let changed: Value = toml::from_str(text).expect("parse catalog case");
            assert!(check_catalog(root, &changed).is_err());
        }
        let mut missing = record.clone();
        missing.as_table_mut().expect("table").remove("decision");
        assert!(validate(root, &missing, &catalog).is_err());
        fs::write(
            root.join(FOLDER).join("CIA-001.toml"),
            toml::to_string(&record).expect("serialize"),
        )
        .expect("restore");
        load(root).expect("load fixture");
        fs::write(
            root.join(FOLDER).join("CIA-002.toml"),
            fs::read(root.join(FOLDER).join("CIA-001.toml")).expect("read"),
        )
        .expect("duplicate record");
        assert!(load(root).expect_err("duplicate ID").contains("duplicate"));
        fs::remove_file(root.join(FOLDER).join("CIA-001.toml")).expect("remove first");
        assert!(load(root).expect_err("wrong filename").contains("filename"));
    }

    #[test]
    fn related_ids_and_pr_declarations_are_checked() {
        let (temp, catalog, record) = fixture();
        let root = temp.path();
        let records = BTreeMap::from([("CIA-001".to_owned(), record.clone())]);
        for body in ["Docs", "Findings: none", "DIFFERENT\nFindings: CIA-001"] {
            check_pr(body, &records).expect("valid declaration");
        }
        for body in [
            "Findings:",
            "Findings: CIA-002",
            "UNOBSERVED",
            "DIFFERENT\nFindings:none",
            "Findings: CIA-001, CIA-001",
            "Findings: none\nFindings: CIA-001",
        ] {
            assert!(check_pr(body, &records).is_err(), "{body}");
        }
        let folder = temp.path().join(FOLDER);
        let source = fs::read_to_string(folder.join("CIA-001.toml")).expect("source");
        for other in ["CIA-001", "CIA-099"] {
            let prefixed = format!("related = [\"{other}\"]\n{source}");
            fs::write(folder.join("CIA-001.toml"), prefixed).expect("related record");
            assert!(
                load(root)
                    .expect_err("bad related finding")
                    .contains("related")
            );
        }
        let mut linked = record;
        table_insert(
            &mut linked,
            "issues",
            strings(&["https://github.com/acme/rumiga/issues/2"]),
        );
        let rendered =
            render(&BTreeMap::from([("CIA-001".to_owned(), linked)])).expect("render issue");
        assert!(rendered.contains("[rumiga#2](https://github.com/acme/rumiga/issues/2)"));
        let _ = catalog;
    }

    #[test]
    fn history_and_cpu_test_checks_fail_closed() {
        let records = BTreeMap::new();
        let (temp, _, _) = fixture();
        let root = temp.path();
        assert!(
            check_history(root, &records, "HEAD")
                .expect_err("short base")
                .contains("full base")
        );
        let repo = tempfile::tempdir().expect("repo");
        Command::new("git")
            .current_dir(repo.path())
            .args(["init", "-q"])
            .status()
            .expect("git init");
        Command::new("git")
            .current_dir(repo.path())
            .args(["config", "user.email", "test@example.test"])
            .status()
            .expect("git config");
        Command::new("git")
            .current_dir(repo.path())
            .args(["config", "user.name", "Test"])
            .status()
            .expect("git config");
        fs::create_dir_all(repo.path().join(FOLDER)).expect("findings folder");
        fs::write(repo.path().join(FOLDER).join("CIA-001.toml"), "x = 1\n").expect("old finding");
        Command::new("git")
            .current_dir(repo.path())
            .args(["add", "."])
            .status()
            .expect("git add");
        Command::new("git")
            .current_dir(repo.path())
            .args(["commit", "-qm", "fixture"])
            .status()
            .expect("git commit");
        let base = String::from_utf8(
            command_output(
                Command::new("git")
                    .current_dir(repo.path())
                    .args(["rev-parse", "HEAD"]),
            )
            .expect("hash"),
        )
        .expect("UTF-8");
        assert!(
            check_history(repo.path(), &records, base.trim())
                .expect_err("removed historical ID")
                .contains("CIA-001")
        );
        assert!(check_cpu_tests(root, &records).is_err());
        let mut cpu_record = BTreeMap::new();
        let (_, catalog, mut row) = fixture();
        table_insert(
            &mut row,
            "test",
            Value::String("m68k:tests/nope.rs#missing".to_owned()),
        );
        cpu_record.insert("CIA-001".to_owned(), row);
        let _ = catalog;
        assert!(check_cpu_tests(root, &cpu_record).is_err());
    }

    #[test]
    fn render_index_and_cli_paths_keep_stable_output() {
        let (temp, _, _) = fixture();
        let root = temp.path();
        let register = load(root).expect("register");
        let expected = render(&register.records).expect("render");
        fs::write(root.join(INDEX), &expected).expect("write index");
        check_index(root, &register.records).expect("fresh index");
        assert!(expected.contains(r"Read \| sample"));
        let mut changed = register.records;
        table_insert(
            changed.get_mut("CIA-001").expect("record"),
            "priority",
            Value::String("P2".to_owned()),
        );
        assert!(
            check_index(root, &changed)
                .expect_err("stale")
                .contains("stale")
        );
        let default = Options::default();
        run_at(root, &default).expect("check CLI");
        run_at(
            root,
            &Options {
                action: Some("render".to_owned()),
                ..Options::default()
            },
        )
        .expect("render CLI");
        assert!(parse_options(&["show".to_owned(), "CIA-001".to_owned()]).is_ok());
        assert!(parse_options(&["nope".to_owned()]).is_err());
        assert!(parse_options(&["check".to_owned(), "--base".to_owned()]).is_err());
        assert!(parse_options(&["--other".to_owned()]).is_err());
        assert!(parse_options(&["--help".to_owned()]).expect("help").help);
        let bad_show = Options {
            action: Some("show".to_owned()),
            ..Options::default()
        };
        assert!(run_at(root, &bad_show).is_err());
    }

    #[test]
    fn show_prints_record_guide_command_and_references() {
        let (temp, _, _) = fixture();
        let register = load(temp.path()).expect("register");
        let record = register.records.get("CIA-001").expect("finding");
        assert_eq!(string_field(record, "probe"), Ok("edge"));
        let output = show_text(temp.path(), &register, "CIA-001").expect("show output");
        assert!(output.contains("id = \"CIA-001\""));
        assert!(output.contains("\n\nGuide case.md#first-edge\n"));
        assert!(output.contains("Reproduce cargo test --locked\nboard case.md\n"));
        assert_eq!(
            result_order("[results]\nzeta = \"EXACT one\"\nalpha = \"EXACT two\"\n"),
            ["zeta", "alpha"]
        );
        let mut file = tempfile::NamedTempFile::new().expect("capture file");
        writeln!(file, "capture exercised").expect("write");
        assert!(file.path().exists());
        assert_eq!(
            string_value(Some(&Value::String("plain".to_owned()))),
            Some("plain")
        );
    }
}
