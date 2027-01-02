#[path = "support/video.rs"]
mod video;
use rumiga_conformance::denise::programs;

#[test]
fn pal_rgb565_fields() {
    video::check(include_str!("../cases/denise/windows.txt"), programs());
}

#[test]
fn interpreter_emits_a_continuous_stream_without_allocating() {
    use rumiga_core::{
        A500, KIB, MachineController, Prepared, Tick,
        probe::{Model, Probe, Trace},
    };
    let (_, program) = programs().find(|&(key, _)| key == "bands").unwrap();
    let rom = rumiga_conformance::bitplanes::image(program);
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    let mut next = 2;
    let mut seen = [false; 3];
    let mut sink = |tick, rgb| {
        assert_eq!(tick, Tick(next));
        next += 2;
        seen[0] |= rgb == 0xf00;
        seen[1] |= rgb == 0x0f0;
        seen[2] |= rgb == 0x00f;
    };
    let mut at = board
        .connect_with_output(id, Probe::new(Model::M68000, 0), &mut trace, &mut sink)
        .unwrap();
    let count = rumiga_conformance::allocations(|| {
        while at.0 < 80_000 {
            trace.clear();
            at = board
                .step_cpu_with_output(&mut trace, &mut sink)
                .unwrap()
                .end;
            assert!(!trace.overflowed());
        }
    });
    assert_eq!(count, 0);
    assert_eq!(next, at.0 + 2);
    assert_eq!(seen, [true; 3]);
}

// PAL viewport from cases/denise. The observed wrap moves the viewport
// with Agnus, even when the previous field lost sync during active output.
#[test]
fn active_capture_requires_a_complete_field_after_wrap() {
    use rumiga_conformance::denise::{Capture, HEIGHT, WIDTH};
    use rumiga_core::Tick;
    let mut capture = Capture::default();
    let wrap = 700_008;
    capture.dot(Tick(45_802), 0xf00);
    capture.wrap(Tick(wrap));
    let first = wrap + 26 * 1816 + 394;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = first + (y as u64) * 1816 + (x as u64) * 2;
            capture.dot(Tick(at), if x == 0 { 0xf00 } else { 0x00f });
        }
    }
    let (n, dots) = capture.latest();
    assert_eq!(n, 2);
    assert_eq!(dots.len(), WIDTH * HEIGHT);
    assert_eq!(dots[0], 0xf800);
    assert_eq!(dots[WIDTH * HEIGHT - 1], 0x001f);
    capture.wrap(Tick(wrap + 312 * 1816));
    assert_eq!(capture.latest().0, 2);
}

#[test]
fn wrap_does_not_truncate_the_last_forty_dots() {
    use rumiga_conformance::denise::Capture;
    use rumiga_core::Tick;
    let mut capture = Capture::default();
    for at in (45_802..=564_864).step_by(2) {
        capture.dot(Tick(at), if at > 564_784 { 0xf00 } else { 0 });
        if at == 564_784 {
            capture.wrap(Tick(at));
        }
    }
    let (n, dots) = capture.latest();
    assert_eq!(n, 1);
    assert_eq!(dots.iter().filter(|&&dot| dot == 0xf800).count(), 40);
}
