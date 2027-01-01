use rumiga_signals::{Clock, Lanes, Tick};
#[test]
fn ticks_never_wrap() {
    assert_eq!(Tick(u64::MAX).after(1), None);
    assert_eq!(Tick(3).after(4), Some(Tick(7)));
}

#[test]
fn rational_clock_keeps_its_fraction() {
    assert!(Clock::new(0, 1).is_none());
    assert!(Clock::new(2, 1).is_none());
    for (p, q) in [(1, 40), (3, 7), (1, 1), (u64::MAX - 1, u64::MAX)] {
        let mut clock = Clock::new(p, q).unwrap();
        let mut whole = clock;
        let mut edges = 0;
        for dt in [1, 39, 2, 7, 861, 801, 13, 41389] {
            let next = clock.next_edge();
            let mut probe = clock;
            assert_eq!(probe.advance(next - 1), 0);
            assert_eq!(probe.advance(1), 1);
            edges += clock.advance(dt);
        }
        assert_eq!(edges, whole.advance(43113));
        assert_eq!(clock, whole);
    }
}

#[test]
fn word_and_byte_strobes_are_distinct() {
    assert_eq!(Lanes::Upper.mask(), 0xff00);
    assert_eq!(Lanes::Lower.mask(), 0xff);
    assert_eq!(Lanes::Both.mask(), 0xffff);
}

#[test]
fn maximum_elapsed_interval_preserves_a_large_fraction() {
    let mut clock = Clock::new(u64::MAX - 1, u64::MAX).unwrap();
    assert_eq!(clock.advance(1), 0);
    assert_eq!(clock.advance(u64::MAX), u64::MAX - 1);
    assert_eq!(clock.advance(1), 1);
}
