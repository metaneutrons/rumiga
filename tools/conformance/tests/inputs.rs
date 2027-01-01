use rumiga_conformance::{
    allocations,
    compare::{Verdict, compare},
    pal::window,
    ports::{observe, programs},
};
use rumiga_core::{A500, GamePort, Input, KIB, MachineController, PortInput, Prepared, Tick};

#[test]
fn pal_ports_and_keyboard() {
    let mut windows = include_str!("../cases/ports/windows.txt")
        .lines()
        .peekable();
    for (name, program) in programs() {
        let (expected, bus) = window(&mut windows, name);
        assert!(bus.is_empty(), "{name} unexpected transfers {bus:?}");
        let cpu = observe(program, false, false);
        // Appendix G clocks a single bit before the first timeout. Both
        // UAE versions present a whole byte. Keep those live verdicts red.
        match name {
            "noack" => {
                let first_read = &cpu[..4502];
                assert_eq!(compare(&expected[..4502], first_read), Verdict::Exact);
                assert_eq!(cpu[4502], "72264 pc fc233c 2704 0 20 0 0 4000");
                assert_eq!(cpu.last().unwrap(), "112504 pc fc36d0 2704 0 20 0 0 4000");
            }
            "serialirq" => {
                assert_eq!(compare(&expected[..1699], &cpu[..1699]), Verdict::Exact);
                assert_eq!(cpu[1699], "27312 pc fc0d54 2708 0 0 0 0 4000");
                assert_eq!(cpu[2053], "33184 pc fc1020 2704 0 0 0 0 4000");
                assert_eq!(cpu.last().unwrap(), "69344 pc fc21a8 2708 0 28 4 88 4000");
            }
            _ => assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}"),
        }
    }
    assert_eq!(windows.next(), None);
}

// WinUAE 877cde8b, default keyboard_mode=0. Same cold PAL programs,
// including serialirq, noack and the two scheduled keys.
#[test]
fn polled_keyboard_windows() {
    let mut windows = include_str!("../cases/ports/windows.txt")
        .lines()
        .peekable();
    for (name, program) in programs() {
        let (expected, _) = window(&mut windows, name);
        let cpu = observe(program, false, true);
        assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}");
    }
}

#[test]
fn inputs_do_not_allocate() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    assert_eq!(
        allocations(|| {
            board.schedule(id, Tick(1), Input::Key(0x20)).unwrap();
            board.run_for(1).unwrap();
            board
                .schedule(
                    id,
                    Tick(2),
                    Input::Port(GamePort::Zero, PortInput::Motion { dx: 1, dy: -1 }),
                )
                .unwrap();
            board.run_for(4096).unwrap();
        }),
        0
    );
}

#[test]
fn workbench_replay_orders_motion_and_button_edges() {
    use rumiga_conformance::ports::recording;
    use rumiga_core::Buttons;
    let input = recording(include_str!("../cases/inputs/workbench13.input")).unwrap();
    assert_eq!(input.len(), 12);
    for (n, &(field, event)) in input[..8].iter().enumerate() {
        assert_eq!(field, 3500 + n as u64 * 4);
        assert_eq!(event, PortInput::Motion { dx: 72, dy: 12 });
    }
    for (event, (at, fire)) in
        input[8..]
            .iter()
            .zip([(3550, true), (3553, false), (3557, true), (3560, false)])
    {
        assert_eq!(
            *event,
            (
                at,
                PortInput::Buttons(Buttons {
                    fire,
                    ..Buttons::default()
                })
            )
        );
    }
    assert!(recording("unknown").is_err());
    for invalid in [
        "0 mouse 1 1",
        "2 mouse 1 1",
        "3 mouse 1",
        "3 buttons 0 1",
        "3 mouse 1 1 1",
        "3 mouse 32768 0",
    ] {
        assert!(
            recording(&format!(
                "rumiga.input-recording.v1\n2 mouse -1 0\n{invalid}"
            ))
            .is_err()
        );
    }
}
