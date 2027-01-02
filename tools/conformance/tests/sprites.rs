#[path = "support/dma.rs"]
mod dma;
#[path = "support/video.rs"]
mod video;
use rumiga_conformance::sprites::{observe, programs};

#[test]
fn pal_sprite_bus_and_collision_reads() {
    dma::check(
        include_str!("../cases/sprites/windows.txt"),
        programs(),
        observe,
    );
}
#[test]
fn pal_sprite_pixels() {
    video::check(include_str!("../cases/sprites/pixels.txt"), programs());
}

#[test]
fn restored_sprite_shift_and_collision_latch_need_no_allocations() {
    use rumiga_conformance::{allocations, bitplanes::image};
    use rumiga_core::{
        A500, KIB, MachineController, Prepared,
        probe::{Model, Probe, Trace},
    };
    let (_, program) = programs().find(|&(key, _)| key == "overlap").unwrap();
    let rom = image(program);
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    let mut at = board
        .connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    // Stop within the first serialized word before acknowledging CLXDAT.
    let first = 43 * 1816 + 32 + 298 * 2 + 2;
    while at.0 < first {
        trace.clear();
        at = board.step_cpu(&mut trace).unwrap().end;
    }
    assert!(at.0 < first + 32);
    let start = board.suspend().unwrap();
    let state = board
        .capture()
        .unwrap()
        .copy_into(&rom, &mut spare)
        .unwrap();
    let mut results = [[0u16; 32]; 2];
    for (row, saved) in results.iter_mut().zip([None, Some(state)]) {
        if let Some(snapshot) = saved {
            let _retired = board.change(id).unwrap().restore(snapshot);
        }
        board.resume().unwrap();
        let count = allocations(|| {
            let mut n = 0;
            loop {
                trace.clear();
                let step = board
                    .step_cpu_with_output(&mut trace, |tick: rumiga_core::Tick, rgb| {
                        if n < row.len() {
                            assert_eq!(tick.0, start.0 + 2 * (n as u64 + 1));
                            row[n] = rgb;
                            n += 1;
                        }
                    })
                    .unwrap();
                assert!(!trace.overflowed());
                if step.end.0 >= 101_744 {
                    assert_eq!((step.end.0, step.d0, step.d1), (101_744, 0xffff, 0x8001));
                    break;
                }
            }
        });
        assert_eq!(count, 0);
        board.suspend().unwrap();
    }
    assert!(results[0].iter().any(|&v| v != 0));
    assert_eq!(results[0], results[1]);
}
