use rumiga_conformance::{
    compare::{Verdict, compare},
    pal::window,
};

pub fn check(
    fixture: &str,
    programs: impl Iterator<Item = (&'static str, &'static str)>,
    observe: impl Fn(&str) -> (Vec<String>, Vec<String>),
) {
    let mut windows = fixture.lines().peekable();
    for (name, program) in programs {
        let (expected, events) = window(&mut windows, name);
        let (cpu, bus) = observe(program);
        assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}");
        if events.is_empty() {
            assert!(bus.is_empty(), "{name} produced unexpected transfers");
        } else {
            assert_eq!(compare(&events, &bus), Verdict::Exact, "{name}");
        }
    }
    assert_eq!(windows.next(), None);
}
