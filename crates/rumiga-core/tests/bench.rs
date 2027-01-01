//! Driven pin fixture. One observation per strobe. No prediction of bus costs.
use rumiga_core::{A500, Error, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};
#[test]
fn overlay_and_chip_memory_are_independent() {
    let mut rom = vec![0; 256 * KIB];
    rom[..2].copy_from_slice(&[0x4e, 0x71]);
    let mut ram = vec![0xaa; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let script = [
        (Input::Read(0), Reply::Data(0x4e71)),
        (Input::Write(0, Lanes::Both, 0xffff), Reply::ReadOnly),
        (Input::Overlay(false), Reply::Applied),
        (Input::Read(0), Reply::Data(0)),
        (Input::Write(0, Lanes::Upper, 0x1200), Reply::Applied),
        (Input::Write(2, Lanes::Both, 0xdead), Reply::Applied),
        (Input::Read(0x08_0000), Reply::Data(0x1200)),
        (Input::Read(0xfc_0000), Reply::Data(0x4e71)),
        (Input::Read(0xc0_0000), Reply::NoSelect),
        (Input::Read(1), Reply::Unaligned),
        (Input::Write(1, Lanes::Both, 0), Reply::Unaligned),
        (
            Input::Write(0xc0_0000, Lanes::Both, 0xaaaa),
            Reply::NoSelect,
        ),
    ];
    for (i, (event, expected)) in script.into_iter().enumerate() {
        let tick = Tick(i as u64 + 1);
        c.schedule(id, tick, event).unwrap();
        let out = c.run_for(1).unwrap();
        assert_eq!(out.observation, Some((tick, expected)));
    }
}

#[test]
fn splitting_time_does_not_repeat_or_lose_an_edge() {
    let rom = vec![0; 256 * KIB];
    let execute = |parts: &[u64]| {
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
            .unwrap();
        assert_eq!(c.schedule(id, Tick(0), Input::Read(0)), Err(Error::Late));
        c.schedule(id, Tick(40), Input::Read(2)).unwrap();
        assert_eq!(c.schedule(id, Tick(41), Input::Read(0)), Err(Error::Full));
        let mut edges = 0;
        let mut trace = vec![];
        for &dt in parts {
            let out = c.run_for(dt).unwrap();
            edges += out.e_edges;
            trace.extend(out.observation);
        }
        assert_eq!(c.run_for(u64::MAX), Err(Error::TimeOverflow));
        let cut = c.suspend().unwrap();
        (cut, edges, trace)
    };
    let expected = (Tick(120), 3, vec![(Tick(40), Reply::Data(0))]);
    assert_eq!(execute(&[120]), expected);
    assert_eq!(execute(&[0, 39, 1, 1, 38, 41]), expected);
    assert_eq!(execute(&[1; 120]), expected);
}
