// A500 cold startup, WinUAE 877cde8b, cycle exact. See cases/interrupts.
use rumiga_conformance::{
    compare::{Verdict, compare},
    rom,
    stop::Polls,
};
use rumiga_core::{
    A500, KIB, MachineController, PinsView, Prepared, Tick,
    probe::{Edge, Model, Probe, Trace},
};

const A: &str = include_str!("../roms/irq-a.hex");
const B: &str = include_str!("../roms/irq-b.hex");

fn image(program: &str, count: u8) -> Vec<u8> {
    let mut image = rom(0xfc_0008, &format!("{}{program} 60fe", "4e71 ".repeat(600)));
    image[8 + 1200 + 2 * 21 + 1] = count;
    autovectors(&mut image);
    image
}

fn autovectors(image: &mut [u8]) {
    let end = image.len();
    for level in 0..8u8 {
        image[end - 15 + usize::from(level) * 2] = 24 + level;
    }
}

// Keep the bus stream separate from CPU dispatches, including repeated STOP polls.
fn collect(trace: &Trace, mut prev: PinsView, events: &mut Vec<String>) {
    let mut edges = Vec::new();
    for &(t, e) in trace.events() {
        if let Edge::Strobe(a, _) = e
            && a < 0xf8_0000
        {
            edges.push((t, "bus", a));
        }
    }
    for &(t, p) in trace.changes() {
        for (i, mask) in [(0, 8), (1, 0x2000)] {
            if p.terminal[i] != 0 && p.terminal[i] != prev.terminal[i] {
                edges.push((t, "terminal", u32::from(p.terminal[i])));
            }
            if p.irq[i] && !prev.irq[i] {
                edges.push((t, "irq", mask));
            }
        }
        let raised = p.intreq & !prev.intreq;
        if raised != 0 {
            edges.push((t, "ext", u32::from(raised)));
        }
        prev = p;
    }
    // Independent taps can coincide (IRQ and MOVEM data at 10704).
    // Present pins before bus strobes on a tie, as in the reference log.
    edges.sort_by_key(|&(t, kind, _)| (t, kind == "bus"));
    for (tick, kind, value) in edges {
        events.push(format!("{} {kind} {value:x}", tick.0));
    }
}

fn run(image: &[u8], cut: Option<usize>, end_pc: u32) -> (Vec<String>, String) {
    let mut ram = vec![0; 512 * KIB];
    let mut spare = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], image, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    assert_eq!(
        board
            .connect(id, Probe::new(Model::M68000, 0), &mut trace)
            .unwrap(),
        Tick(32)
    );
    let mut pc = 0xfc_0008;
    let mut pcs = Vec::new();
    let mut polls = Polls::default();
    let mut runs = Vec::new();
    let mut events = Vec::new();
    let mut scratch = Some(spare.as_mut_slice());
    let prelude = u32::try_from(
        image[8..]
            .as_chunks::<2>()
            .0
            .iter()
            .take_while(|word| **word == [0x4e, 0x71])
            .count(),
    )
    .unwrap();
    for n in 1..=prelude + 128 {
        if cut == Some(pcs.len()) && n > prelude {
            board.suspend().unwrap();
            let saved = board
                .capture()
                .unwrap()
                .copy_into(image, scratch.take().unwrap())
                .unwrap();
            let _retired = board.change(id).unwrap().restore(saved);
            board.resume().unwrap();
        }
        trace.clear();
        let before = board.pins().unwrap();
        let step = board
            .step_cpu(&mut trace)
            .unwrap_or_else(|e| panic!("{pc:x} {e:?} {:?}", trace.events()));
        assert!(!trace.overflowed());
        if step.stopped {
            polls
                .record(&mut runs, pc, &step, trace.dispatch_interrupts.unwrap())
                .unwrap();
        } else {
            polls.flush(&mut runs).unwrap();
            pc = step.next_pc;
        }
        if n <= prelude {
            assert_eq!(
                (step.pc, step.end, step.sr),
                (
                    0xfc_0008 + 2 * (n - 1),
                    Tick(32 + 16 * u64::from(n)),
                    0x2700
                )
            );
            assert_eq!((step.d0, step.d1, step.sp), (0, 0, 0x4000));
            assert_eq!(before, PinsView::default());
            assert_eq!(trace.changes(), []);
        }
        collect(&trace, before, &mut events);
        if n < prelude {
            continue;
        }
        let pins = board.pins().unwrap();
        pcs.push(format!(
            "{} pc {pc:x} {:x} {:x} {:x} {:x} {:x} {:x}",
            step.end.0, step.sr, pins.intena, pins.intreq, step.d0, step.d1, step.sp
        ));
        if pc == end_pc {
            break;
        }
    }
    assert_eq!(scratch.is_none(), cut.is_some());
    pcs.extend(events);
    (pcs, String::from_utf8(runs).unwrap())
}

#[test]
fn cold_timer_interrupts() {
    for (program, count, golden) in [
        (A, 4, include_str!("../cases/interrupts/a4.txt")),
        (B, 3, include_str!("../cases/interrupts/b3.txt")),
        (A, 3, include_str!("../cases/interrupts/a3.txt")),
        (B, 4, include_str!("../cases/interrupts/b4.txt")),
    ] {
        let image = image(program, count);
        let (enable, request) = if program == A {
            ("4008", "8")
        } else {
            ("6000", "2000")
        };
        // The final two polls see the external request before IACK.
        let first = if count == 3 { 12 } else { 15 };
        let polls = format!(
            "10520 poll {first} fc04f8 2000 {enable} 0 0 0 4000\n{} poll 2 fc04f8 2000 {enable} {request} 0 0 4000\n",
            10520 + 16 * first
        );
        check_restores(&image, golden, &polls);
    }
}

