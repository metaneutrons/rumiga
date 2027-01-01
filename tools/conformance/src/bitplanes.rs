//! Cold 68000 programs with a NOP span between setup and the final bus accesses.

/// # Panics
/// Each fixture must start with a name.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../roms/bitplanes.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
}

/// # Panics
/// Requires a decimal NOP count and two sequences of guest words.
#[must_use]
pub fn image(program: &str) -> Vec<u8> {
    let (pad, words) = program.split_once(' ').unwrap();
    let (head, tail) = words.split_once(" / ").unwrap();
    crate::rom(
        0xfc_0008,
        &format!("{head} {}{tail} 60fe", "4e71 ".repeat(pad.parse().unwrap())),
    )
}

/// # Panics
/// The program must reach its terminal branch.
#[must_use]
pub fn observe(program: &str) -> (Vec<String>, Vec<String>) {
    let mut bus = Vec::new();
    let rows = crate::pal::dma(&image(program), |trace, mut before| {
        for &(at, pins) in trace.changes() {
            let planes = pins.bitplanes;
            if let Some(grant) = planes.grant
                && before.bitplanes.grant != planes.grant
            {
                bus.push(format!(
                    "{} grant {:x} {:x} {:x}",
                    at.0,
                    grant.plane,
                    grant.address,
                    grant.modulo.cast_unsigned()
                ));
            }
            if let Some(fetch) = planes.fetch
                && before.bitplanes.fetch != planes.fetch
            {
                bus.push(format!(
                    "{} fetch {:x} {:x} {:x}",
                    at.0, fetch.plane, fetch.address, fetch.data
                ));
            }
            if let Some((reg, data)) = pins.copper.and_then(|beat| beat.write)
                && before.copper != pins.copper
            {
                bus.push(format!("{} move {reg:x} {data:x}", at.0));
            }
            if let Some(beat) = pins.blitter
                && beat.is_write()
                && before.blitter != pins.blitter
            {
                bus.push(format!("{} D {:x} {:x}", at.0, beat.address, beat.data));
            }
            if let Some(selection) = planes.selected
                && before.bitplanes.selected != planes.selected
            {
                bus.push(format!(
                    "{} select {:x} {:x}",
                    at.0,
                    selection.plane,
                    u8::from(selection.modulo)
                ));
            }
            before = pins;
        }
    });
    (rows, bus)
}
