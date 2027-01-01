use rumiga_core::{A500, Error, KIB, MachineConfig};

#[test]
fn the_two_populations_only_differ_in_slow_ram() {
    let [stock, expanded] = A500.map(|c| c.resolve().unwrap());
    assert_eq!(stock.chip_bytes(), 512 * KIB);
    assert_eq!(stock.chip_bytes(), expanded.chip_bytes());
    assert_eq!(stock.ram_bytes(), 512 * KIB);
    assert_eq!(expanded.ram_bytes(), 1024 * KIB);
    assert_eq!(expanded.rom_bytes(), 256 * KIB);
    assert_eq!(
        MachineConfig { slow_kib: 256 }.resolve(),
        Err(Error::UnsupportedExpansion)
    );
}
