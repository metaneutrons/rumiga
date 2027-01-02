//! Private PAL A500 cold start. The host runner checks ROM identity and
//! supplies an exclusive master tick limit from the reference field markers.
use rumiga_conformance::ports::recording;
use rumiga_core::{
    A500, GamePort, KIB, MachineController, PortInput, Prepared,
    probe::{Model, Probe, Trace},
};

use std::{
    io::{BufWriter, Write},
    path::Path,
};

fn save(
    path: &Path,
    video: &rumiga_conformance::denise::Capture,
    number: u64,
) -> Result<(), String> {
    let (n, dots) = video.latest();
    if n != number || n == 0 {
        return Err(format!("expected window {number}, last complete {n}"));
    }
    let mut bytes = n.to_le_bytes().to_vec();
    bytes.extend(dots.iter().flat_map(|dot| dot.to_le_bytes()));
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}

#[derive(Default)]
struct Replay {
    field: u64,
    dma: u64,
    active: bool,
    address: u32,
    pending_read: Option<(u32, u16)>,
    writes: Option<BufWriter<std::fs::File>>,
    inputs: std::collections::VecDeque<(u64, PortInput)>,
    points: std::collections::VecDeque<u64>,
}

impl Replay {
    fn load(&mut self, args: &mut impl Iterator<Item = std::ffi::OsString>) -> Result<(), String> {
        self.inputs = recording(
            &std::fs::read_to_string(args.next().ok_or("missing input")?)
                .map_err(|e| e.to_string())?,
        )?
        .into();
        self.points = args
            .next()
            .ok_or("missing checkpoints")?
            .to_str()
            .ok_or("invalid checkpoints")?
            .split(',')
            .map(str::parse::<u64>)
            .collect::<Result<_, _>>()
            .map_err(|_| "bad checkpoint")?;
        Ok(())
    }

