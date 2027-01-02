//! Ordered cold boot traces, with STOP polls observed only on `WinUAE`.
mod blocks;
use serde_json::{Value, json};
use std::fs::File;
use std::io::{BufRead, BufReader, Lines};

use super::CpuRow;

pub fn evaluate(op: &str, data: &Value) -> Result<Value, String> {
    match op {
        "boot.compare" => compare_inline(data),
        "boot.compare_file" => {
            let trace = super::file(&data["trace_path"])?;
            let candidate = super::file(&data["candidate_path"])?;
            compare_file(
                trace,
                candidate,
                super::number(data, "limit")?,
                super::text(data, "label")?,
                optional_edges(data.get("edges"))?,
            )
        }
        "boot.transitions" => transitions(data.get("lines").ok_or("Missing lines")?),
        "boot.expand" => expand(data),
        "boot.blocks_compare" => blocks::compare_blocks(data),
        "boot.reads" => blocks::read_blocks(data),
        "boot.first_words" => blocks::first_words(data),
        "boot.first_read" => blocks::first_read(data),
        "boot.compare_read" => blocks::compare_read(data),
        "boot.compare_first_block" => blocks::compare_first_block(data),
        "boot.check_pins" => check_pins(data),
        "boot.verify_dispatches" => verify_dispatches(data),
        _ => Err(format!("Unknown boot operation {op}")),
    }
}

