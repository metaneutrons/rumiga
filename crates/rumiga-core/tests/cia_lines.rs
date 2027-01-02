//! PAL A500. See the input cases for HRM Appendix F, `WinUAE` 877cde8b
//! and the distinction between completed SDR data and the earlier wire edges.
use rumiga_cia::{Cia, SerialPins};
use rumiga_gary::cia_wait;
use rumiga_paula::Paula;
use rumiga_signals::{E_PERIOD, EPhase, Tick};

const fn pulse(c: &mut Cia, sp: bool) {
    c.serial_input(SerialPins { sp, cnt: false });
    c.serial_input(SerialPins { sp, cnt: true });
}

fn receive(at: u64, polled: bool, mask: bool) -> (u64, u64, u64) {
    let mut cia = Cia::default();
    let mut paula = Paula::default();
    paula.intena(0xc008);
    if mask {
        assert!(cia.write(13, 0x88));
    }
    let mut ready = None;
    let mut irq = None;
    for t in 0..=at + 120 {
        paula.tick();
        if polled && t == at {
            cia.receive_serial_byte(4);
        } else if !polled && t <= at && (at - t) % 80 == 0 && (at - t) / 80 < 8 {
            pulse(&mut cia, 4u8 & (1 << ((at - t) / 80)) != 0);
        }
        cia.tick(EPhase::at(Tick(t)));
        paula.external(cia.irq(), false);
        if cia.peek(12) == Some(4) && ready.is_none() {
            ready = Some(t);
        }
        if !mask && t == at {
            assert_eq!(cia.peek(13), Some(8));
            // Late mask enable, coincident with the byte.
            assert!(cia.write(13, 0x88));
            paula.external(cia.irq(), false);
        }
        if cia.irq() && irq.is_none() {
            irq = Some(t);
        }
        if paula.level() == 2 {
            assert_eq!(paula.requests(), 8);
            return (ready.unwrap(), irq.unwrap(), t);
        }
    }
    panic!("timeout");
}

#[test]
fn equal_sdr_completions_share_one_irq_phase_at_every_residue() {
    for i in 0..E_PERIOD {
        let t = 800 + i;
        let irq = t + cia_wait(Tick(t)) + E_PERIOD;
        for polled in [false, true] {
            assert_eq!(receive(t, polled, true), (t, irq, irq + 8), "phase {i}");
            assert_eq!(receive(t, polled, false), (t, t, t + 8));
        }
    }
}

fn count_external(low: u8, control: u8) {
    let mut c = Cia::default();
    c.write(low, 32);
    c.write(low + 1, 0);
    for _ in 0..10 {
        c.tick(EPhase::Data);
    }
    c.write(control, 0x21);
    for _ in 0..10 {
        c.tick(EPhase::Data);
    }
    assert_eq!(c.peek(low), Some(32));
    for _ in 0..8 {
        pulse(&mut c, true);
        for _ in 0..10 {
            c.tick(EPhase::Data);
        }
    }
    assert_eq!(c.peek(12), Some(255));
    assert_eq!(
        c.peek(low),
        Some(24),
        "HRM App F timer counts positive CNT transitions"
    );
}

#[test]
fn tod_preserves_the_existing_phase_grid() {
    for tick in 0..160 {
        let mut c = Cia::default();
        c.write(8, 0);
        assert!(c.tod_pulse(Tick(tick)));
        let wait = (1..=480)
            .find(|_| {
                c.tick(EPhase::Between);
                c.peek(8) == Some(1)
            })
            .unwrap();
        assert_eq!((tick + wait) % 160, 120);
        if tick == 49_343_296 % 160 {
            assert_eq!(wait, 344);
        }
    }
}

#[test]
fn timer_a_cnt() {
    count_external(4, 14);
}

#[test]
fn timer_b_cnt() {
    count_external(6, 15);
}

#[test]
fn timer_a_cnt_underflows_reach_ports() {
    let mut c = Cia::default();
    let mut p = Paula::default();
    p.intena(0xc008);
    c.write(4, 3);
    c.write(5, 0);
    c.write(13, 0x81);
    c.write(14, 0x21);
    for t in 0..1800 {
        p.tick();
        if [400, 600, 800, 1000, 1200].contains(&t) {
            pulse(&mut c, true);
        }
        c.tick(EPhase::at(Tick(t)));
        p.external(c.irq(), false);
    }
    assert_eq!((c.peek(13), p.requests(), p.level()), (Some(0x81), 8, 2));
}

