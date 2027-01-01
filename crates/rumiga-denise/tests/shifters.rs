// PAL OCS. WinUAE 877cde8b drawing.cpp bpldat_docopy, expand_drga_early
// and BPLCON1 comparators. Isolate input strobes from the Agnus schedule.
use rumiga_denise::Denise;

fn setup(mode: u16, scroll: u16) -> Denise {
    let mut chip = Denise::default();
    for (reg, value) in [
        (0x8e, 0x2c70),
        (0x90, 0x81c1),
        (0x100, mode),
        (0x102, scroll),
        (0x180, 0xf123),
        (0x182, 0xf00),
        (0x184, 0x0f0),
        (0x186, 0x00f),
    ] {
        assert!(chip.write(reg, value));
    }
    for dot in 0..252 {
        assert_eq!(chip.clock(dot), 0x123);
    }
    chip
}

#[test]
fn first_plane_freezes_both_parities_until_their_separate_load_edges() {
    let mut chip = setup(0x2200, 0x10);
    assert!(chip.write(0x112, 0x8000));
    assert!(chip.write(0x110, 0x8001));
    for dot in 252..258 {
        if dot == 256 {
            assert!(chip.write(0x112, 0));
        }
        assert_eq!(chip.clock(dot), 0x123);
    }
    for dot in 258..292 {
        let expected = match dot {
            258 | 259 | 288 | 289 => 0xf00,
            260 | 261 => 0x0f0,
            _ => 0x123,
        };
        assert_eq!(chip.clock(dot), expected, "{dot}");
    }
}

#[test]
fn color_lookup_happens_during_output_and_does_not_modify_plane_data() {
    let mut chip = setup(0x1200, 0);
    for reg in [0x10a, 0x111, 0x11c, 0x181, 0x1c0] {
        assert!(!chip.write(reg, 0xffff));
    }
    assert!(chip.write(0x110, 0xffff));
    for dot in 252..292 {
        if dot == 264 {
            assert!(chip.write(0x182, 0x8bcd));
        }
        let expected = match dot {
            258..264 => 0xf00,
            264..290 => 0xbcd,
            _ => 0x123,
        };
        assert_eq!(chip.clock(dot), expected, "{dot}");
    }
}

#[test]
fn invalid_hires_count_cannot_display_cpu_written_data() {
    let mut chip = setup(0xd200, 0);
    assert!(chip.write(0x110, 0xffff));
    for dot in 252..320 {
        assert_eq!(chip.clock(dot), 0x123);
    }
}