fn optional_edges(value: Option<&Value>) -> Result<Option<Vec<u64>>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let values = value.as_array().ok_or("Invalid STOP transitions")?;
    values
        .iter()
        .map(|edge| {
            edge.as_u64()
                .ok_or_else(|| "Invalid STOP transition".into())
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

#[derive(Clone, Copy)]
struct Marker {
    field: u32,
    recorded: u32,
}

enum TraceRow {
    Dispatch(CpuRow),
    Marker(Marker),
}

fn inline_rows(value: &Value) -> Result<Vec<TraceRow>, String> {
    let values = value.as_array().ok_or("Missing rows")?;
    values
        .iter()
        .map(|value| {
            let values = value.as_array().ok_or("Malformed CPU row")?;
            if values.len() == 2 {
                let field = values[0]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("Malformed field marker")?;
                let recorded = values[1]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("Malformed field marker")?;
                if field == 0 {
                    return Err("Malformed field marker".into());
                }
                return Ok(TraceRow::Marker(Marker { field, recorded }));
            }
            if values.len() != 29 {
                return Err("Malformed CPU row".into());
            }
            let row = values
                .iter()
                .map(|word| {
                    word.as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| "Malformed CPU row".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            let row: CpuRow = row.try_into().map_err(|_| "Malformed CPU row".to_owned())?;
            if row[0] != 0 {
                Ok(TraceRow::Marker(Marker {
                    field: row[0],
                    recorded: row[1],
                }))
            } else {
                Ok(TraceRow::Dispatch(row))
            }
        })
        .collect()
}

enum RowSource {
    Inline(std::vec::IntoIter<TraceRow>),
    File(Box<dyn Iterator<Item = Result<CpuRow, String>>>),
}

impl RowSource {
    fn inline(rows: Vec<TraceRow>) -> Self {
        Self::Inline(rows.into_iter())
    }

    fn file(path: &str) -> Result<Self, String> {
        let rows = super::rows(path)?;
        Ok(Self::File(Box::new(rows)))
    }

    fn next_row(&mut self) -> Result<Option<TraceRow>, String> {
        match self {
            Self::Inline(rows) => Ok(rows.next()),
            Self::File(rows) => rows.next().transpose().map(|row| {
                row.map(|row| {
                    if row[0] != 0 {
                        TraceRow::Marker(Marker {
                            field: row[0],
                            recorded: row[1],
                        })
                    } else {
                        TraceRow::Dispatch(row)
                    }
                })
            }),
        }
    }
}

enum TextSource {
    Inline(std::vec::IntoIter<String>),
    File(Lines<BufReader<File>>),
}

impl TextSource {
    fn from_value(value: &Value) -> Result<Self, String> {
        if let Some(values) = value.as_array() {
            let lines = values
                .iter()
                .map(|line| {
                    line.as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "Malformed text line".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(Self::Inline(lines.into_iter()));
        }
        let path = super::file(value)?;
        let file = File::open(path).map_err(|error| format!("{path}: {error}"))?;
        Ok(Self::File(
            BufReader::with_capacity(64 * 1024, file).lines(),
        ))
    }

    fn next_line(&mut self) -> Result<Option<String>, String> {
        match self {
            Self::Inline(lines) => Ok(lines.next()),
            Self::File(lines) => lines.next().transpose().map_err(|error| error.to_string()),
        }
    }
}

struct PollRun {
    tick: u64,
    remaining: u64,
    registers: String,
}

struct CandidateLines {
    source: TextSource,
    include_polls: bool,
    pending: Option<PollRun>,
}

impl CandidateLines {
    const fn new(source: TextSource, include_polls: bool) -> Self {
        Self {
            source,
            include_polls,
            pending: None,
        }
    }

    fn next_line(&mut self) -> Result<Option<String>, String> {
        loop {
            if let Some(mut pending) = self.pending.take() {
                let line = format!("{} poll {}", pending.tick, pending.registers);
                pending.remaining -= 1;
                if pending.remaining > 0 {
                    pending.tick = pending
                        .tick
                        .checked_add(16)
                        .ok_or_else(|| "Malformed STOP run".to_owned())?;
                    self.pending = Some(pending);
                }
                return Ok(Some(line));
            }
            let Some(line) = self.source.next_line()? else {
                return Ok(None);
            };
            if !line.contains(" poll ") {
                return Ok(Some(line.trim().to_owned()));
            }
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() != 10 || fields[1] != "poll" {
                return Err("Malformed STOP run".into());
            }
            let tick = fields[0]
                .parse::<u64>()
                .map_err(|_| "Malformed STOP run".to_owned())?;
            let count = fields[2]
                .parse::<u64>()
                .map_err(|_| "Malformed STOP run".to_owned())?;
            if count == 0 {
                return Err("Malformed STOP run".into());
            }
            if self.include_polls {
                self.pending = Some(PollRun {
                    tick,
                    remaining: count,
                    registers: fields[3..].join(" "),
                });
            }
        }
    }
}

fn compare_inline(data: &Value) -> Result<Value, String> {
    let rows = inline_rows(data.get("rows").ok_or("Missing rows")?)?;
    let candidate = TextSource::from_value(data.get("candidate").ok_or("Missing candidate")?)?;
    compare_rows(
        RowSource::inline(rows),
        CandidateLines::new(candidate, data.get("edges").is_some_and(|v| !v.is_null())),
        super::number(data, "limit")?,
        super::text(data, "label")?,
        optional_edges(data.get("edges"))?,
    )
}

fn compare_file(
    trace_path: &str,
    candidate_path: &str,
    limit: u64,
    label: &str,
    edges: Option<Vec<u64>>,
) -> Result<Value, String> {
    let rows = RowSource::file(trace_path)?;
    let file = File::open(candidate_path).map_err(|error| format!("{candidate_path}: {error}"))?;
    compare_rows(
        rows,
        CandidateLines::new(
            TextSource::File(BufReader::with_capacity(64 * 1024, file).lines()),
            edges.is_some(),
        ),
        limit,
        label,
        edges,
    )
}

fn aligned(left: &str, right: &str) -> bool {
    left.split_whitespace()
        .take(3)
        .eq(right.split_whitespace().take(3))
}

#[derive(Default)]
struct CompareState {
    stopped: bool,
    last: Option<CpuRow>,
    previous: Option<String>,
    count: u64,
    field: u32,
    recorded: u32,
    polls: u64,
    bad_starts: u64,
    bad_polls: u64,
}

fn compare_rows(
    mut rows: RowSource,
    mut candidate: CandidateLines,
    limit: u64,
    label: &str,
    edges: Option<Vec<u64>>,
) -> Result<Value, String> {
    if label == "WinUAE" && edges.is_none() {
        return Err("Missing WinUAE STOP observations".into());
    }
    let has_edges = edges.is_some();
    let mut changes = edges.unwrap_or_default().into_iter();
    if has_edges && changes.next() != Some(0) {
        return Err("Missing running state at reset".into());
    }
    let mut change = changes.next();
    let mut state = CompareState::default();

    while let Some(record) = rows.next_row()? {
        let row = match record {
            TraceRow::Dispatch(row) => row,
            TraceRow::Marker(marker) => {
                if marker.field != state.field + 1 || marker.recorded != state.recorded {
                    return Err("Lost or reordered field".into());
                }
                state.field = marker.field;
                continue;
            }
        };
        if change == Some(u64::from(state.recorded)) {
            state.stopped = !state.stopped;
            change = changes.next();
        }
        state.recorded += 1;
        if u64::from(row[5]) * 4 >= limit {
            continue;
        }
        let mut expected = super::dispatch(&row);
        if state.stopped {
            if state.last.is_none_or(|last| {
                row[3] != 0x4e72
                    || row[2..4] != last[2..4]
                    || i64::from(row[5]) - i64::from(last[5]) != 4
            }) {
                return Err(format!(
                    "{label} invalid STOP poll at row {}",
                    state.recorded - 1
                ));
            }
            expected = expected.replacen(" pc ", " poll ", 1);
        }
        let actual = candidate.next_line()?.unwrap_or_default();
        if expected != actual && report_difference(label, &state, &expected, &actual, has_edges) {
            return Ok(json!(true));
        }
        if expected != actual {
            if state.stopped {
                state.bad_polls += 1;
            } else {
                state.bad_starts += 1;
            }
        }
        state.previous = Some(actual);
        if state.stopped {
            state.polls += 1;
        } else {
            state.count += 1;
        }
        state.last = Some(row);
    }
    finish_compare(label, &mut candidate, limit, change, has_edges, &state)
}

fn report_difference(
    label: &str,
    state: &CompareState,
    expected: &str,
    actual: &str,
    has_edges: bool,
) -> bool {
    let is_aligned = aligned(expected, actual);
    if (state.bad_starts == 0 && state.bad_polls == 0) || !is_aligned {
        let kind = if state.bad_starts != 0 || state.bad_polls != 0 {
            "timeline diverged after"
        } else {
            "DIFFERENT after"
        };
        let stop_note = if has_edges {
            format!("and {} STOP polls", state.polls)
        } else {
            "(STOP polls unobserved)".into()
        };
        println!(
            "{label} {kind} {} starts {stop_note} in field {} previous {} reference {expected} candidate {}",
            state.count,
            state.field,
            state.previous.as_deref().unwrap_or("None"),
            if actual.is_empty() { "END" } else { actual }
        );
    }
    !is_aligned
}

fn finish_compare(
    label: &str,
    candidate: &mut CandidateLines,
    limit: u64,
    change: Option<u64>,
    has_edges: bool,
    state: &CompareState,
) -> Result<Value, String> {
    if state.count == 0 {
        return Err(format!("{label} no CPU starts in window"));
    }
    if change.is_some() {
        return Err(format!("{label} STOP transition outside CPU recording"));
    }
    if let Some(extra) = candidate.next_line()? {
        let tick = extra
            .split_whitespace()
            .next()
            .ok_or_else(|| "Invalid candidate dispatch".to_owned())?
            .parse::<i128>()
            .map_err(|_| "Invalid candidate dispatch tick".to_owned())?;
        if tick < i128::from(limit) {
            println!(
                "{label} DIFFERENT after {} starts, extra candidate {extra}",
                state.count
            );
            return Ok(json!(true));
        }
    }
    if state.bad_starts != 0 || state.bad_polls != 0 {
        if has_edges {
            println!(
                "{label} DIFFERENT register rows {} of {} starts, {} of {} STOP polls",
                state.bad_starts, state.count, state.bad_polls, state.polls
            );
        } else {
            println!(
                "{label} DIFFERENT register rows {} of {} starts, STOP polls unobserved",
                state.bad_starts, state.count
            );
        }
        return Ok(json!(true));
    }
    if has_edges {
        println!(
            "{label} EXACT {} starts and {} STOP polls",
            state.count, state.polls
        );
    } else {
        println!(
            "{label} EXACT {} starts (STOP polls unobserved)",
            state.count
        );
    }
    Ok(json!(false))
}

fn transitions(data: &Value) -> Result<Value, String> {
    let lines = data.as_array().ok_or("Missing STOP log lines")?;
    let mut edges = Vec::new();
    for line in lines {
        let Some(line) = line.as_str() else {
            return Err("Invalid STOP transition".into());
        };
        if !line.starts_with("POLL ") {
            continue;
        }
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if fields.len() != 3 || fields[0] != "POLL" {
            return Err("Invalid STOP transition".into());
        }
        let index = fields[1]
            .parse::<u64>()
            .map_err(|_| "Invalid STOP transition".to_owned())?;
        let value = fields[2]
            .parse::<u64>()
            .map_err(|_| "Invalid STOP transition".to_owned())?;
        if value != (edges.len() % 2) as u64 || edges.last().is_some_and(|last| index <= *last) {
            return Err("Invalid STOP transition".into());
        }
        edges.push(index);
    }
    if edges.first() != Some(&0) {
        return Err("Missing running state at reset".into());
    }
    Ok(json!(edges))
}

fn expand(data: &Value) -> Result<Value, String> {
    let lines = TextSource::from_value(data.get("lines").ok_or("Missing lines")?)?;
    let include_polls = data["include_polls"]
        .as_bool()
        .ok_or("Missing include_polls")?;
    let mut candidate = CandidateLines::new(lines, include_polls);
    let mut expanded = Vec::new();
    while let Some(line) = candidate.next_line()? {
        expanded.push(line);
    }
    Ok(json!(expanded))
}

fn check_pins(data: &Value) -> Result<Value, String> {
    let label = super::text(data, "label")?;
    let (pc, d0) = if let Some(trace) = data.get("trace") {
        let row = super::rows(super::file(trace)?)?
            .nth(7)
            .ok_or("Missing DF0 status")??;
        (u64::from(row[2]), u64::from(row[13]))
    } else {
        (super::number(data, "pc")?, super::number(data, "d0")?)
    };
    if pc != 0x00fc_003c || d0 & 0x3c != 0x2c {
        return Err(format!("{label} unexpected DF0 status at {pc:x}: {d0:x}"));
    }
    Ok(Value::Null)
}

fn verify_dispatches(data: &Value) -> Result<Value, String> {
    let revision = super::text(data, "revision")?;
    let digest = super::text(data, "digest")?;
    let valid = match revision {
        "877cde8bb3df2c141b5c0847f40da7ca04b30189" => {
            digest == "e943a4361c4b21003eb2e2030ca2960443a367de696a77664253cf6e53bc814d"
        }
        "984875027c38d332261809b58fafce53306f1a61" => {
            digest == "94aa9d2e5e2ac0ca117d8f76d435d24a6a58995e67cb5eb0814a39a26fbef55d"
        }
        _ => false,
    };
    if valid {
        Ok(Value::Null)
    } else {
        Err("Unexpected WinUAE CPU trace with disk observer".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(tick: u32, pc: u32, ir: u32) -> CpuRow {
        let mut row = [0; 29];
        row[2] = pc;
        row[3] = if pc == 8 { 0x4e72 } else { 0x4e71 };
        row[5] = tick / 4;
        row[8] = ir;
        row
    }

    #[test]
    fn compressed_stop_polls_expand_and_validate() {
        let lines = json!(["48 poll 2 8 0 0 0 0 0 0"]);
        let expanded = expand(&json!({"lines": lines, "include_polls": true})).unwrap();
        assert_eq!(
            expanded,
            json!(["48 poll 8 0 0 0 0 0 0", "64 poll 8 0 0 0 0 0 0"])
        );
        assert!(
            expand(&json!({"lines": ["48 poll 0 8 0 0 0 0 0 0"], "include_polls": true})).is_err()
        );
    }

    #[test]
    fn synthetic_trace_preserves_marker_and_stop_poll_order() {
        let rows = vec![
            json!(row(32, 8, 0).to_vec()),
            json!(row(48, 8, 0).to_vec()),
            json!([1, 2]),
            json!(row(64, 8, 0).to_vec()),
            json!(row(80, 8, 8).to_vec()),
            json!(row(280, 10, 8).to_vec()),
            json!([2, 5]),
        ];
        let candidate = vec![
            "32 pc 8 0 0 0 0 0 0",
            "48 poll 2 8 0 0 0 0 0 0",
            "80 poll 1 8 0 0 8 0 0 0",
            "280 pc a 0 0 8 0 0 0",
        ];
        let result = compare_inline(&json!({
            "rows": rows,
            "candidate": candidate,
            "limit": 300,
            "label": "WinUAE",
            "edges": [0, 1, 4],
        }))
        .unwrap();
        assert_eq!(result, json!(false));
    }
}
