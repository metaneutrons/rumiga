// PAL OCS, WinUAE 877cde8b custom.cpp bitplane_rga_ptmod and generate_bpl.
// Drive the register port between CCKs to isolate the sample boundaries.
use rumiga_agnus::{Bitplanes, DmaControl, Raster};
use rumiga_signals::Tick;

#[test]
fn address_and_signed_modulo_are_sampled_at_grant() {
    let mut raster = Raster::default();
    let mut dma = DmaControl::default();
    let mut planes = Bitplanes::default();
    assert!(!planes.write(0xe1, 0));
    assert!(!planes.write(0xf8, 0));
    assert!(!planes.write(0x110, 0));
    for (reg, value) in [
        (0x8e, 0x0200),
        (0x90, 0x8100),
        (0x92, 0x38),
        (0x94, 0x40),
        (0x100, 0x1200),
    ] {
        assert!(planes.write(reg, value));
    }
    dma.write(0x8300);
    let mut reads = Vec::new();
    for tick in (8..=4168).step_by(8) {
        let at = Tick(tick);
        let _ = raster.clock(at);
        planes.clock(at, &raster, dma, 0x1234);
        let bus = planes.view();
        if let Some(fetch) = bus.fetch {
            reads.push((tick, fetch.plane, fetch.address, fetch.data));
        }
        match tick {
            2400 => {
                let sel = bus.selected.unwrap();
                assert!(sel.modulo);
                assert_eq!(sel.plane, 1);
                assert!(planes.write(0xe0, 0xffff));
                assert!(planes.write(0xe2, 0xffff));
                assert!(planes.write(0x108, 0xfffd));
            }
            2408 => {
                let grant = bus.grant.unwrap();
                assert_eq!((grant.address, grant.modulo), (0x7fffe, -4));
                assert!(planes.write(0x108, 4));
            }
            _ => {}
        }
    }
    assert_eq!(
        reads,
        [
            (2352, 1, 0, 0x1234),
            (2416, 1, 0x7fffe, 0x1234),
            (4168, 1, 0x7fffc, 0x1234)
        ]
    );
}

#[test]
fn ddf_start_write_on_the_preceding_slot_suppresses_the_match() {
    let mut raster = Raster::default();
    let mut dma = DmaControl::default();
    let mut planes = Bitplanes::default();
    for (reg, value) in [(0x8e, 0x0200), (0x92, 0x58), (0x94, 0x48), (0x100, 0x1200)] {
        assert!(planes.write(reg, value));
    }
    dma.write(0x8100);
    assert!(!dma.bitplanes());
    dma.write(0x8200);
    let mut first = None;
    for tick in (8..=4168).step_by(8) {
        let at = Tick(tick);
        let _ = raster.clock(at);
        planes.clock(at, &raster, dma, 0);
        if tick == 2264 {
            assert!(planes.write(0x92, 0x38));
        }
        if planes.view().fetch.is_some() {
            first = Some(tick);
            break;
        }
    }
    assert_eq!(first, Some(4168));
}
