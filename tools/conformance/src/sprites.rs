//! OCS sprite bus stages and guest-visible CLXDAT reads.

/// # Panics
/// Every synthetic ROM needs a case name.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../roms/sprites.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
}

/// # Panics
/// The program must reach its terminal branch.
#[must_use]
pub fn observe(program: &str) -> (Vec<String>, Vec<String>) {
    let mut bus = Vec::new();
    let rows = crate::pal::dma(&crate::bitplanes::image(program), |trace, mut before| {
        for &(at, pins) in trace.changes() {
            let stage = pins.sprites;
            if let Some(reg) = stage.selected
                && before.sprites.selected != stage.selected
            {
                bus.push(format!("{} select {reg:x} 0 0", at.0));
            }
            if let Some(grant) = stage.grant
                && before.sprites.grant != stage.grant
            {
                bus.push(format!(
                    "{} grant {:x} {:x} 0",
                    at.0, grant.reg, grant.address
                ));
            }
            if let Some(fetch) = stage.fetch
                && before.sprites.fetch != stage.fetch
            {
                bus.push(format!(
                    "{} fetch {:x} {:x} {:x}",
                    at.0, fetch.grant.reg, fetch.grant.address, fetch.data
                ));
            }
            before = pins;
        }
    });
    (rows, bus)
}
