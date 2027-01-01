#[path = "support/dma.rs"]
mod dma;
use rumiga_conformance::blitter::{observe, programs};

#[test]
fn pal_cold_blits() {
    dma::check(
        include_str!("../cases/blitter/windows.txt"),
        programs(),
        observe,
    );
}

// Save the 68000, a waiting Copper and the blitter between words of
// the same row. Both continuations must reach the same two interrupts.
#[test]
fn suspended_copper_blit_continues_without_allocating() {
    use rumiga_core::{
        A500, KIB, MachineController, Prepared, Tick,
        probe::{Model, Probe, Trace},
    };
    let (_, program) = programs().find(|&(key, _)| key == "wait").unwrap();
    let rom = rumiga_conformance::rom(0xfc_0008, &format!("{program} 60fe"));
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    c.connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    let count = rumiga_conformance::allocations(|| {
        for _ in 0..50 {
            trace.clear();
            if c.step_cpu(&mut trace).unwrap().end == Tick(1848) {
                break;
            }
        }
        assert_eq!(c.suspend().unwrap(), Tick(1848));
        let state = c.capture().unwrap();
        assert_eq!(state.chip_word(0x4000), Some(0));
    });
    assert_eq!(count, 0);
    // Copying the interpreter state is a separate host operation.
    let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    let count = rumiga_conformance::allocations(|| {
        for restore in [None, Some(saved)] {
            if let Some(snapshot) = restore {
                let _retired = c.change(id).unwrap().restore(snapshot);
            }
            c.resume().unwrap();
            for _ in 0..16 {
                trace.clear();
                let step = c.step_cpu(&mut trace).unwrap();
                assert!(!trace.overflowed());
                if step.end == Tick(2072) {
                    assert_eq!(c.pins().unwrap().intreq, 0x40);
                }
            }
            assert_eq!(c.suspend().unwrap(), Tick(2104));
            assert_eq!(c.pins().unwrap().intreq, 0x50);
            let state = c.capture().unwrap();
            assert_eq!(state.chip_word(0x4000), Some(0xf12a));
            assert_eq!(state.chip_word(0x4002), Some(0x53c4));
        }
    });
    assert_eq!(count, 0);
}
