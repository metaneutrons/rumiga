// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Private A500 PAL trace. See scripts/fsuae/probe.inc for the reference producer.

use rumiga_core::{emulator::Emulator, memory::MemoryConfig};
use std::io::{self, BufWriter, Write};

fn record(
    out: &mut impl Write,
    e: &Emulator,
    clocks: u64,
    frame: u32,
    index: u32,
) -> io::Result<()> {
    // At reset or after a pipeline flush there may be no prefetched opcode.
    // Avoid an extra bus read, especially when PC points into device space.
    let opcode = if e.cpu.prefetch_count == 0 {
        u32::MAX
    } else {
        u32::from(e.cpu.prefetch_queue[0])
    };
    let fields = [
        frame,
        index,
        e.cpu.pc,
        opcode,
        e.cpu.get_sr().into(),
        u32::try_from(clocks).expect("1200 PAL frames fit in u32"),
        e.chipset.vpos.into(),
        e.chipset.intena.into(),
        e.chipset.intreq.into(),
        e.chipset.dmacon.into(),
        e.copper.cop1lc,
        e.copper.cop2lc,
        e.copper.pc,
    ];
    for field in fields.into_iter().chain(e.cpu.dar) {
        out.write_all(&field.to_le_bytes())?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let rom = std::env::args_os()
        .nth(1)
        .expect("expected Kickstart 1.3 path");
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.load_rom(&std::fs::read(rom)?);
    let mut out = BufWriter::new(io::stdout().lock());
    let mut dispatches = 0;
    for frame in 1..=1200 {
        let mut result = Ok(());
        machine.run_frame_observed(|e, clocks| {
            if e.cpu.stopped == 0 {
                if dispatches < 1_300_000 && result.is_ok() {
                    result = record(&mut out, e, clocks, 0, dispatches);
                }
                dispatches += 1;
            }
        });
        result?;
        record(&mut out, &machine, machine.total_cycles, frame, dispatches)?;
    }
    out.flush()
}
