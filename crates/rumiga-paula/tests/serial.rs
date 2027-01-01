// WinUAE 877cde8b, disk.cpp DSKBYTR, wordsync_detected and disk_dmafinished.
use rumiga_paula::Paula;
use rumiga_signals::DiskDirection::{Read, Write};

#[test]
fn write_sync_is_a_gate_and_shift_register_is_separate_from_fifo() {
    let mut p = Paula::default();
    p.adkcon(0x8500);
    p.dsksync(0x4489);
    p.start_disk();
    assert!(p.offer_word(0x965a));
    for n in (0..16).rev() {
        assert_eq!(p.output(), None);
        assert!(p.cell(0x4489 & (1 << n) != 0, Some(Write)).is_none());
    }
    assert!(!p.waiting());
    assert_eq!(p.byter(true, true), 0xf089);
    for n in (0..16).rev() {
        assert_eq!(p.output(), Some(0x965a & (1 << n) != 0));
        let word = p.cell(false, Some(Write));
        assert_eq!(p.occupied(), 0);
        assert_eq!(word, (n == 0).then_some(0x965a));
        p.tick();
    }
    assert_eq!(p.output(), None);
    assert_eq!(p.requests(), 0);
    p.start_disk();
    p.adkcon(0x400);
    assert!(!p.waiting());
    for _ in 0..15 {
        assert!(p.cell(true, Some(Read)).is_none());
    }
    assert_eq!(p.cell(true, Some(Read)), Some(0xffff));
}