    fn finish(
        mut self,
        video: &rumiga_conformance::denise::Capture,
        path: Option<&Path>,
    ) -> Result<(), String> {
        if !self.points.is_empty() || !self.inputs.is_empty() {
            return Err("unreached checkpoint or input".into());
        }
        if let Some(path) = path {
            save(path, video, video.latest().0)?;
            if let Some(log) = self.writes.as_mut() {
                log.flush().map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn schedule(&mut self, board: &mut MachineController<'_>) -> Result<(), String> {
        if self
            .inputs
            .front()
            .is_some_and(|(n, _)| *n == self.field + 1)
            && let Some((_, event)) = self.inputs.pop_front()
        {
            board
                .schedule_port_at_wrap(board.generation(), GamePort::Zero, event)
                .map_err(|e| format!("{e:?}"))?;
        }
        Ok(())
    }

    fn observe_dma(
        &mut self,
        board: &MachineController<'_>,
        changes: &[(rumiga_core::Tick, rumiga_core::PinsView)],
        limit: u64,
    ) -> Result<(), String> {
        for (t, p) in changes {
            // The final video crop and the last instruction can both
            // extend past the exclusive CPU and DMA recording boundary.
            if t.0 >= limit {
                break;
            }
            let active = p.disk.direction.is_some();
            if active && !self.active {
                self.dma += 1;
                let surface_track = board.drive().ok_or("missing drive")?.track();
                if let Some(log) = self.writes.as_mut() {
                    writeln!(
                        log,
                        "START {} {surface_track} {} {:x}",
                        t.0, p.disk.remaining, p.disk.address
                    )
                    .map_err(|e| e.to_string())?;
                }
                eprintln!(
                    "disk {} tick {} field {} {:?} words {} address {:x} track {}",
                    self.dma,
                    t.0,
                    self.field,
                    p.disk.direction,
                    p.disk.remaining,
                    p.disk.address,
                    surface_track
                );
            }
            if self.active && self.address != p.disk.address {
                let (address, word) = self.pending_read.take().ok_or("missing disk read grant")?;
                if address != self.address {
                    return Err("disk grant and pointer disagree".into());
                }
                if let Some(log) = self.writes.as_mut() {
                    writeln!(log, "RAM {} {address:x} {word:04x}", t.0)
                        .map_err(|e| e.to_string())?;
                }
            }
            // Sample the FIFO head before retirement exposes its successor.
            // A CPU instruction can span several disk grants.
            if let Some(beat) = p.disk.pending
                && beat.direction == rumiga_core::DiskDirection::Read
            {
                self.pending_read =
                    Some((beat.address, p.disk_word.ok_or("empty disk FIFO at grant")?));
            }
            self.address = p.disk.address;
            self.active = active;
        }
        Ok(())
    }

    fn observe(
        &mut self,
        board: &mut MachineController<'_>,
        trace: &Trace,
        limit: u64,
        video: &mut rumiga_conformance::denise::Capture,
        path: Option<&Path>,
    ) -> Result<(), String> {
        if let Some(start) = trace.field_start {
            self.field += 1;
            video.wrap(start);
            self.schedule(board)?;
        }
        self.observe_dma(board, trace.changes(), limit)?;
        if let Some(path) = path
            && let Some(&n) = self.points.front()
            && n <= video.latest().0
        {
            save(&path.with_extension(format!("{n}.bin")), video, n)?;
            self.points.pop_front();
            eprintln!("field {n} complete, {} disk transfers", self.dma);
        }
        Ok(())
    }
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1).peekable();
    let polled = args.next_if(|s| s == "--polled-keyboard").is_some();
    let path = args.next().ok_or("missing ROM path")?;
    let limit = args
        .next()
        .and_then(|v| v.to_str()?.parse::<u64>().ok())
        .filter(|&t| t > 32)
        .ok_or("expected end tick after reset")?;
    let rom = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let mut machine = Prepared::new(A500[0], &rom, &mut ram).map_err(|e| format!("{e:?}"))?;
    let path = args.next().map(std::path::PathBuf::from);
    if polled {
        machine = machine.with_polled_keyboard();
    }
    let mut surface;
    let mut replay = Replay::default();
    if let Some(adf) = args.next() {
        surface =
            rumiga_conformance::df0::encode_adf(&std::fs::read(adf).map_err(|e| e.to_string())?)
                .ok_or("expected standard DD ADF")?;
        // Match the observed /WPRO level on both UAE copies. Writes
        // change only this disposable surface, never the source ADF.
        machine = machine.with_disk(
            rumiga_conformance::df0::adf_medium(&mut surface).ok_or("bad track length")?,
        );
        machine
            .set_disk_cell(rumiga_conformance::df0::insertion_cell())
            .map_err(|e| format!("{e:?}"))?;
        replay.load(&mut args)?;
        if let Some(path) = &path {
            let file =
                std::fs::File::create(path.with_extension("dma")).map_err(|e| e.to_string())?;
            replay.writes = Some(BufWriter::new(file));
        }
    }
    match (args.next(), args.next()) {
        (None, None) => {}
        (Some(flag), None) if flag == "--buffered" => {
            machine = machine.with_buffered_dd(rumiga_conformance::df0::SEED);
        }
        _ => return Err("unexpected arguments".into()),
    }
    board.start(machine).map_err(|e| format!("{e:?}"))?;
    run(board, limit, replay, path.as_deref())
}

fn run(
    mut board: MachineController<'_>,
    limit: u64,
    mut replay: Replay,
    path: Option<&Path>,
) -> Result<(), String> {
    let id = board.generation();
    let mut trace = Trace::default();
    let mut at = board
        .connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .map_err(|e| format!("reset {e:?}"))?;
    let r = trace.initial.ok_or("no reset dispatch")?;
    let mut out = BufWriter::new(std::io::stdout().lock());
    writeln!(
        out,
        "{} pc {:x} {:x} 0 0 {:x} {:x} {:x}",
        at.0, r.pc, r.sr, r.d0, r.d1, r.sp
    )
    .map_err(|e| e.to_string())?;
    let mut count = 1_u64;
    let mut pc = r.pc;
    let mut polls = rumiga_conformance::stop::Polls::default();

    let mut video = rumiga_conformance::denise::Capture::default();
    replay.schedule(&mut board)?;
    // The final PAL crop can extend into the next line. CPU rows
    // are still limited to the exact reference interval.
    let video_end = limit
        .checked_add(if path.is_some() { 1816 } else { 0 })
        .ok_or("tick overflow")?;
    while at.0 < video_end {
        trace.clear();
        let step = board
            .step_cpu_with_output(&mut trace, |tick: rumiga_core::Tick, rgb| {
                if tick.0 < video_end && path.is_some() {
                    video.dot(tick, rgb);
                }
            })
            .map_err(|e| {
                format!(
                    "tick {} after {count} starts {e:?} last edge {:x?}",
                    at.0,
                    trace.events().last()
                )
            })?;
        if step.end <= at || trace.overflowed() {
            return Err(format!("invalid CPU trace at {}", at.0));
        }
        replay.observe(&mut board, &trace, limit, &mut video, path)?;
        at = step.end;
        if at.0 >= limit {
            continue;
        }
        let (ie, ir) = trace
            .dispatch_interrupts
            .ok_or("missing interrupt sample")?;
        if step.stopped {
            polls
                .record(&mut out, pc, &step, (ie, ir))
                .map_err(|e| e.to_string())?;
            continue;
        }
        polls.flush(&mut out).map_err(|e| e.to_string())?;
        pc = step.next_pc;
        writeln!(
            out,
            "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
            at.0, pc, step.sr, ie, ir, step.d0, step.d1, step.sp
        )
        .map_err(|e| e.to_string())?;
        count += 1;
    }
    polls.flush(&mut out).map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())?;
    eprintln!(
        "Rumiga MEASURED {count} starts before tick {limit}, {} STOP polls",
        polls.total
    );
    replay.finish(&video, path)
}

#[test]
fn video_tail_does_not_retire_a_disk_word_at_the_cpu_limit() {
    use rumiga_core::{PinsView, Tick};
    let board = MachineController::default();
    let mut pins = PinsView::default();
    pins.disk.address = 2;
    let changes = [(Tick(100), pins)];
    for (limit, retired) in [(99, false), (100, false), (101, true)] {
        let mut replay = Replay {
            active: true,
            pending_read: Some((0, 0x5555)),
            ..Replay::default()
        };
        replay.observe_dma(&board, &changes, limit).unwrap();
        assert_eq!(replay.pending_read.is_none(), retired);
        assert_eq!(replay.address, if retired { 2 } else { 0 });
    }
}