// Same count-3 IRQ, vary only STOP dispatch and the incoming interrupt mask.
// MOVE.W #$2000,SR takes the time of four NOPs and occupies two words.
#[test]
fn stop_entry_samples_the_old_mask_before_the_first_idle_interval() {
    let table = include_str!("../cases/interrupts/stop-entry.txt");
    assert_eq!(table.lines().count(), 6);
    for case in table.lines() {
        let [pad, mask, waits, stack, handler]: [&str; 5] = case
            .split_whitespace()
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        let pad = pad.parse::<usize>().unwrap();
        let waits = waits.parse::<usize>().unwrap();
        let open = match mask {
            "open" => true,
            "masked" => false,
            _ => panic!("invalid STOP mask in {case}"),
        };
        let delay = if open {
            format!("46fc 2000 {}", "4e71 ".repeat(pad - 4))
        } else {
            "4e71 ".repeat(pad)
        };
        let words = delay.split_whitespace().count();
        let stop = 8 + words - usize::from(open);
        let vector = 0x04fe + 2 * u32::try_from(words).unwrap();
        let pc = 0xfc_0000 + vector;
        let entry = 10504 + 16 * pad;
        for (program, enable, request, sr) in
            [(A, "4008", "8", "2200"), (B, "6000", "2000", "2600")]
        {
            let code = program
                .replace("04fe", &format!("{vector:04x}"))
                .replace("4e72", &format!("{delay}4e72"));
            let rom = image(&code, 3);
            for cut in stop..=stop + waits {
                let (events, polls) = run(&rom, Some(cut + 1), pc);
                let expected = if waits == 0 {
                    String::new()
                } else {
                    format!(
                        "{} poll {waits} {:x} 2000 {enable} {request} 0 0 4000\n",
                        entry + 16,
                        pc - 6
                    )
                };
                assert_eq!(polls, expected, "{case}");
                assert!(events[stop].starts_with(&format!("{entry} pc {:x} ", pc - 6)));
                assert!(events.contains(&format!("10704 irq {request}")));
                assert!(events.contains(&format!("10712 ext {request}")));
                assert!(events.contains(&format!("{stack} bus 3ffe")));
                assert_eq!(
                    events[stop + waits + 1],
                    format!("{handler} pc {pc:x} {sr} {enable} {request} 0 0 3ffa")
                );
            }
        }
    }
}

#[test]
fn movem_postincrement_keeps_the_early_ipl_sample() {
    let source = include_str!("../roms/irq-movem.hex");
    for (opcode, golden) in [
        ("4cdf", include_str!("../cases/interrupts/movem-post.txt")),
        (
            "4cd7",
            include_str!("../cases/interrupts/movem-indirect.txt"),
        ),
    ] {
        let image = image(&source.replace("4cdf", opcode), 3);
        check_restores(&image, golden, "");
    }
}

fn check_restores(image: &[u8], golden: &str, polls: &str) {
    let expected: Vec<_> = golden.lines().map(str::to_owned).collect();
    let n = expected.iter().take_while(|l| l.contains(" pc ")).count();
    for cut in core::iter::once(None).chain((1..n).map(Some)) {
        let (observed, runs) = run(image, cut, 0xfc_0520);
        assert_eq!(runs, polls);
        assert_eq!(compare(&expected, &observed), Verdict::Exact, "cut {cut:?}");
    }
}

// WinUAE 98487502 events.cpp breaks simultaneous events by queue index.
// See cases/interrupts "TOD acknowledgement". Vary the earlier transaction
// independently of the actual level-2 handler.
#[test]
fn tod_acknowledgement_depends_on_the_held_line_only() {
    let source = include_str!("../roms/irq-tod.hex");
    let windows = include_str!("../cases/interrupts/tod-ack.txt");
    let (released, asserted) = windows.trim().split_once("\n\n").unwrap();
    for earlier_clear_first in [false, true] {
        for held in [false, true] {
            let mut words = "4e71 ".repeat(345);
            for (i, block) in source.split("\n\n").enumerate() {
                if (i == 1 && earlier_clear_first) || (i == 3 && held) {
                    words.push_str(&block.lines().rev().collect::<Vec<_>>().join(" "));
                } else {
                    words.push_str(block);
                }
                words.push(' ');
            }
            let mut image = rom(0xfc_0008, &words);
            autovectors(&mut image);
            let (events, polls) = run(&image, None, 0xfc_0338);
            for row in ["8024 irq 8", "8032 ext 8"] {
                assert!(events.iter().any(|e| e == row), "{row} {events:?}");
            }
            assert_eq!(events.iter().any(|e| e == "8320 ext 8"), held);
            let expected = if held { asserted } else { released };
            let entries: Vec<_> = events
                .iter()
                .filter(|e| e.contains(" pc fc033a ") || e.contains(" pc fc0338 "))
                .map(String::as_str)
                .collect();
            assert_eq!(entries, expected.lines().collect::<Vec<_>>());
            // Suspend between the two acknowledgements.
            let ack = events
                .iter()
                .position(|e| e.contains(" pc fc033c "))
                .unwrap();
            let restored = run(&image, Some(ack + 2), 0xfc_0338);
            assert_eq!(restored, (events, polls));
        }
    }
}
