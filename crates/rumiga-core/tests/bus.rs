// Synthetic exclusive responder from contracts/bus.md, with arbitrary line origin.
use rumiga_core::{Beat, Boundary, Tick};
#[test]
fn line_edge_cannot_retire_a_transaction() {
    for line in [799, 800, 801] {
        let mut bus = Boundary::new(Tick(791), Tick(line), Some(0x51aa));
        assert_eq!(bus.advance(Tick(792)), Ok(Some(Beat::DmaGrant)));
        let mut saved = bus;
        for copy in [&mut bus, &mut saved] {
            for t in 793..=819 {
                let event = copy.advance(Tick(t)).unwrap();
                assert_eq!(
                    event,
                    match t {
                        800 => Some(Beat::Write(0x51aa)),
                        808 => Some(Beat::CpuGrant),
                        816 => Some(Beat::Read(0x51aa)),
                        _ => None,
                    }
                );
                assert_eq!(copy.line(), u8::from(t >= line));
            }
        }
        assert_eq!(bus, saved);
    }
}
#[test]
fn no_dma_and_abort_have_different_cpu_grants() {
    let mut bus = Boundary::new(Tick(791), Tick(800), None);
    assert_eq!(bus.advance(Tick(792)), Ok(Some(Beat::CpuGrant)));
    assert_eq!(bus.advance(Tick(800)), Ok(Some(Beat::Read(0))));
    let mut bus = Boundary::new(Tick(791), Tick(800), Some(0xffff));
    bus.advance(Tick(792)).unwrap();
    bus.advance(Tick(798)).unwrap();
    bus.cancel_dma();
    assert_eq!(bus.advance(Tick(800)), Ok(Some(Beat::CpuGrant)));
    assert_eq!(bus.advance(Tick(808)), Ok(Some(Beat::Read(0))));
    assert!(bus.advance(Tick(807)).is_err());
}
