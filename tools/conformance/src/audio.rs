//! Paula channels driven by the 68000 and by Agnus. Changes within a tick
//! are sorted by name because no external pin orders them.

/// # Panics
/// Every program needs a name and a sequence of hex words.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../roms/audio.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
}

/// Order by tick, then by the event text.
pub fn sort(events: &mut [String]) {
    events.sort_by_cached_key(|line| {
        let (at, event) = line.split_once(' ').unwrap_or((line, ""));
        (at.parse::<u64>().unwrap_or(0), event.to_owned())
    });
}

/// # Panics
/// Requires a cold-start program reaching its final branch.
#[must_use]
pub fn observe(program: &str) -> (Vec<String>, Vec<String>) {
    const IRQ: u16 = 0x780;
    let image = crate::pal::program(program.split_whitespace());
    let mut bus = Vec::new();
    let rows = crate::pal::dma(&image, |trace, mut before| {
        for &(at, pins) in trace.changes() {
            if let Some(beat) = pins.audio.grant
                && before.audio.grant != pins.audio.grant
            {
                bus.push(format!(
                    "{} grant {} {:x}",
                    at.0, beat.channel, beat.address
                ));
            }
            if let Some(beat) = pins.audio.fetch
                && before.audio.fetch != pins.audio.fetch
            {
                bus.push(format!(
                    "{} fetch {} {:x}",
                    at.0, beat.channel, beat.address
                ));
            }
            let raised = pins.intreq & !before.intreq & IRQ;
            if raised != 0 {
                bus.push(format!("{} irq {raised:x}", at.0));
            }
            for (n, (old, new)) in before.levels.iter().zip(pins.levels).enumerate() {
                if *old != new {
                    bus.push(format!(
                        "{} level {n} {:x} {}",
                        at.0,
                        new.sample.cast_unsigned(),
                        new.volume
                    ));
                }
            }
            before = pins;
        }
    });
    sort(&mut bus);
    (rows, bus)
}
