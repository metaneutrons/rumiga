// 8520 Appendix F, WinUAE 877cde8b CIA_update_check and PAL todtim.
use rumiga_cia::{Cia, SerialPins};
use rumiga_signals::{EPhase, Tick};

const fn pulse(c: &mut Cia, sp: bool) {
    c.serial_input(SerialPins { sp, cnt: false });
    c.serial_input(SerialPins { sp, cnt: true });
}

fn write(c: &mut Cia, r: u8, x: u8) {
    assert!(c.write(r, x));
}
fn edges(c: &mut Cia, n: u16) {
    for _ in 0..n {
        c.tick(EPhase::Data);
    }
}

/// Input stage, synchronizer and delivery of a byte clocked in by CNT.
fn deliver(c: &mut Cia) {
    edges(c, 2);
    c.tick(EPhase::Sync);
    edges(c, 2);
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
            c.tick(EPhase::Between);
        }
        assert_eq!(c.peek(8), Some(1));
        c.tick(EPhase::Between);
        assert_eq!(c.peek(8), Some(2));
        write(&mut c, 8, 9);
        for _ in 1..224 {
            c.tick(EPhase::Between);
        }
        assert_eq!(c.read(13), Some(0));
        c.tick(EPhase::Between);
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
        c.tick(EPhase::Between);
    }
    assert_eq!(c.read(9), Some(255));
    assert_eq!(c.read(8), Some(255));
    assert_eq!(c.read(8), Some(0));
    assert_eq!(c.read(13), Some(4));
    write(&mut c, 10, 9);
    assert!(c.tod_pulse(Tick(600)));
    for _ in 0..600 {
        c.tick(EPhase::Between);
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

// PAL A500, WinUAE 98487502 WriteCIAReg case 8 and CIA_sync_interrupt.
// Counter low writes compare all 24 live bits, even during a held read.
// Writes to the alarm bank do not initiate the comparison.
#[test]
fn tod_low_write_compares_live_counter_and_rearms_after_icr_read() {
    let mut c = Cia::default();
    write(&mut c, 15, 0x80);
    for r in [10, 9, 8] {
        write(&mut c, r, 7);
    }
    write(&mut c, 15, 0);
    assert_eq!(c.read(10), Some(0));
    write(&mut c, 8, 7);
    write(&mut c, 9, 7);
    write(&mut c, 8, 7);
    write(&mut c, 10, 7);
    assert_eq!(c.read(13), Some(0));
    for _ in 0..2 {
        write(&mut c, 8, 7);
        assert_eq!(c.peek(8), Some(0));
        assert_eq!(c.read(13), Some(4));
        assert_eq!(c.read(13), Some(0));
    }
}

#[test]
fn tod_write_and_serial_completion_share_the_sync_edge_without_losing_causes() {
    let mut c = Cia::default();
    write(&mut c, 13, 0x8c);
    write(&mut c, 8, 0);
    c.receive_serial_byte(0x55);
    for t in 9825..9904 {
        c.tick(EPhase::at(Tick(t)));
        assert_eq!(c.icr(), 0);
    }
    let mut restored = c;
    for chip in [&mut c, &mut restored] {
        chip.tick(EPhase::at(Tick(9904)));
        assert_eq!(chip.read(13), Some(0x8c));
        assert!(!chip.irq());
    }
}

#[test]
fn tod_alarm_write_does_not_change_the_count_deadline() {
    for mask in [0, 4] {
        let mut c = Cia::default();
        for r in [10, 9, 8] {
            write(&mut c, r, 0);
        }
        // Consume the masked match from writing zero before testing the pulse.
        assert_eq!(c.read(13), Some(4));
        assert!(c.tod_pulse(Tick(127)));
        write(&mut c, 15, 0x80);
        write(&mut c, 8, 1);
        write(&mut c, 13, 0x80 | mask);
        for _ in 128..440 {
            c.tick(EPhase::Between);
        }
        assert_eq!(c.peek(8), Some(0));
        c.tick(EPhase::Between);
        assert_eq!(c.peek(8), Some(1));
        assert_eq!(c.read(13), Some(if mask == 0 { 4 } else { 0 }));
        if mask != 0 {
            write(&mut c, 13, 4);
            for _ in 0..224 {
                c.tick(EPhase::Between);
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
        pulse(&mut c, 0xbfu8 & (1 << i) != 0);
        c.tick(EPhase::Between);
        assert!(!c.irq());
    }
    edges(&mut c, 2);
    c.tick(EPhase::Sync);
    edges(&mut c, 1);
    assert_eq!((c.peek(12), c.irq()), (Some(0), false));
    edges(&mut c, 1);
    assert_eq!((c.read(12), c.irq()), (Some(0xbf), true));
    assert_eq!(c.read(13), Some(0x88));
    assert_eq!(c.read(13), Some(0));
    assert!(!c.irq());
}

#[test]
fn changing_serial_direction_discards_partial_input() {
    let mut c = Cia::default();
    pulse(&mut c, true);
    write(&mut c, 14, 0x40);
    pulse(&mut c, true);
    write(&mut c, 12, 0x55);
    write(&mut c, 14, 0);
    for _ in 0..7 {
        pulse(&mut c, false);
        assert_eq!(c.peek(12), Some(0x55));
    }
    pulse(&mut c, true);
    deliver(&mut c);
    assert_eq!(c.peek(12), Some(1));
    assert_eq!(c.peek(13), Some(8));
    write(&mut c, 13, 0x88);
    assert_eq!(c.read(13), Some(0x88));
}

// vAmigaTS ser6, A500 ECS photograph 088F.
#[test]
fn turning_the_port_around_keeps_sdr_and_still_interrupts() {
    let mut c = Cia::default();
    write(&mut c, 12, 0x8f);
    for _ in 0..8 {
        pulse(&mut c, false);
    }
    edges(&mut c, 2);
    c.tick(EPhase::Sync);
    edges(&mut c, 1);
    write(&mut c, 14, 0x40);
    edges(&mut c, 1);
    assert_eq!((c.peek(13), c.peek(12)), (Some(8), Some(0x8f)));
}

fn timers(count: u8) -> Cia {
    let mut cia = Cia::default();
    for lo in [4, 6] {
        write(&mut cia, lo, count);
        write(&mut cia, lo + 1, 0);
    }
    edges(&mut cia, 3);
    cia
}

// HRM Appendix F, timer input modes. Change CNT after A's terminal
// pulse to distinguish sampling at the source from sampling at B.
#[test]
fn timer_b_gates_the_underflow_at_its_source() {
    for (mode, high, want) in [(0x41, false, 1), (0x61, false, 2), (0x61, true, 1)] {
        let mut c = timers(2);
        c.serial_input(SerialPins {
            sp: true,
            cnt: high,
        });
        write(&mut c, 15, mode);
        write(&mut c, 14, 9);
        edges(&mut c, 4);
        assert_eq!(c.terminal(), 1);
        c.serial_input(SerialPins {
            sp: true,
            cnt: !high,
        });
        edges(&mut c, 3);
        assert_eq!(c.peek(6), Some(want));
    }
}

#[test]
fn only_positive_transitions_clock_both_external_one_shots() {
    let mut c = timers(1);
    for reg in [14, 15] {
        write(&mut c, reg, 0x29);
    }
    let high = SerialPins::default();
    let low = SerialPins {
        sp: false,
        cnt: false,
    };
    for pins in [high, low, low, high, high] {
        c.serial_input(pins);
    }
    assert_eq!((c.peek(4), c.peek(6), c.terminal()), (Some(0), Some(0), 0));
    pulse(&mut c, true);
    assert_eq!(c.terminal(), 3);
    pulse(&mut c, true);
    edges(&mut c, 1);
    assert_eq!((c.peek(4), c.peek(6), c.icr()), (Some(1), Some(1), 3));
    assert_eq!((c.peek(14), c.peek(15)), (Some(0x28), Some(0x28)));
}

#[test]
fn external_timer_a_can_clock_timer_b_and_receive_data() {
    let mut c = timers(1);
    write(&mut c, 14, 0x21);
    write(&mut c, 15, 0x61);
    for _ in 0..8 {
        pulse(&mut c, true);
        edges(&mut c, 4);
    }
    deliver(&mut c);
    assert_eq!((c.sdr(), c.icr()), (0xff, 11));
}

// HRM Appendix F, SDR output. Clock a second CIA from the resolved
// pins and count the very same rising edges on transmitter Timer B.
#[test]
fn timer_driven_serial_output_is_double_buffered() {
    let mut tx = timers(20);
    let mut rx = Cia::default();
    write(&mut tx, 15, 0x21);
    write(&mut tx, 14, 0x41);
    assert!(tx.drives_sp_low());
    edges(&mut tx, 26);
    assert!(tx.serial_pins().cnt);
    write(&mut tx, 12, 0xa2);
    for i in 0..32 {
        for j in 0..24 {
            edges(&mut tx, 1);
            if tx.terminal() == 1 {
                break;
            }
            assert!(j < 23);
        }
        let pins = tx.serial_pins();
        assert_eq!(pins.cnt, i % 2 == 1);
        let byte = if i < 16 { 0xa2 } else { 0x3d };
        assert_eq!(pins.sp, byte & (0x80 >> ((i % 16) / 2)) != 0);
        rx.serial_input(pins);
        if i == 0 {
            write(&mut tx, 12, 0x3d);
        }
        let done = i % 16 == 15;
        deliver(&mut rx);
        assert_eq!(tx.read(13).unwrap() & 8 != 0, done);
        assert_eq!(rx.read(13).unwrap() & 8 != 0, done);
        if done {
            assert_eq!(rx.sdr(), byte);
        }
    }
    edges(&mut tx, 100);
    assert_eq!(tx.serial_pins(), SerialPins::default());
    assert_eq!(tx.peek(6), Some(4));
}
