// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Private PAL trace. See scripts/uae/probe.inc for the reference producer.

use rumiga_core::{emulator::Emulator, memory::MemoryConfig, replay::InputRecording};
use std::io::{self, BufWriter, Write};

#[path = "uae_trace/pixels.rs"]
mod pixels;

struct Sample([u32; 29]);

fn sample(
    e: &Emulator,
    clocks: u64,
    frame: u32,
    index: u32,
    boundary: Option<rumiga_core::emulator::FieldBoundary>,
) -> Sample {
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
    let mut row = [0; 29];
    row[..13].copy_from_slice(&fields);
    row[13..].copy_from_slice(&e.cpu.dar);
    Sample(row)
}

impl Sample {
    fn write(self, out: &mut impl Write) -> io::Result<()> {
        for field in self.0 {
            out.write_all(&field.to_le_bytes())?;
        }
        Ok(())
    }

    // The 68020 fetches directly. Pair its actual IR after the step with
    // the registers saved before it, including the last step of a field.
    fn finish(mut self, e: &Emulator, out: &mut impl Write) -> io::Result<()> {
        if !e.cpu.prefetch_enabled() && e.cpu.ppc == self.0[2] {
            self.0[3] = e.cpu.ir;
        }
        self.write(out)
    }
}

fn trace_frame(
    machine: &mut Emulator,
    frame: u32,
    dispatches: &mut u32,
    out: &mut impl Write,
) -> io::Result<()> {
    let mut pending: Option<Sample> = None;
    let mut result = Ok(());
    let boundary = machine.run_frame_observed(|e, clocks| {
        if result.is_err() {
            return;
        }
        if let Some(previous) = pending.take() {
            result = previous.finish(e, out);
        }
        if e.cpu.stopped == 0 {
            pending = Some(sample(e, clocks, 0, *dispatches, None));
            *dispatches += 1;
        }
    });
    result?;
    if let Some(previous) = pending {
        previous.finish(machine, out)?;
    }
    sample(
        machine,
        machine.total_cycles,
        frame,
        *dispatches,
        Some(boundary),
    )
    .write(out)
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    let slow_ram = args.next_if(|arg| arg == "--slow-ram").is_some();
    let ntsc = args.next_if(|arg| arg == "--ntsc").is_some();
    let reference = if args.next_if(|arg| arg == "--pixels").is_some() {
        let path = args
            .next()
            .ok_or_else(|| io::Error::other("expected pixel reference"))?;
        Some(pixels::Reference::new(std::fs::File::open(path)?))
    } else {
        None
    };
    let mut config = if args.next_if(|arg| arg == "--a1200").is_some() {
        MemoryConfig::a1200()
    } else {
        MemoryConfig::a500()
    };
    if slow_ram {
        config.slow_ram_size = 512 * 1024;
    }
    if ntsc {
        config.video_standard = rumiga_core::video::VideoStandard::Ntsc;
    }
    let rom = args.next().expect("expected Kickstart path");
    let mut machine = Emulator::new(config);
    machine.load_rom(&std::fs::read(rom)?);
    if let Some(disk) = args.next() {
        machine.mount_boot_floppy(0, std::fs::read(disk)?);
    }
    if let Some(disk) = std::env::var_os("RUMIGA_HDF") {
        machine.insert_hdf(std::fs::read(disk)?);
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
    run_replay(&mut machine, fields, reference)?;
    if let Some(path) = std::env::var_os("RUMIGA_HDF_RESULT") {
        let ide = machine.memory.ide.borrow();
        let disk = ide
            .disk_data
            .as_ref()
            .ok_or_else(|| io::Error::other("expected RUMIGA_HDF"))?;
        // Never overwrite the source image.
        std::fs::File::create_new(path)?.write_all(disk)?;
    }
    Ok(())
}

fn run_replay(
    machine: &mut Emulator,
    fields: u32,
    mut reference: Option<pixels::Reference<std::fs::File>>,
) -> io::Result<()> {
    let mut out = BufWriter::new(io::stdout().lock());
    let mut audio = std::env::var_os("RUMIGA_AUDIO")
        .map(|path| std::fs::File::create(path).map(BufWriter::new))
        .transpose()?;
    let mut dispatches = 0;
    let mut row = None;
    for frame in 1..=fields {
        if let Some(pixels) = &mut reference {
            machine.run_frame();
            // The reference notices the end of interlace one field late.
            row = machine.interlaced_row().or(row);
            let picture = pixels::Picture {
                first_line: machine.raster().first_visible_line(),
                screen: machine.framebuffer(),
                row,
            };
            pixels.compare(frame, &picture, &mut out)?;
        } else if audio.is_some() {
            machine.run_frame();
        } else {
            trace_frame(machine, frame, &mut dispatches, &mut out)?;
        }
        if let Some(audio) = &mut audio {
            write_audio(machine, audio)?;
        }
        if let Some(image) = std::env::var_os(format!("RUMIGA_DF0_AT_{frame}")) {
            if image.is_empty() {
                drop(machine.eject_floppy(0));
            } else {
                machine.insert_floppy(0, std::fs::read(image)?);
            }
        }
    }
    if let Some(pixels) = reference {
        pixels.finish()?;
    }
    if let Some(mut audio) = audio {
        audio.flush()?;
    }
    out.flush()
}

// Same rows as scripts/uae/audio.inc. Later edges belong to the next frame.
fn write_audio(machine: &Emulator, out: &mut impl Write) -> io::Result<()> {
    for edge in &machine.audio.log.edges {
        if edge.clock < machine.total_cycles {
            let clock = u32::try_from(edge.clock).map_err(io::Error::other)?;
            let level = edge.level;
            out.write_all(&clock.to_le_bytes())?;
            out.write_all(&[
                edge.channel,
                level.sample.cast_unsigned(),
                level.volume,
                level.output_volume,
            ])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_fetch_pairs_each_opcode_with_its_own_pre_step_state() {
        let mut machine = Emulator::new(MemoryConfig::a1200());
        machine.memory.overlay = false;
        machine.cpu.pc = 0x100;
        machine.cpu.set_sr(0x2700);
        machine.memory.chip_ram_mut()[0x100..0x106].copy_from_slice(&[
            0x70, 0x07, // MOVEQ #7,D0
            0x4e, 0x72, 0x27, 0x00, // STOP #$2700
        ]);
        let mut bytes = Vec::new();
        let mut count = 0;
        trace_frame(&mut machine, 1, &mut count, &mut bytes).unwrap();
        assert_eq!(count, 2);
        let (words, tail) = bytes.as_chunks::<4>();
        assert!(tail.is_empty());
        let rows: Vec<_> = words.iter().copied().map(u32::from_le_bytes).collect();
        assert_eq!(rows.len(), 3 * 29);
        assert_eq!(&rows[..5], &[0, 0, 0x100, 0x7007, 0x2700]);
        assert_eq!(rows[13], 0);
        assert_eq!(&rows[29..34], &[0, 1, 0x102, 0x4e72, 0x2700]);
        assert_eq!(rows[29 + 13], 7);
        assert_eq!(&rows[58..60], &[1, 2]);
    }
}
