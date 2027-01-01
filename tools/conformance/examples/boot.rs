//! Private PAL A500 cold start. The host runner checks ROM identity and
//! supplies an exclusive master tick limit from the reference field markers.
use rumiga_core::{
    A500, KIB, MachineController, Prepared,
    probe::{Model, Probe, Trace},
};
use std::io::{BufWriter, Write};

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = args.next().ok_or("missing ROM path")?;
    let limit = args
        .next()
        .and_then(|v| v.to_str()?.parse::<u64>().ok())
        .filter(|&t| t > 32)
        .ok_or("expected end tick after reset")?;
    let rom = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let machine = Prepared::new(A500[0], &rom, &mut ram).map_err(|e| format!("{e:?}"))?;
    let id = board.start(machine).map_err(|e| format!("{e:?}"))?;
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
    let path = args.next();
    let mut video = rumiga_conformance::denise::Capture::default();
    while at.0 < limit {
        trace.clear();
        let step = board
            .step_cpu_with_video(&mut trace, |tick, rgb| {
                if tick.0 < limit && path.is_some() {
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
        if let Some(start) = trace.field_start {
            video.wrap(start);
        }
        at = step.end;
        if step.stopped || at.0 >= limit {
            continue;
        }
        let (ie, ir) = trace
            .dispatch_interrupts
            .ok_or("missing interrupt sample")?;
        writeln!(
            out,
            "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
            at.0, step.next_pc, step.sr, ie, ir, step.d0, step.d1, step.sp
        )
        .map_err(|e| e.to_string())?;
        count += 1;
    }
    out.flush().map_err(|e| e.to_string())?;
    eprintln!("Rumiga MEASURED {count} starts before tick {limit}");
    if let Some(path) = path {
        let (number, dots) = video.latest();
        eprintln!("Rumiga last complete active window {number}");
        let mut bytes = number.to_le_bytes().to_vec();
        bytes.extend(dots.iter().flat_map(|dot| dot.to_le_bytes()));
        std::fs::write(path, bytes).map_err(|e| e.to_string())?;
    }
    Ok(())
}