#[test]
fn bit_latch_and_ports_survive_ack() {
    let mut c = Cia::default();
    let mut p = Paula::default();
    p.intena(0xc008);
    c.write(13, 0x88);
    for _ in 0..8 {
        pulse(&mut c, false);
    }
    c.tick(EPhase::Sync);
    for _ in 0..2 {
        c.tick(EPhase::Data);
    }
    p.external(c.irq(), false);
    assert_eq!(c.read(13), Some(0x88));
    p.external(c.irq(), false);
    for _ in 0..8 {
        p.tick();
    }
    assert_eq!((c.irq(), p.requests(), p.level()), (false, 8, 2));
    p.intreq(8);
    assert_eq!((p.requests(), p.level()), (0, 2));
    for _ in 0..8 {
        p.tick();
    }
    assert_eq!(p.level(), 0);
}

// The bus strobe follows that tick's CIA pipeline. Pending requests
// survive destructive reads until they become observable (877cde8b).
#[test]
fn serial_mask_and_read_on_either_side_of_delivery() {
    for strobe in [63, 64, 65] {
        let mut c = Cia::default();
        c.write(13, 0x88);
        c.receive_serial_byte(4);
        for t in 0..=strobe {
            c.tick(EPhase::at(Tick(t)));
        }
        c.write(13, 8);
        if strobe < 64 {
            assert_eq!(c.read(13), Some(0));
            c.tick(EPhase::Data);
            assert_eq!(c.icr(), 8);
            assert!(!c.irq());
            c.write(13, 0x88);
        }
        assert!(c.irq());
        assert_eq!(c.read(13), Some(0x88));
        assert_eq!(c.icr(), 0);
        assert!(!c.irq());
        assert_eq!(c.sdr(), 4);
    }
}

// WinUAE 877cde8b, synthetic 6500/1 program in the keyboard-mcu suite. Apply
// every KCLK transition in order, even when a batch shares one timestamp.
// The tap records PORTS delivery. Rearm the bench between the two pulses.
#[test]
fn keyboard_mcu_edges_reach_sdr_then_ports() {
    let (mut inputs, expected): (Vec<_>, Vec<_>) =
        include_str!("../../../tools/conformance/cases/ports/keyboard-mcu.txt")
            .lines()
            .map(|line| {
                let mut fields = line.split_whitespace();
                let at = fields.next().unwrap().parse::<u64>().unwrap();
                let kind = fields.next().unwrap();
                let value = u8::from_str_radix(fields.next().unwrap(), 16).unwrap();
                (at, kind, value)
            })
            .partition(|e| matches!(e.1, "edge" | "ack"));
    let end = expected.last().unwrap().0 + E_PERIOD;
    assert_eq!(expected.len(), 6);
    assert_eq!(receive_mcu(&inputs, end), (expected.clone(), Some(0x88)));

    // Reversing only the CRA release and the two coincident transitions
    // clocks the first bit while CIA-A is still driving the port.
    let release = inputs
        .iter()
        .position(|&(_, kind, v)| kind == "ack" && v == 0)
        .unwrap();
    let batch = &mut inputs[release..release + 3];
    assert_eq!(
        batch,
        [(36264, "ack", 0), (36264, "edge", 0), (36264, "edge", 2)]
    );
    batch.rotate_left(1);
    assert_eq!(receive_mcu(&inputs, end), (expected[..3].to_vec(), Some(0)));
}

type McuEvent = (u64, &'static str, u8);

fn receive_mcu(inputs: &[McuEvent], end: u64) -> (Vec<McuEvent>, Option<u8>) {
    let mut cia = Cia::default();
    let mut paula = Paula::default();
    assert!(cia.write(13, 0x88));
    paula.intena(0xc008);
    let mut pending = inputs.iter().copied().peekable();
    let mut observed = Vec::new();
    for at in 1..=end {
        let before = (cia.sdr(), cia.irq(), paula.requests());
        paula.tick();
        while let Some((_, kind, value)) = pending.next_if(|e| e.0 == at) {
            match kind {
                "edge" => cia.serial_input(SerialPins {
                    sp: value & 1 != 0,
                    cnt: value & 2 != 0,
                }),
                "ack" => {
                    if value == 1 {
                        assert_eq!(cia.read(13), Some(0x88));
                        paula.external(false, false);
                        paula.intreq(8);
                    }
                    assert!(cia.write(14, value << 6));
                }
                _ => panic!("unknown MCU observation"),
            }
        }
        cia.tick(EPhase::at(Tick(at)));
        paula.external(cia.irq(), false);
        if cia.sdr() != before.0 {
            observed.push((at, "sdr", cia.sdr()));
        }
        if cia.irq() && !before.1 {
            observed.push((at, "irq", cia.icr() & 0x7f));
        }
        if paula.requests() != 0 && before.2 == 0 {
            assert_eq!(paula.level(), 2);
            observed.push((at, "ext", u8::try_from(paula.requests()).unwrap()));
        }
    }
    assert!(pending.next().is_none());
    (observed, cia.read(13))
}
