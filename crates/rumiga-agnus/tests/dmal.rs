// WinUAE 877cde8b, disk_dmal and DSKLEN_2.
use rumiga_agnus::{Command, DiskDma};
use rumiga_signals::{DiskDirection, Tick};
#[test]
fn line_sample_gates_reload_and_abort() {
    let mut d = DiskDma::default();
    assert_eq!(d.length(0x8002), Command::Arm);
    assert_eq!(d.length(0x8003), Command::Start);
    assert_eq!(d.direction(), Some(DiskDirection::Read));
    assert!(d.grant(Tick(32), 1).is_none());
    d.dmacon(0x8200);
    assert!(d.grant(Tick(80), 3).is_none());
    d.dmacon(0x8010);
    assert!(d.grant(Tick(96), 3).is_none());
    assert_eq!(d.grant(Tick(112), 3).unwrap().slot, 2);
    assert_eq!(d.length(0x8004), Command::Reload);
    assert_eq!(d.remaining(), 4);
    assert!(d.pending().is_some());
    d.dmacon(0x10);
    assert!(!d.enabled());
    assert!(d.retire().is_some());
    assert!(d.occupied());
    assert_eq!(d.address(), 2);
    assert_eq!(d.length(0x4000), Command::Abort);
    assert_eq!(d.direction(), None);
    assert_eq!(d.length(0xc002), Command::Arm);
    assert_eq!(d.length(0xc002), Command::Start);
    d.dmacon(0x8010);
    assert!(d.grant(Tick(1848), 0).is_none());
    assert_eq!(
        d.grant(Tick(1896), 0).unwrap().direction,
        DiskDirection::Write
    );
    assert_eq!(d.length(0), Command::Abort);
    assert_eq!(d.retire(), None);
    assert_eq!(d.address(), 2);
}
