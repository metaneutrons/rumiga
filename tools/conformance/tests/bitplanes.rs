#[path = "support/dma.rs"]
mod dma;
use rumiga_conformance::bitplanes::{observe, programs};

#[test]
fn pal_bitplane_transfers() {
    dma::check(
        include_str!("../cases/bitplanes/windows.txt"),
        programs(),
        observe,
    );
}

#[test]
fn full_hires_contention_neither_overflows_nor_allocates() {
    use rumiga_conformance::{allocations, bitplanes::image};
    use rumiga_core::{
        A500, KIB, MachineController, Prepared,
        probe::{Model, Probe, Trace},
    };
    let (_, program) = programs().find(|&(name, _)| name == "highline").unwrap();
    let rom = image(program);
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    board
        .connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    let count = allocations(|| {
        let mut longest = 0;
        loop {
            trace.clear();
            let step = board.step_cpu(&mut trace).unwrap();
            assert!(!trace.overflowed());
            let words = trace
                .changes()
                .iter()
                .filter(|(_, pins)| pins.bitplanes.fetch.is_some())
                .count();
            longest = longest.max(words);
            if step.end.0 >= 81688 {
                assert_eq!(step.end.0, 81688);
                break;
            }
        }
        assert!(longest > 48);
    });
    assert_eq!(count, 0);
}
