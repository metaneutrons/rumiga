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
        assert!(p.cell(Some(0x4489 & (1 << n) != 0), Some(Write)).is_none());
    }
    assert!(!p.waiting());
    assert_eq!(p.byter(true, true), 0xf089);
    for n in (0..16).rev() {
        assert_eq!(p.output(), Some(0x965a & (1 << n) != 0));
        let word = p.cell(Some(false), Some(Write));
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
        assert!(p.cell(Some(true), Some(Read)).is_none());
    }
    assert_eq!(p.cell(Some(true), Some(Read)), Some(0xffff));
}

#[test]
fn divider_runs_while_idle_and_dma_preserves_the_partial_word() {
    let mut p = Paula::default();
    for tick in 1..=112 {
        let sample = p.sample(tick == 42);
        if tick == 112 {
            assert_eq!(sample, Some(true));
            p.cell(Some(sample.unwrap()), None);
        } else {
            assert_eq!(sample, None);
        }
    }
    assert_eq!(p.sample(true), None);
    p.adkcon(0x8100);
    p.start_disk();
    for tick in 1..=15 * 56 {
        let word = p.sample(false).and_then(|b| p.cell(Some(b), Some(Read)));
        assert_eq!(word, (tick == 15 * 56).then_some(0x8000));
    }
}

#[test]
fn slow_writer_uses_alternate_raw_cells_without_consuming_twice() {
    use rumiga_paula::WritePulse::{Data, Gap};
    use rumiga_signals::Tick;
    let mut p = Paula::default();
    p.start_disk();
    assert!(p.offer_word(0x8000));
    assert_eq!(p.write_pulse(Tick(55)), None);
    assert_eq!(p.write_pulse(Tick(56)), Some(Gap));
    assert_eq!(p.write_pulse(Tick(112)), Some(Data(true)));
    assert_eq!(p.occupied(), 1);
    p.cell(Some(false), Some(Write));
    assert_eq!(p.write_pulse(Tick(168)), Some(Gap));
    assert_eq!(p.write_pulse(Tick(224)), Some(Data(false)));
    assert_eq!(p.occupied(), 0);
}

#[test]
fn pattern_write_latches_an_irq_without_releasing_word_sync() {
    let mut p = Paula::default();
    p.adkcon(0x8500);
    p.dsksync(0x4489);
    p.start_disk();
    p.dsksync(0);
    assert_eq!(p.byter(true, false), 0x5000);
    for _ in 0..8 {
        p.tick();
    }
    assert_eq!(p.requests(), 0x1000);
    assert!(p.waiting());
    p.intreq(0x1000);
    p.dsksync(0);
    for _ in 0..8 {
        p.tick();
    }
    assert_eq!(p.requests(), 0);
    assert!(p.waiting());
    p.dsksync(1);
    assert_eq!(p.cell(Some(true), Some(Read)), None);
    assert!(!p.waiting());
    for _ in 0..8 {
        p.tick();
    }
    assert_eq!(p.requests(), 0x1000);
}
