//! Ordered cold boot traces, with STOP polls observed only on `WinUAE`.
pub mod blocks;
use std::fs::File;
use std::io::{BufRead, BufReader, Lines};
use std::path::Path;

use super::CpuRow;

struct TextSource(Lines<BufReader<File>>);
impl TextSource {
    fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self(BufReader::with_capacity(64 * 1024, file).lines()))
    }
    fn next_line(&mut self) -> Result<Option<String>, String> {
        self.0.next().transpose().map_err(|e| e.to_string())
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

pub fn compare_file(
    trace_path: &Path,
    candidate_path: &Path,
    limit: u64,
    label: &str,
    edges: Option<Vec<u64>>,
) -> Result<bool, String> {
    compare_rows(
        super::rows(trace_path)?,
        CandidateLines::new(TextSource::open(candidate_path)?, edges.is_some()),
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
    rows: impl Iterator<Item = Result<CpuRow, String>>,
    mut candidate: CandidateLines,
    limit: u64,
    label: &str,
    edges: Option<Vec<u64>>,
) -> Result<bool, String> {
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

    for row in rows {
        let row = row?;
        if row[0] != 0 {
            if row[0] != state.field + 1 || row[1] != state.recorded {
                return Err("Lost or reordered field".into());
            }
            state.field = row[0];
            continue;
        }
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
            return Ok(true);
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
) -> Result<bool, String> {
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
            return Ok(true);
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
        return Ok(true);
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
    Ok(false)
}

// Keep the first twelve observations of each reset signal, separating
// rising and falling sync edges even when one edge occurs far more often.
pub fn reset_window(log: &str) -> Result<Vec<&str>, String> {
    let mut counts = std::collections::BTreeMap::new();
    let mut window = Vec::new();
    for row in log.lines().filter_map(|s| s.strip_prefix("BOOT ")) {
        let mut words = row.split_whitespace();
        let (Some(tick), Some(kind), Some(value), None) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Err("Malformed reset observation".into());
        };
        if tick.parse::<u64>().is_err() || u32::from_str_radix(value, 16).is_err() {
            return Err("Invalid reset tick or value".into());
        }
        let key = (kind, (kind == "sync").then_some(value));
        let count = counts.entry(key).or_insert(0);
        if *count < 12 {
            window.push(row);
            *count += 1;
        }
    }
    Ok(window)
}

pub fn transitions(log: &str) -> Result<Vec<u64>, String> {
    let mut edges = Vec::new();
    for line in log.lines() {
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
    Ok(edges)
}

pub fn check_pins(label: &str, trace: &Path) -> Result<(), String> {
    let row = super::rows(trace)?.nth(7).ok_or("Missing DF0 status")??;
    pins(label, row[2], row[13])
}
fn pins(label: &str, pc: u32, d0: u32) -> Result<(), String> {
    if pc != 0x00fc_003c || d0 & 0x3c != 0x2c {
        return Err(format!("{label} unexpected DF0 status at {pc:x}: {d0:x}"));
    }
    Ok(())
}

pub fn verify_dispatches(revision: &str, digest: &str) -> Result<(), String> {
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
        Ok(())
    } else {
        Err("Unexpected WinUAE CPU trace with disk observer".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_window_preserves_sync_polarity_and_rejects_truncation() {
        let mut log = "BOOT 4 sync 0\nBOOT 5 irq 2\n".repeat(13);
        log.push_str("POLL 0 0\nBOOT 6 sync 1\nBOOT 7 irq a\n");
        let window = reset_window(&log).unwrap();
        assert_eq!(window.len(), 25);
        assert_eq!(window.last(), Some(&"6 sync 1"));
        assert!(reset_window("BOOT 8 sync").is_err());
        assert!(reset_window("BOOT invalid key 2").is_err());
    }

    fn row(tick: u32, pc: u32, ir: u32) -> CpuRow {
        let mut row = [0; 29];
        row[2] = pc;
        row[3] = if pc == 8 { 0x4e72 } else { 0x4e71 };
        row[5] = tick / 4;
        row[8] = ir;
        row
    }

    #[test]
    fn stop_metadata_is_ordered() {
        for log in [
            "",
            "POLL 0 1",
            "POLL 0 0\nPOLL 0 1",
            "POLL 0 0\nPOLL 2 0",
            "POLL 1 0",
        ] {
            assert!(transitions(log).is_err());
        }
        assert_eq!(transitions("POLL 0 0\nPOLL 2 1").unwrap(), [0, 2]);
        assert!(pins("test", 0x00fc_003c, 0x2c).is_ok());
        assert!(pins("test", 0x00fc_003c, 0x3c).is_err());
        assert!(pins("test", 0x00fc_003e, 0x2c).is_err());
        assert!(verify_dispatches(super::super::native::REVISION, "unknown").is_err());
    }
    #[test]
    fn synthetic_trace_preserves_marker_and_stop_poll_order() {
        let marker = |field, n| {
            let mut r = [0; 29];
            r[0] = field;
            r[1] = n;
            r
        };
        let rows = [
            row(32, 8, 0),
            row(48, 8, 0),
            marker(1, 2),
            row(64, 8, 0),
            row(80, 8, 8),
            row(280, 10, 8),
            marker(2, 5),
        ];
        let candidate = "32 pc 8 0 0 0 0 0 0\n48 poll 2 8 0 0 0 0 0 0\n80 poll 1 8 0 0 8 0 0 0\n280 pc a 0 0 8 0 0 0";
        let src = tempfile::NamedTempFile::new().unwrap();
        let check = |rows: &[CpuRow], text: &str, edges: Option<Vec<u64>>| {
            crate::write(src.path(), text).unwrap();
            compare_rows(
                rows.iter().copied().map(Ok),
                CandidateLines::new(TextSource::open(src.path()).unwrap(), true),
                300,
                "WinUAE",
                edges,
            )
        };
        let edges = Some(vec![0, 1, 4]);
        assert!(!check(&rows, candidate, edges.clone()).unwrap());
        assert!(check(&rows, candidate, None).is_err());
        assert!(check(&rows, &candidate.replace("poll 2", "poll 0"), edges.clone()).is_err());
        let mut bad = rows;
        bad[2] = marker(2, 2);
        assert!(check(&bad, candidate, edges).is_err());
    }
}
