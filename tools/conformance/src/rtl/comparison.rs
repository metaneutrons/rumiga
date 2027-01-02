//! Strict comparison at the declared reset origin, without alignment search.
use super::{Edge, STEP};
use crate::compare::{Verdict, compare};
use std::collections::HashSet;
use std::fmt::Write;

const SIGNALS: [(&str, usize); 7] = [
    ("read", 2),
    ("TOD", 6),
    ("ICR", 2),
    ("IRQ", 1),
    ("INTENA", 4),
    ("INTREQ", 4),
    ("IPL", 1),
];

fn valid_pins(pins: &str) -> bool {
    let mut fields = pins.split(' ');
    for (name, width) in SIGNALS {
        let Some(field) = fields.next() else {
            return false;
        };
        if field.len() != width
            || !field
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            || (name == "IRQ" && field > "1")
            || (name == "IPL" && field > "6")
        {
            return false;
        }
    }
    fields.next().is_none()
}

#[derive(Default)]
pub struct Report {
    /// Number of mismatches, including transients.
    pub edges: usize,
    /// Number of mismatches at fixed command boundaries only.
    pub checkpoints: usize,
    pub summary: String,
    /// Simulator output at command boundaries, bound to the initiating input.
    pub fixture: String,
}

impl Report {
    #[must_use]
    pub const fn exit_code(&self, checkpoints_only: bool) -> u8 {
        let errors = if checkpoints_only {
            self.checkpoints
        } else {
            self.edges
        };
        (errors != 0) as u8
    }
}

#[derive(PartialEq, Eq)]
struct Sample<'a> {
    tick: u64,
    checkpoint: bool,
    pins: &'a str,
}

fn differences(expected: &[Sample<'_>], actual: &[Sample<'_>]) -> (usize, String) {
    let Verdict::Different { index, .. } = compare(expected, actual) else {
        return (0, String::new());
    };
    // Both slices come from the same validated set of ticks.
    let mut first = format!(" first@{}", actual[index].tick);
    let fields = actual[index]
        .pins
        .split(' ')
        .zip(expected[index].pins.split(' '));
    for ((name, _), (a, b)) in SIGNALS.into_iter().zip(fields) {
        if a != b {
            write!(first, " {name}={a}/{b}").unwrap();
        }
    }
    let count = expected.iter().zip(actual).filter(|(a, b)| a != b).count();
    (count, first)
}

fn fixture_line(start: &Edge, end: &Edge, pins: &str) -> String {
    format!("{} {} {} {pins}\n", start.name, start.stimulus, end.tick)
}

/// Project the chip outputs onto the same command boundaries as the RTL.
#[must_use]
pub fn command_fixture(rows: &[Edge]) -> String {
    rows.split_inclusive(|r| r.checkpoint)
        .map(|cmd| fixture_line(&cmd[0], &cmd[cmd.len() - 1], &cmd[cmd.len() - 1].pins))
        .collect()
}

/// Compare a live or previously captured Icarus stream with the driven chips.
/// # Errors
/// Reject incomplete cases, invalid levels, gaps and unexpected output.
pub fn compare_capture(rows: &[Edge], raw: &str) -> Result<Report, String> {
    let mut lines = raw.lines();
    let mut seen = HashSet::new();
    let mut report = Report::default();
    let mut points = 0;
    for case in rows.chunk_by(|a, b| a.name == b.name) {
        let name = &case[0].name;
        if !seen.insert(name) || !case[case.len() - 1].checkpoint {
            return Err(format!("invalid reset or incomplete command in {name}"));
        }
        let mut expected = Vec::new();
        let mut actual = Vec::new();
        let mut start = &case[0];
        for (i, row) in case.iter().enumerate() {
            let tick = row.tick;
            if tick != (i as u64 + 1) * STEP || !valid_pins(&row.pins) {
                return Err(format!("invalid candidate at {name} {tick}"));
            }
            let pins = lines
                .next()
                .and_then(|line| line.split_once(' '))
                .filter(|(time, pins)| *time == tick.to_string() && valid_pins(pins))
                .ok_or_else(|| format!("invalid or missing RTL output at {name} {tick}"))?
                .1;
            let checkpoint = row.checkpoint;
            expected.push(Sample {
                tick,
                checkpoint,
                pins,
            });
            actual.push(Sample {
                tick,
                checkpoint,
                pins: &row.pins,
            });
            if row.checkpoint {
                report.fixture.push_str(&fixture_line(start, row, pins));
                if let Some(next) = case.get(i + 1) {
                    start = next;
                }
            }
        }
        let (edges, first) = differences(&expected, &actual);
        let settled = |sample: &Sample<'_>| sample.checkpoint;
        expected.retain(settled);
        actual.retain(settled);
        let (wrong, detail) = differences(&expected, &actual);
        let _ = writeln!(
            report.summary,
            "{name}: edges {edges}/{}{first}, checkpoints {wrong}/{}{detail}",
            case.len(),
            expected.len()
        );
        report.edges += edges;
        report.checkpoints += wrong;
        points += expected.len();
    }
    if rows.is_empty() || lines.next().is_some() {
        return Err("empty or excess RTL output".into());
    }
    let _ = writeln!(
        report.summary,
        "Differences: {}/{} edges, {}/{points} checkpoints (Rumiga/RTL)",
        report.edges,
        rows.len(),
        report.checkpoints
    );
    Ok(report)
}
