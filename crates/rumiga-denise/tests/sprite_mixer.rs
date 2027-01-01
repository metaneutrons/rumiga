// PAL OCS. WinUAE 877cde8b drawing.cpp sprwrite, denise_sprite_colour,
// denise_collide_sprites. Raw RGB pins, two dots per sprite bit.
use rumiga_denise::Denise;

fn display() -> Denise {
    let mut d = Denise::default();
    for (reg, value) in [
        (0x8e, 0x81),
        (0x90, 0xc1),
        (0x100, 0x1200),
        (0x1a2, 0xf00),
        (0x1a4, 0x0f0),
        (0x1a6, 0x00f),
        (0x140, 0x4a),
        (0x142, 0),
        (0x098, 0x41),
    ] {
        assert!(d.write(reg, value));
    }
    for dot in 0..252 {
        let _ = d.clock(dot);
    }
    assert!(d.write(0x110, 0));
    d
}

#[test]
fn data_arms_control_disarms_and_the_shift_is_independent_of_the_holding_words() {
    for armed in [false, true] {
        let mut d = display();
        assert!(d.write(0x144, 0xc000));
        if !armed {
            assert!(d.write(0x142, 0));
        }
        assert!(d.write(0x146, 0x6000));
        for dot in 252..330 {
            if dot == 300 {
                assert!(d.write(0x144, 0));
                assert!(d.write(0x146, 0));
            }
            let rgb = match (armed, dot) {
                (true, 298 | 299) => 0xf00,
                (true, 300 | 301) => 0x00f,
                (true, 302 | 303) => 0x0f0,
                _ => 0,
            };
            assert_eq!(d.clock(dot), rgb, "dot {dot}");
        }
    }
}

#[test]
fn acknowledge_clears_the_latch_but_a_later_pixel_can_reassert_it() {
    let mut d = display();
    for (reg, value) in [(0x144, 0x8001), (0x150, 0x4a), (0x154, 0x8001)] {
        assert!(d.write(reg, value));
    }
    for dot in 252..330 {
        let _ = d.clock(dot);
        if matches!(dot, 297 | 299 | 327 | 329) {
            let expected = if dot == 299 || dot == 329 {
                0x8260
            } else {
                0x8000
            };
            assert_eq!(d.read_collisions(), expected);
            assert_eq!(d.read_collisions(), 0x8000);
        }
    }
}

// The odd position comparator loads the word before the next CCK strobe.
// A write at that strobe must not change the first bit reaching the mixer.
#[test]
fn the_comparator_samples_before_the_following_palette_lookup() {
    let mut chip = display();
    assert!(chip.write(0x142, 1));
    assert!(chip.write(0x144, 0x8000));
    for dot in 252..300 {
        assert_eq!(chip.clock(dot), 0);
    }
    assert!(chip.write(0x144, 0));
    assert!(chip.write(0x1a2, 0x123));
    assert_eq!(chip.clock(300), 0x123);
    assert_eq!(chip.clock(301), 0x123);
    assert_eq!(chip.clock(302), 0);
}
