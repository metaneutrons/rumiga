// WinUAE 877cde8b, disk_dmal and DSKLEN_2.
use rumiga_agnus::{Command, DiskDma};
use rumiga_signals::{DiskDirection, Tick};
#[test]
fn line_sample_gates_reload_and_abort() {
    let mut control = rumiga_agnus::DmaControl::default();
    let mut d = DiskDma::default();
    assert_eq!(d.length(0x8002), Command::Arm);
    assert_eq!(d.length(0x8003), Command::Start);
    assert_eq!(d.direction(), Some(DiskDirection::Read));
    assert!(d.grant(Tick(32), 1, control).is_none());
    control.write(0x8200);
    assert!(d.grant(Tick(80), 3, control).is_none());
    control.write(0x8010);
    assert!(d.grant(Tick(96), 3, control).is_none());
    assert_eq!(d.grant(Tick(112), 3, control).unwrap().slot, 2);
    assert_eq!(d.length(0x8004), Command::Reload);
    assert_eq!(d.remaining(), 4);
    assert!(d.pending().is_some());
    control.write(0x10);
    assert!(!control.disk());
    assert!(d.retire().is_some());
    assert!(d.occupied());
    assert_eq!(d.address(), 2);
    assert_eq!(d.length(0x4000), Command::Abort);
    assert_eq!(d.direction(), None);
    assert_eq!(d.length(0xc002), Command::Arm);
    assert_eq!(d.length(0xc002), Command::Start);
    control.write(0x8010);
    assert!(d.grant(Tick(1848), 0, control).is_none());
    assert_eq!(
        d.grant(Tick(1896), 0, control).unwrap().direction,
        DiskDirection::Write
    );
    assert_eq!(d.length(0), Command::Abort);
    assert_eq!(d.retire(), None);
    assert_eq!(d.address(), 2);
}

// WinUAE 877cde8b DSKDATR. A word can arrive after the line has sampled
// DMAL. Only the trailing slot can end a block with one word still queued.
#[test]
fn late_fifo_entry_on_the_final_grant() {
    let mut dma = DiskDma::default();
    dma.length(0x8001);
    dma.length(0x8001);
    assert!(!dma.read_complete(2, 0));
    dma.counted();
    for slot in 0..=2 {
        assert!(dma.read_complete(slot, 0));
        assert_eq!(dma.read_complete(slot, 1), slot == 2);
        assert!(!dma.read_complete(slot, 2));
    }
}
