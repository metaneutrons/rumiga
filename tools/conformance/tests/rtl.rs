use rumiga_conformance::{
    compare::{Verdict, compare},
    rtl::{Edge, command_fixture, compare_capture, traces},
};

#[test]
fn minimig_command_checkpoints() {
    let rows = traces();
    assert!(rows.last().unwrap().checkpoint);
    let actual = command_fixture(&rows);
    let fixture = include_str!("../cases/rtl/checkpoints.txt");
    let expected: Vec<_> = fixture.lines().collect();
    let observed: Vec<_> = actual.lines().collect();
    assert_eq!(compare(&expected, &observed), Verdict::Exact);
}

const IDLE: &str = "00 000000 00 0 0000 0000 0";
const IRQ: &str = "00 000000 00 0 0000 0008 2";

fn flag() -> Vec<Edge> {
    [(4, 3), (8, 0)]
        .map(|(tick, source)| Edge {
            name: "flag".into(),
            tick,
            checkpoint: tick == 8,
            stimulus: format!("{tick} 0 {source} 0 0 0 0 0"),
            pins: IDLE.into(),
        })
        .into()
}

#[test]
fn timing_mismatch_survives_reconvergence() {
    let rows = flag();
    for (first, last, edges, points) in [
        (IDLE, IDLE, 0, 0),
        (IRQ, IDLE, 1, 0),
        (IRQ, IRQ, 2, 1),
        (IDLE, IRQ, 1, 1),
    ] {
        let report = compare_capture(&rows, &format!("4 {first}\n8 {last}\n")).unwrap();
        assert_eq!((report.edges, report.checkpoints), (edges, points));
        assert_eq!(report.fixture, format!("flag 4 0 3 0 0 0 0 0 8 {last}\n"));
        assert_eq!(report.exit_code(false), u8::from(edges > 0));
        assert_eq!(report.exit_code(true), u8::from(points > 0));
        if first == IRQ {
            assert!(report.summary.contains("first@4 INTREQ=0000/0008 IPL=0/2"));
        }
        if last == IRQ {
            assert!(
                report
                    .summary
                    .contains("checkpoints 1/1 first@8 INTREQ=0000/0008 IPL=0/2")
            );
        }
    }
}

#[test]
fn rejects_missing_extra_reordered_and_unknown_samples() {
    let rows = flag();
    let a = format!("4 {IDLE}\n");
    let b = format!("8 {IDLE}\n");
    for invalid in [
        String::new(),
        a.clone(),
        format!("{a}{a}"),
        format!("{b}{a}"),
        format!("{a}{b}{b}"),
        format!("{a}{b}").replace("00", "xz"),
        format!("{a}8 00 000000 00 2 0000 0000 7\n"),
        format!("{a}8 {IDLE} 0\n"),
    ] {
        assert!(compare_capture(&rows, &invalid).is_err(), "{invalid:?}");
    }
}

#[test]
fn rejects_invalid_resets_and_incomplete_commands() {
    let raw = format!("4 {IDLE}\n8 {IDLE}\n");
    let mut rows = flag();
    assert!(compare_capture(&[], "").is_err());
    assert!(compare_capture(&rows[..1], &format!("4 {IDLE}\n")).is_err());
    assert!(compare_capture(&rows[1..], &format!("8 {IDLE}\n")).is_err());
    for tick in [4, 12] {
        rows[1].tick = tick;
        assert!(compare_capture(&rows, &format!("4 {IDLE}\n{tick} {IDLE}\n")).is_err());
    }
    let mut rows = flag();
    rows.extend(flag());
    assert!(compare_capture(&rows, &raw.repeat(2)).is_err());
    for row in &mut rows[2..] {
        row.name = "next".into();
    }
    assert!(compare_capture(&rows, &raw.repeat(2)).is_ok());
    rows.extend(flag());
    assert!(compare_capture(&rows, &raw.repeat(3)).is_err());
}
