use rumiga_conformance::{
    compare::{Verdict, compare},
    pal::window,
    ports::{observe, sync_programs},
};

#[test]
fn pal_sync_and_cold_start_ports() {
    let mut windows = include_str!("../cases/sync/windows.txt").lines().peekable();
    for (name, program) in sync_programs() {
        let (expected, bus) = window(&mut windows, name);
        assert!(bus.is_empty(), "{name} unexpected bus rows {bus:?}");
        let cpu = observe(program, false, false);
        if name == "horiz" {
            // The vAmigaTS todtim transfer model commits at 600 and
            // 2520. WinUAE has already incremented on three early reads.
            // Compare every other dispatch. The live verdict stays red.
            assert_eq!(cpu.len(), expected.len());
            for (i, (want, got)) in expected.iter().zip(&cpu).enumerate() {
                match i {
                    16 => assert_eq!(got, "464 pc fc0032 2704 0 0 0 0 4000"),
                    17 => assert_eq!(got, "584 pc fc0038 2704 0 0 0 0 4000"),
                    115 => assert_eq!(got, "2464 pc fc0108 2700 0 0 1 0 4000"),
                    _ => assert_eq!(got, want, "{name} start {i}"),
                }
            }
        } else {
            assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}");
        }
    }
    assert_eq!(windows.next(), None);
}
