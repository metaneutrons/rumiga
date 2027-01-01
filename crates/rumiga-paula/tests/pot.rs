// PAL digital inputs, WinUAE 877cde8b inputdevice.cpp cap_check.
use rumiga_paula::Paula;

#[test]
fn only_line_pulses_advance_input_counters() {
    let mut chip = Paula::default();
    chip.potgo(1);
    for line in 1..8 {
        chip.pot_sample(2, 3, true);
        for _ in 0..8 {
            chip.pot_sample(2, 3, false);
            assert_eq!(chip.potdat(false), 0x101 * line);
        }
    }
    chip.pot_sample(2, 3, true);
    assert_eq!(chip.potdat(false), 0);
    for _ in 0..110 {
        chip.pot_sample(2, 3, true);
    }
    assert_eq!(chip.potgor(), 0x100);
    assert_eq!(chip.potdat(false), 0x6e0a);
    assert_eq!(chip.potdat(true), 0x6e6e);
    for _ in 0..146 {
        chip.pot_sample(2, 3, true);
    }
    assert_eq!(chip.potdat(true), 0);
    assert_eq!(chip.potdat(false), 10);
}

#[test]
fn grounding_overrides_a_driven_pin() {
    let mut chip = Paula::default();
    chip.potgo(0xff00);
    chip.pot_sample(0, 0, false);
    assert_eq!(chip.potgor(), 0x5500);
    chip.pot_sample(9, 0, true);
    assert_eq!(chip.potgor(), 0x1400);
    assert_eq!(chip.potdat(false), 1);
    assert_eq!(chip.potdat(true), 0x100);
    chip.potgo(0xaa00);
    for _ in 0..2 {
        chip.pot_sample(0, 0, true);
    }
    assert_eq!(chip.potgor(), 0);
}
