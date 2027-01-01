use rumiga_conformance::compare::{Verdict, compare};

#[test]
fn detect_first_difference_without_realigning() {
    let events = [(792, "grant"), (800, "write"), (804, "sample")];
    assert_eq!(compare(&events, &events), Verdict::Exact);
    for stream in [
        vec![(792, "grant"), (801, "write"), (804, "sample")],
        vec![
            (792, "grant"),
            (800, "write"),
            (800, "write"),
            (804, "sample"),
        ],
        events[..2].to_vec(),
        vec![(791, "grant")],
        vec![
            (792, "grant"),
            (800, "write"),
            (804, "sample"),
            (808, "ack"),
        ],
    ] {
        let Verdict::Different {
            index,
            last_equal,
            expected,
            actual,
        } = compare(&events, &stream)
        else {
            panic!()
        };
        assert_eq!(
            index,
            events
                .iter()
                .zip(&stream)
                .take_while(|(a, b)| a == b)
                .count()
        );
        assert_eq!(last_equal, index.checked_sub(1).map(|i| &events[i]));
        assert_eq!(expected, events.get(index));
        assert_eq!(actual, stream.get(index));
    }
    assert_eq!(compare::<u8>(&[], &[]), Verdict::Unobserved);
}
