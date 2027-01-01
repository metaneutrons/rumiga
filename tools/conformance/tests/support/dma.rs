use rumiga_conformance::{
    compare::{Verdict, compare},
    pal::expand,
};

pub fn check(
    fixture: &str,
    programs: impl Iterator<Item = (&'static str, &'static str)>,
    observe: impl Fn(&str) -> (Vec<String>, Vec<String>),
) {
    let mut windows = fixture.lines().peekable();
    for (name, program) in programs {
        assert_eq!(windows.next(), Some(name));
        let mut sample = String::new();
        while windows.peek().is_some_and(|s| s.contains(' ')) {
            sample.push_str(windows.next().unwrap());
            sample.push('\n');
        }
        let (cpu, bus) = observe(program);
        let (expected, events) = expand(&sample);
        assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}");
        if events.is_empty() {
            assert!(bus.is_empty(), "{name} produced unexpected transfers");
        } else {
            assert_eq!(compare(&events, &bus), Verdict::Exact, "{name}");
        }
    }
    assert_eq!(windows.next(), None);
}
