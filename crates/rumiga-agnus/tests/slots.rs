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
