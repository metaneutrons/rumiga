// WinUAE 877cde8b, inputdevice.cpp joymousecounter and JOYTEST.
use rumiga_denise::Denise;
#[test]
fn independent_axes_wrap_and_preset_preserves_phase() {
    let mut chip = Denise::default();
    chip.motion(false, -1, 257);
    chip.motion(true, 258, -258);
    assert_eq!(chip.joydat(false), 0x01ff);
    assert_eq!(chip.joydat(true), 0xfe02);
    assert!(chip.write(0x036, 0xabcd));
    assert_eq!(chip.joydat(false), 0xa9cf);
    assert_eq!(chip.joydat(true), 0xaace);
    chip.motion(false, 1, 0);
    assert_eq!(chip.joydat(false), 0xa9d0);
}

#[test]
fn direction_order_survives_a_diagonal() {
    let mut chip = Denise::default();
    chip.directions(true, [false, false, false, true]);
    assert_eq!(chip.joydat(true), 0xff);
    chip.directions(true, [false, true, false, true]);
    assert_eq!(chip.joydat(true), 0xfe);
    chip.directions(true, [false, true, false, false]);
    assert_eq!(chip.joydat(true), 0xfd);
    chip.directions(true, [false; 4]);
    assert_eq!(chip.joydat(true), 0xfc);
    // Retrace the 0 -> 3 transition. Releasing must restore the carry.
    chip.directions(true, [false, false, false, true]);
    assert_eq!(chip.joydat(true), 0xfb);
    chip.directions(true, [false; 4]);
    assert_eq!(chip.joydat(true), 0xfc);
    assert_eq!(chip.joydat(false), 0);
}
