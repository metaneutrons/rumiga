//! 68000-programmed blits on the PAL A500.

/// # Panics
/// Every program needs a name and a sequence of hex words.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../roms/blitter.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
}

/// # Panics
/// Requires a cold-start program reaching its final branch.
#[must_use]
pub fn observe(program: &str) -> (Vec<String>, Vec<String>) {
    let image = crate::rom(0xfc_0008, &format!("{program} 60fe"));
    let mut bus = Vec::new();
    let rows = crate::pal::dma(&image, |trace, mut before| {
        for &(at, pins) in trace.changes() {
            if let Some(beat) = pins.blitter
                && before.blitter != pins.blitter
            {
                bus.push(format!(
                    "{} {:?} {:x} {:x}",
                    at.0, beat.channel, beat.address, beat.data
                ));
            }
            let status = |p: rumiga_core::PinsView| p.blit_status | (p.intreq & 0x40);
            if status(pins) != status(before) {
                bus.push(format!("{} pins {:x}", at.0, status(pins)));
            }
            before = pins;
        }
    });
    (rows, bus)
}
