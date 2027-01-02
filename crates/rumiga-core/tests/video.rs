// Resume on the odd tick after the first two Hires samples of the
// "low" word on PAL line two. The chip is still shifting that word.
use rumiga_core::{A500, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

#[test]
fn scripted_video_restores_between_dot_edges() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut now = 0;
    for (t, reg, v) in [
        (8, 0x8e, 0x0281),
        (16, 0x90, 0x90c1),
        (24, 0x100, 0x1200),
        (32, 0x182, 0xabc),
        (2352, 0x110, 0x8001),
    ] {
        c.schedule(id, Tick(t), Input::Write(0xdf_f000 + reg, Lanes::Both, v))
            .unwrap();
        let reply = c
            .run_for_with_output(t - now, |_, rgb| assert_eq!(rgb, 0))
            .unwrap();
        assert_eq!(reply.observation, Some((Tick(t), Reply::Applied)));
        now = t;
    }
    let mut taps = Vec::new();
    c.run_for_with_output(17, |t, rgb| taps.push((t, rgb)))
        .unwrap();
    assert_eq!(taps.len(), 8);
    assert_eq!(&taps[6..], &[(Tick(2366), 0xabc), (Tick(2368), 0xabc)]);
    assert_eq!(c.suspend().unwrap(), Tick(2369));
    let state = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    assert_eq!(
        c.run_for_with_output(1, |_, _| panic!()),
        Err(rumiga_core::Error::InvalidTransition)
    );
    for restore in [None, Some(state)] {
        if let Some(snapshot) = restore {
            let _retired = c.change(id).unwrap().restore(snapshot);
        }
        c.resume().unwrap();
        let mut next = 2370;
        c.run_for_with_output(65, |tick, rgb| {
            assert_eq!(tick, Tick(next));
            assert_eq!(
                rgb,
                if matches!(next, 2426 | 2428) {
                    0xabc
                } else {
                    0
                }
            );
            next += 2;
        })
        .unwrap();
        assert_eq!(next, 2436);
        c.suspend().unwrap();
    }
}
