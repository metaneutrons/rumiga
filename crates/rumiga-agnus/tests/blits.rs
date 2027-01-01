// PAL OCS, WinUAE 877cde8b blitter.cpp (blitter_doblit_last,
// generate_blitter), custom.cpp (BLTSIZE_func).
use rumiga_agnus::{BlitChannel, Blitter, DmaControl};

fn setup(table: u16, size: u16) -> (Blitter, DmaControl) {
    let mut control = DmaControl::default();
    control.write(0x8240);
    let mut b = Blitter::default();
    for (reg, value) in [
        (0x040, 0x100 | table),
        (0x044, 0xffff),
        (0x046, 0xffff),
        (0x054, 0xffff),
        (0x056, 0xffff),
        (0x074, 0xf0f0),
        (0x072, 0xcccc),
        (0x070, 0xaaaa),
        (0x058, size),
    ] {
        assert!(b.write(reg, value));
    }
    (b, control)
}

#[test]
fn every_boolean_function_selects_the_eight_input_combinations() {
    // Together the three data words enumerate ABC twice, LSB first.
    for table in 0..=255 {
        let (mut b, control) = setup(table, 0x41);
        assert!(!b.write(0x05a, 0x8001));
        assert!(!b.write(0x049, 0x1234));
        let mut writes = 0;
        for _ in 0..16 {
            b.retire(0);
            b.clock(control, true, 0);
            if let Some(beat) = b.bus() {
                assert_eq!(beat.channel, BlitChannel::D);
                assert_eq!(beat.address, 0x7_fffe);
                assert_eq!(beat.data, table * 257);
                writes += 1;
            }
        }
        assert_eq!(writes, 1);
        assert_eq!(b.status(), if table == 0 { 0x2000 } else { 0 });
    }
}

#[test]
fn zero_size_means_64_by_1024_and_wraps_the_physical_pointer() {
    let (mut b, control) = setup(0xff, 0);
    let mut writes = 0;
    let mut done = 0;
    for _ in 0..(2 * 65536 + 10) {
        b.retire(0);
        done += usize::from(b.clock(control, true, 0));
        if let Some(beat) = b.bus() {
            assert_eq!(beat.address, (0x7_fffe + 2 * writes) & 0x7_fffe);
            writes += 1;
        }
    }
    assert_eq!((writes, done), (65536, 1));
}

#[test]
fn occupied_slots_delay_final_write_without_extending_busy() {
    let (mut b, control) = setup(0xff, 0x41);
    for _ in 0..10 {
        b.retire(0);
        if b.clock(control, true, 0) {
            break;
        }
    }
    assert_ne!(b.status() & 0x4000, 0);
    b.retire(0);
    assert_eq!(b.status(), 0);
    assert!(b.copper_busy());
    for _ in 0..5 {
        b.clock(control, false, 0);
        b.retire(0);
        assert!(!b.copper_busy());
        assert_eq!(b.bus(), None);
    }
    b.clock(control, true, 0);
    b.retire(0);
    assert_eq!(b.bus().unwrap().data, 0xffff);
}
