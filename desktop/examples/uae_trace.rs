// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Private PAL trace. See scripts/fsuae/probe.inc for the reference producer.

use rumiga_core::{emulator::Emulator, memory::MemoryConfig, replay::InputRecording};
use std::io::{self, BufWriter, Write};

fn record(
    out: &mut impl Write,
    e: &Emulator,
    clocks: u64,
    frame: u32,
    index: u32,
    boundary: Option<rumiga_core::emulator::FieldBoundary>,
) -> io::Result<()> {
    // At reset or after a pipeline flush there may be no prefetched opcode.
    // Avoid an extra bus read, especially when PC points into device space.
    let opcode = if e.cpu.prefetch_count == 0 {
        u32::MAX
    } else {
        u32::from(e.cpu.prefetch_queue[0])
    };
    let mut fields = [
        frame,
        index,
        e.cpu.pc,
        opcode,
        e.cpu.get_sr().into(),
        u32::try_from(clocks).expect("trace clocks fit in u32"),
        e.chipset.vpos.into(),
        e.chipset.intena.into(),
        e.chipset.intreq.into(),
        e.chipset.dmacon.into(),
        e.copper.cop1lc,
        e.copper.cop2lc,
        e.copper.pc,
    ];
    if let Some(edge) = boundary {
        fields[7] = edge.intena.into();
        fields[8] = edge.intreq.into();
        fields[9] = edge.dmacon.into();
        fields[10..12].copy_from_slice(&edge.lists);
        fields[12] = edge.copper_pc;
    }
    for field in fields.into_iter().chain(e.cpu.dar) {
        out.write_all(&field.to_le_bytes())?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let config = if args.peek().is_some_and(|arg| arg == "--a1200") {
        args.next();
        MemoryConfig::a1200()
    } else {
        MemoryConfig::a500()
    };
    let rom = args.next().expect("expected Kickstart path");
    let mut machine = Emulator::new(config);
    machine.load_rom(&std::fs::read(rom)?);
    if let Some(disk) = args.next() {
        machine.mount_boot_floppy(0, std::fs::read(disk)?);
    }
    let fields = std::env::var("RUMIGA_FIELDS")
        .map_or(Ok(1200), |value| value.parse::<u32>())
        .map_err(io::Error::other)?;
    if let Some(input) = std::env::var_os("RUMIGA_MOUSE_INPUT") {
        let replay = InputRecording::parse(&std::fs::read_to_string(input)?)
            .map_err(|error| io::Error::other(error.to_string()))?;
        if replay
            .last_frame()
            .is_none_or(|last| last >= u64::from(fields))
        {
            return Err(io::Error::other("expected input within the trace"));
        }
        machine.attach_input_replay(replay);
    }
    let mut out = BufWriter::new(io::stdout().lock());
    let mut dispatches = 0;
    for frame in 1..=fields {
        let mut result = Ok(());
        let boundary = machine.run_frame_observed(|e, clocks| {
            if e.cpu.stopped == 0 {
                if result.is_ok() {
                    result = record(&mut out, e, clocks, 0, dispatches, None);
                }
                dispatches += 1;
            }
        });
        result?;
        record(
            &mut out,
            &machine,
            machine.total_cycles,
            frame,
            dispatches,
            Some(boundary),
        )?;
    }
    out.flush()
}
