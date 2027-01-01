//! CPU-programmed PAL OCS lists, with no supplied bus grants.
use rumiga_core::{A500, KIB, MachineController, Prepared};

/// # Panics
/// Every list must include the program following its name.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../roms/copper.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
}

/// # Panics
/// Requires a decimal NOP count and hexadecimal guest words.
#[must_use]
pub fn image(program: &str) -> Vec<u8> {
    let (pad, words) = program.split_once(' ').unwrap();
    crate::rom(
        0xfc_0008,
        &format!("{words} {}60fe", "4e71 ".repeat(pad.parse().unwrap())),
    )
}

/// # Panics
/// Requires a valid synthetic list loader and a terminating branch.
#[must_use]
pub fn observe(program: &str) -> (Vec<String>, Vec<String>) {
    let image = image(program);
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    let mut bus = Vec::new();
    let rows = crate::pal::run(&mut c, &image, None, |trace, mut before| {
        for &(at, pins) in trace.changes() {
            if let Some(beat) = pins.copper
                && before.copper != pins.copper
            {
                bus.push(format!("{} read {:x}", at.0, beat.address));
                bus.push(format!("{} data {:x}", at.0, beat.data));
                if let Some((reg, data)) = beat.write {
                    bus.push(format!(
                        "{} move {:x}",
                        at.0,
                        (u32::from(reg) << 16) | u32::from(data)
                    ));
                }
            }
            if let Some(address) = pins.copper_address
                && pins.copper_address != before.copper_address
            {
                bus.push(format!("{} grant {address:x}", at.0));
            }
            before = pins;
        }
    });
    (rows, bus)
}
