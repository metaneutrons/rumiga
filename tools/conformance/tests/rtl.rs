use rumiga_conformance::{
    compare::{Verdict, compare},
    rtl::traces,
};

#[test]
fn minimig_command_checkpoints() {
    // The pinned RTL capture binds each observation to the initiating bus transaction.
    let rows = traces();
    let mut actual = Vec::new();
    for command in rows.split_inclusive(|r| r.checkpoint) {
        let start = &command[0];
        let end = command.last().unwrap();
        assert!(end.checkpoint);
        actual.push(format!(
            "{} {} {} {}",
            start.name, start.stimulus, end.tick, end.pins
        ));
    }
    let expected: Vec<_> = include_str!("../cases/rtl/checkpoints.txt")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(compare(&expected, &actual), Verdict::Exact);
}
