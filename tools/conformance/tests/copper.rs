#[path = "support/dma.rs"]
mod dma;
use rumiga_conformance::copper::{observe, programs};

#[test]
fn pal_cold_lists() {
    dma::check(
        include_str!("../cases/copper/windows.txt"),
        programs(),
        observe,
    );
}

#[test]
fn active_list_executes_without_heap_traffic() {
    use rumiga_conformance::{allocations, copper::image};
    use rumiga_core::{
        A500, KIB, MachineController, Prepared,
        probe::{Model, Probe, Trace},
    };
    let (_, program) = programs().find(|&(name, _)| name == "wrap").unwrap();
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
        loop {
            trace.clear();
            let step = board.step_cpu(&mut trace).unwrap();
            assert!(!trace.overflowed());
            if step.end.0 >= 2000 {
                break;
            }
        }
        assert_eq!(board.pins().unwrap().intreq, 0x14);
    });
    assert_eq!(count, 0);
}
