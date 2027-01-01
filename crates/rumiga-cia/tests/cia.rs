// 8520 Appendix F, WinUAE 877cde8b CIA_update_check and PAL todtim.
use rumiga_cia::Cia;
use rumiga_signals::Tick;
fn write(c: &mut Cia, r: u8, x: u8) {
    assert!(c.write(r, x));
}
fn edges(c: &mut Cia, n: u16) {
    for _ in 0..n {
        c.tick(true);
    }
}

#[test]
fn timer_edges_and_destructive_icr_are_separate() {
    for index in 0..2 {
        let mut c = Cia::default();
        let lo = 4 + 2 * index;
        let cr = 14 + index;
        let mask = 1 << index;
        write(&mut c, 13, 0x80 | mask);
        write(&mut c, lo, 4);
        write(&mut c, lo + 1, 0);
        edges(&mut c, 3);
        write(&mut c, cr, 9);
        for count in [4, 4, 3, 2, 1] {
            edges(&mut c, 1);
            assert_eq!(c.peek(lo), Some(count));
            assert_eq!(c.peek(13), Some(0));
        }
        edges(&mut c, 1);
        assert_eq!(c.peek(cr), Some(8));
        assert_eq!(c.read(13), Some(0));
        assert!(!c.irq());
        edges(&mut c, 1);
        assert!(c.irq());
        write(&mut c, 13, mask);
        assert_eq!(c.peek(13), Some(0x80 | mask));
        assert_eq!(c.read(13), Some(0x80 | mask));
        assert_eq!(c.read(13), Some(0));
        assert!(!c.irq());
    }
}

#[test]
fn continuous_reload_late_mask_and_force_load() {
    let mut c = Cia::default();
    write(&mut c, 4, 3);
    write(&mut c, 5, 0);
    edges(&mut c, 3);
    write(&mut c, 14, 1);
    edges(&mut c, 6);
    assert_eq!(c.peek(13), Some(1));
    write(&mut c, 13, 0x81);
    assert!(c.irq());
    assert_eq!(c.read(13), Some(0x81));
    edges(&mut c, 3);
    assert!(!c.irq());
    edges(&mut c, 1);
    assert!(c.irq());
    write(&mut c, 4, 12);
    write(&mut c, 14, 0x11);
    assert_eq!(c.peek(14), Some(1));
    edges(&mut c, 3);
    assert_eq!(c.peek(4), Some(12));
}

#[test]
fn cascade_counts_a_underflows_instead_of_e_clocks() {
    let mut c = Cia::default();
    for lo in [4, 6] {
        write(&mut c, lo, 2);
        write(&mut c, lo + 1, 0);
    }
    edges(&mut c, 3);
    write(&mut c, 15, 0x41);
    edges(&mut c, 12);
    assert_eq!(c.peek(6), Some(2));
    write(&mut c, 14, 1);
    edges(&mut c, 6);
    assert_eq!(c.peek(6), Some(1));
    edges(&mut c, 3);
    assert_eq!(c.peek(6), Some(0));
    edges(&mut c, 3);
    assert_eq!(c.read(13), Some(1));
    edges(&mut c, 1);
    assert_eq!(c.read(13), Some(2));
}

#[test]
fn tod_transfer_phase_and_alarm_are_independent() {
    for edge in [127, 128, 129, 287, 288] {
        let mut c = Cia::default();
        write(&mut c, 8, 1);
        write(&mut c, 15, 0x80);
        write(&mut c, 8, 2);
        write(&mut c, 13, 0x84);
        assert!(c.tod_pulse(Tick(edge)));
        assert!(!c.tod_pulse(Tick(edge + 1)));
        let due = 440 + 160 * ((edge + 32) / 160);
        for _ in edge + 1..due {
            c.tick(false);
        }
        assert_eq!(c.peek(8), Some(1));
        c.tick(false);
        assert_eq!(c.peek(8), Some(2));
        write(&mut c, 8, 9);
        for _ in 1..224 {
            c.tick(false);
        }
        assert_eq!(c.read(13), Some(0));
        c.tick(false);
        assert_eq!(c.read(13), Some(0x84));
    }
}

