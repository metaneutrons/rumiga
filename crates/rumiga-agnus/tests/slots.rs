// PAL OCS, no display DMA. See WinUAE 877cde8b custom.cpp generate_dmal,
// do_cck and generate_copper, and FS-UAE 3.2.35 copper_cant_read2.
// Coordinates below are chip bus slots, not the raw internal Agnus counter.
use rumiga_agnus::{Owner, Pal};
use rumiga_signals::Tick;
#[test]
fn refresh_and_copper_preempt_a_waiting_cpu() {
    let owner = |h: u64, copper| Pal::owner(Tick(h * 8), copper);
    for h in [1, 3, 5, 228] {
        assert_eq!(owner(h, true), Owner::Refresh);
    }
    for h in [0, 2, 4, 6, 222, 225, 227] {
        assert_eq!(owner(h, true), Owner::Copper);
    }
    assert_eq!(owner(224, true), Owner::Dummy);
    assert_eq!(owner(224, false), Owner::Cpu);
    assert_eq!(owner(7, true), Owner::Cpu);
}
#[test]
fn a_grant_completes_even_when_refresh_owns_the_next_address_phase() {
    let mut bus = Pal::default();
    assert_eq!(bus.offer(Tick(224 * 8), true), Some(Owner::Dummy));
    assert_eq!(bus.offer(Tick(225 * 8), true), Some(Owner::Copper));
    assert_eq!(bus.pending(), Some(Tick(226 * 8)));
    assert_eq!(bus.offer(Tick(226 * 8), false), Some(Owner::Strobe));
    assert_eq!(bus.pending(), None);
    assert_eq!(bus.completed(), 1);
}

#[test]
fn reservations_reject_repeated_and_unrepresentable_slots_atomically() {
    let mut bus = Pal::default();
    assert_eq!(bus.offer(Tick(0), true), Some(Owner::Copper));
    for at in [0, 1, 7] {
        assert_eq!(bus.offer(Tick(at), false), None);
        assert_eq!(bus.pending(), Some(Tick(8)));
    }
    let last = Tick(u64::MAX - 7);
    assert_eq!(Pal::owner(last, true), Owner::Copper);
    assert_eq!(bus.offer(last, true), None);
    assert_eq!(bus.pending(), Some(Tick(8)));
    assert_eq!(bus.completed(), 0);
    assert_eq!(bus.offer(Tick(8), false), Some(Owner::Refresh));
    assert_eq!(bus.offer(Tick(0), false), None);
}

// OCS PAL, WinUAE 877cde8b get_strobe_reg, LOF=0. Only the wrapped
// field has equalization strobes, with a final STRVBL on line 25.
#[test]
fn reset_and_wrapped_fields_drive_distinct_strobe_sequences() {
    use rumiga_agnus::Raster;
    use rumiga_signals::LineStrobe::{Equalization, Horizontal, VerticalBlank};
    let mut raster = Raster::default();
    let mut strobes = Vec::new();
    for at in (8..=564_800 + 26 * 1816).step_by(8) {
        if let Some(signal) = raster.clock(Tick(at)) {
            assert_eq!(at, 24 + strobes.len() as u64 * 1816);
            strobes.push(signal);
        }
    }
    assert_eq!(&strobes[..24], &[Horizontal; 24]);
    assert_eq!(strobes[24], VerticalBlank);
    assert_eq!(&strobes[25..311], &[Horizontal; 286]);
    assert_eq!(strobes[311], VerticalBlank);
    assert_eq!(&strobes[312..320], &[Equalization; 8]);
    assert_eq!(&strobes[320..337], &[VerticalBlank; 17]);
    assert_eq!(strobes[337], Horizontal);
}
