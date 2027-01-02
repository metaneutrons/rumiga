//! Shared cold PAL 68000 observer and frozen dispatch expansion.
use rumiga_core::{
    A500, KIB, MachineController, PinsView, Prepared,
    probe::{Model, Probe, Trace},
};

/// Expand the NOP spans in a cold 68000 program and append BRA.S *.
/// # Panics
/// The named fixture must contain valid 68000 words and fit the ROM.
#[must_use]
pub fn program<'a>(fields: impl Iterator<Item = &'a str>) -> Vec<u8> {
    use std::fmt::Write;
    let mut words = String::new();
    for field in fields {
        if let Some(n) = field.strip_prefix('*') {
            words.push_str(&"4e71 ".repeat(n.parse().unwrap()));
        } else {
            write!(words, "{field} ").unwrap();
        }
    }
    words.push_str("60fe");
    crate::rom(0xfc_0008, &words)
}

pub(crate) fn dma(image: &[u8], collect: impl FnMut(&Trace, PinsView)) -> Vec<String> {
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    board
        .start(Prepared::new(A500[0], image, &mut ram).unwrap())
        .unwrap();
    run(&mut board, image, None, collect)
}

pub(crate) fn run(
    c: &mut MachineController<'_>,
    image: &[u8],
    stimulus: impl IntoIterator<Item = (rumiga_core::Tick, rumiga_core::Input)>,
    mut collect: impl FnMut(&Trace, PinsView),
) -> Vec<String> {
    let mut trace = Trace::default();
    let mut at = c
        .connect(c.generation(), Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    let mut stimulus = stimulus.into_iter().peekable();
    let r = trace.initial.unwrap();
    let inputs = c.pins().unwrap();
    let mut rows = vec![format!(
        "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
        at.0, r.pc, r.sr, inputs.intena, inputs.intreq, r.d0, r.d1, r.sp
    )];
    let mut scheduled = None;
    for _ in 0..40000 {
        if scheduled.is_none_or(|tick| tick <= at)
            && let Some((edge, input)) = stimulus.next()
        {
            c.schedule(c.generation(), edge, input).unwrap();
            scheduled = Some(edge);
        }
        trace.clear();
        let before = c.pins().unwrap();
        let step = c.step_cpu(&mut trace).unwrap();
        assert!(!trace.overflowed());
        collect(&trace, before);
        let (intena, intreq) = trace.dispatch_interrupts.unwrap();
        at = step.end;
        rows.push(format!(
            "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
            at.0, step.next_pc, step.sr, intena, intreq, step.d0, step.d1, step.sp
        ));
        let offset = step.next_pc as usize & 0x3_ffff;
        if image[offset..offset + 2] == [0x60, 0xfe] {
            assert!(stimulus.peek().is_none() && scheduled.is_none_or(|tick| tick <= at));
            return rows;
        }
    }
    panic!("No terminal branch")
}

/// # Panics
/// The input must be a validated CPU and bus fixture.
#[must_use]
pub fn expand(golden: &str) -> (Vec<String>, Vec<String>) {
    let mut cpu = Vec::new();
    let mut bus = Vec::new();
    for line in golden.lines() {
        let mut fields = line.split_whitespace();
        let n = fields.next().unwrap().parse::<u64>().unwrap();
        let second = fields.next().unwrap();
        if second.parse::<u64>().is_err() {
            bus.push(line.to_owned());
            continue;
        }
        let start = second.parse::<u64>().unwrap();
        assert_eq!(fields.next(), Some("pc"));
        let pc = u64::from_str_radix(fields.next().unwrap(), 16).unwrap();
        let regs = fields.collect::<Vec<_>>().join(" ");
        for i in 0..n {
            cpu.push(format!("{} pc {:x} {regs}", start + 16 * i, pc + 2 * i));
        }
    }
    (cpu, bus)
}

/// Consume exactly one named window.
/// # Panics
/// The fixture must follow the program order and dispatch encoding.
pub fn window(
    windows: &mut std::iter::Peekable<std::str::Lines<'_>>,
    name: &str,
) -> (Vec<String>, Vec<String>) {
    assert_eq!(windows.next(), Some(name));
    let mut sample = String::new();
    while windows.peek().is_some_and(|s| s.contains(' ')) {
        sample.push_str(windows.next().unwrap());
        sample.push('\n');
    }
    expand(&sample)
}