#[test]
fn tod_read_latch_and_wrap() {
    let mut c = Cia::default();
    for r in [10, 9, 8] {
        write(&mut c, r, 0xff);
    }
    assert_eq!(c.read(10), Some(255));
    assert!(c.tod_pulse(Tick(0)));
    for _ in 0..440 {
        c.tick(false);
    }
    assert_eq!(c.read(9), Some(255));
    assert_eq!(c.read(8), Some(255));
    assert_eq!(c.read(8), Some(0));
    assert_eq!(c.read(13), Some(4));
    write(&mut c, 10, 9);
    assert!(c.tod_pulse(Tick(600)));
    for _ in 0..600 {
        c.tick(false);
    }
    assert_eq!(c.read(8), Some(0));
    assert!(!c.write(11, 1));
    assert_eq!(c.read(11), None);
}

#[test]
fn one_shot_high_byte_start_and_stop_preserve_queued_edges() {
    let mut c = Cia::default();
    write(&mut c, 14, 8);
    write(&mut c, 4, 5);
    write(&mut c, 5, 0);
    assert_eq!(c.peek(14), Some(9));
    edges(&mut c, 1);
    assert_eq!(c.peek(4), Some(255));
    edges(&mut c, 2);
    assert_eq!(c.peek(4), Some(5));
    edges(&mut c, 1);
    assert_eq!(c.peek(4), Some(4));
    write(&mut c, 14, 0);
    edges(&mut c, 1);
    assert_eq!(c.peek(4), Some(4));
    edges(&mut c, 1);
    assert_eq!(c.peek(4), Some(3));
    edges(&mut c, 6);
    assert_eq!(c.peek(4), Some(3));
}

#[test]
fn tod_alarm_write_does_not_change_the_count_deadline() {
    for mask in [0, 4] {
        let mut c = Cia::default();
        for r in [10, 9, 8] {
            write(&mut c, r, 0);
        }
        assert!(c.tod_pulse(Tick(127)));
        write(&mut c, 15, 0x80);
        write(&mut c, 8, 1);
        write(&mut c, 13, 0x80 | mask);
        for _ in 128..440 {
            c.tick(false);
        }
        assert_eq!(c.peek(8), Some(0));
        c.tick(false);
        assert_eq!(c.peek(8), Some(1));
        assert_eq!(c.read(13), Some(if mask == 0 { 4 } else { 0 }));
        if mask != 0 {
            write(&mut c, 13, 4);
            for _ in 0..224 {
                c.tick(false);
            }
            assert_eq!(c.read(13), Some(4));
        }
    }
}
#[test]
fn serial_input_clocks_msb_first_and_interrupts_after_eight_edges() {
    let mut c = Cia::default();
    write(&mut c, 13, 0x88);
    for i in (0..8).rev() {
        assert_eq!(c.peek(12), Some(0));
        c.cnt_rise(0xbfu8 & (1 << i) != 0);
        c.tick(false);
        assert!(!c.irq());
    }
    assert_eq!(c.read(12), Some(0xbf));
    c.tick(true);
    assert!(!c.irq());
    c.tick(true);
    assert!(c.irq());
    assert_eq!(c.read(13), Some(0x88));
    assert_eq!(c.read(13), Some(0));
    assert!(!c.irq());
}

#[test]
fn changing_serial_direction_discards_partial_input() {
    let mut c = Cia::default();
    c.cnt_rise(true);
    write(&mut c, 14, 0x40);
    c.cnt_rise(true);
    write(&mut c, 12, 0x55);
    write(&mut c, 14, 0);
    for _ in 0..7 {
        c.cnt_rise(false);
        assert_eq!(c.peek(12), Some(0x55));
    }
    c.cnt_rise(true);
    assert_eq!(c.peek(12), Some(1));
    assert_eq!(c.peek(13), Some(8));
    write(&mut c, 13, 0x88);
    assert_eq!(c.read(13), Some(0x88));
}
