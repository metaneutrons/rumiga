use rumiga_conformance::denise::{HEIGHT, WIDTH, field, programs};

#[test]
fn pal_rgb565_fields() {
    let mut lines = include_str!("../cases/denise/windows.txt").lines();
    for (name, program) in programs() {
        assert_eq!(lines.next(), Some(name));
        let actual = field(program);
        let mut y = 0;
        while y < HEIGHT {
            let mut runs = lines.next().unwrap().split_whitespace();
            let count = runs.next().unwrap().parse::<usize>().unwrap();
            assert!(count > 0 && y + count <= HEIGHT);
            let mut row = Vec::new();
            for run in runs {
                let (length, value) = run.split_once(':').unwrap();
                row.extend(std::iter::repeat_n(
                    u16::from_str_radix(value, 16).unwrap(),
                    length.parse().unwrap(),
                ));
            }
            assert_eq!(row.len(), WIDTH);
            for _ in 0..count {
                for (x, &pixel) in row.iter().enumerate() {
                    assert_eq!(actual[y * WIDTH + x], pixel, "{name} VPOS {} x={x}", y + 26);
                }
                y += 1;
            }
        }
    }
    assert_eq!(lines.next(), None);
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
        .connect_with_video(id, Probe::new(Model::M68000, 0), &mut trace, &mut sink)
        .unwrap();
    let count = rumiga_conformance::allocations(|| {
        while at.0 < 80_000 {
            trace.clear();
            at = board
                .step_cpu_with_video(&mut trace, &mut sink)
                .unwrap()
                .end;
            assert!(!trace.overflowed());
        }
    });
    assert_eq!(count, 0);
    assert_eq!(next, at.0 + 2);
    assert_eq!(seen, [true; 3]);
}
