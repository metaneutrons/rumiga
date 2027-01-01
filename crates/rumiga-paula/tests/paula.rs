// WinUAE 877cde8b custom.cpp intlev, INTREQ_INT, disk.cpp DSKDAT/DSKDATR.
use rumiga_paula::{EXTER, PORTS, Paula};

fn wait(p: &mut Paula, ticks: u8) {
    for _ in 0..ticks {
        p.tick();
    }
}

#[test]
fn masks_priority_and_pin_delay() {
    let mut p = Paula::default();
    p.intena(0xbfff);
    wait(&mut p, 8);
    p.intreq(0xbfff);
    wait(&mut p, 8);
    assert_eq!(p.level(), 0);
    p.intena(0xc000);
    wait(&mut p, 7);
    assert_eq!(p.level(), 0);
    p.tick();
    for (level, clear) in [
        (6, EXTER),
        (5, 0x1800),
        (4, 0x0780),
        (3, 0x0070),
        (2, PORTS),
        (1, 7),
    ] {
        assert_eq!(p.level(), level);
        p.intreq(clear);
        wait(&mut p, 8);
    }
    assert_eq!(p.level(), 0);
    assert_eq!(p.requests(), 0);
    assert_eq!(p.enabled(), 0x7fff);
}
#[test]
fn clearing_paula_does_not_clear_a_held_external_source() {
    let mut p = Paula::default();
    p.intena(0xe008);
    p.external(true, true);
    wait(&mut p, 7);
    assert_eq!(p.requests(), 0);
    p.tick();
    assert_eq!(p.level(), 6);
    p.external(true, false);
    p.intreq(PORTS | EXTER);
    assert_eq!(p.requests(), 0);
    wait(&mut p, 8);
    assert_eq!(p.requests(), PORTS);
    assert_eq!(p.level(), 2);
    p.external(false, false);
    p.intreq(PORTS);
    wait(&mut p, 8);
    assert_eq!(p.level(), 0);
}

#[test]
fn fifo_only_retires_words_on_accept() {
    let mut p = Paula::default();
    assert_eq!(p.take_word(), None);
    for value in [11, 22, 33] {
        assert!(p.offer_word(value));
    }
    assert!(!p.offer_word(44));
    assert_eq!(p.front(), Some(11));
    assert_eq!(p.take_word(), Some(11));
    assert!(p.offer_word(44));
    for v in [22, 33, 44] {
        assert_eq!(p.take_word(), Some(v));
    }
    assert_eq!(p.take_word(), None);
}

#[test]
fn idle_serial_and_audio_registers() {
    let mut p = Paula::default();
    assert_eq!(Paula::idle_serdatr(), 0x3800);
    p.serper(0x0174);
    assert_eq!(p.serial_format(), (373, 8));
    p.serper(0x8002);
    assert_eq!(p.serial_format(), (3, 9));
    for (n, (period, volume)) in [(1, 0), (256, 63), (0, 65), (0xffff, 0xff80)]
        .into_iter()
        .enumerate()
    {
        p.audio_period(n, period);
        p.audio_volume(n, volume);
    }
    assert_eq!(p.audio_periods(), [1, 256, 0, 65535]);
    assert_eq!(p.audio_volumes(), [0, 63, 64, 0]);
    assert_eq!(p.requests(), 0);
}
