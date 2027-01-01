// WinUAE 877cde8b, memory.cpp map_overlay and map_banks for kickmem and bogomem.
//! PAL OCS, non-JIT, 24-bit, 512 KiB chip, 256 KiB ROM, no bogo aliasing.
use rumiga_gary::{
    Select::{Chip, Custom, LocalCustom, Rom, Slow},
    decode,
};
#[test]
fn overlay_aliases_and_external_pins() {
    for base in [0, 0x08_0000, 0x10_0000, 0x18_0000] {
        assert_eq!(decode(base + 2, true, false), Some(Rom(2)));
        assert_eq!(decode(base + 2, false, false), Some(Chip(2)));
    }
    for base in [0xf8_0000, 0xfc_0000, 0x1fc_0000] {
        assert_eq!(decode(base + 0x34, false, false), Some(Rom(0x34)));
    }
    assert_eq!(decode(0x20_0000, false, false), None);
}
#[test]
fn the_expansion_has_its_own_select() {
    assert_eq!(decode(0xc0_0000, false, false), Some(LocalCustom(0)));
    assert_eq!(decode(0xc3_f09a, false, false), Some(LocalCustom(0x9a)));
    assert_eq!(decode(0xd7_f09a, false, true), Some(Custom(0x9a)));
    for address in [0xd8_0000, 0xdc_0000, 0xdd_fffe] {
        assert_eq!(
            decode(address, false, true),
            Some(rumiga_gary::Select::VacantChipBus)
        );
    }
    assert_eq!(decode(0xc0_0000, false, true), Some(Slow(0)));
    assert_eq!(decode(0xc7_fffe, true, true), Some(Slow(0x7fffe)));
    assert_eq!(decode(0xc8_0000, true, true), Some(LocalCustom(0)));
}

#[test]
fn cia_qualification_and_byte_selects() {
    use rumiga_gary::{Select, cia_wait};
    assert_eq!(decode(0xbf_ed01, true, false), Some(Select::CiaA(13)));
    assert_eq!(decode(0xbf_df00, false, false), Some(Select::CiaB(15)));
    assert_eq!(decode(0xdf_f09a, false, false), Some(Select::Custom(0x9a)));
    assert_eq!(decode(0xbf_f000, true, false), None);
    for (tick, wait) in [(7, 17), (8, 16), (9, 55), (40, 24), (9680, 24)] {
        assert_eq!(cia_wait(rumiga_signals::Tick(tick)), wait);
    }
}
