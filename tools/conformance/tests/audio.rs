//! Paula channels against `WinUAE` 877cde8b windows. Bus cycles and DMA output
//! are exact. The registered timing difference is applied to the reference
//! explicitly, so that any other deviation fails. See finding AUDIO-005.
use rumiga_conformance::{
    audio::{observe, programs, sort},
    compare::{Verdict, compare},
    pal::window,
};
use rumiga_core::{
    A500, AudioLevel, KIB, MachineController, Output, Prepared, Tick,
    probe::{Model, Probe, Trace},
};

// Direct output starts one CCK later than in WinUAE. Under DMA each
// interrupt is one CCK earlier. Volume strobes are not affected.
fn registered(events: &[String], direct: bool) -> Vec<String> {
    let mut samples = [""; 4];
    let mut moved: Vec<String> = events
        .iter()
        .map(|line| {
            let mut words = line.split(' ');
            let at: u64 = words.next().unwrap().parse().unwrap();
            let event = words.next().unwrap();
            let shift = match event {
                "irq" if !direct => -8,
                "level" if direct => {
                    let channel: usize = words.next().unwrap().parse().unwrap();
                    let sample = words.next().unwrap();
                    let old = std::mem::replace(&mut samples[channel], sample);
                    if old == sample || old.is_empty() && sample == "0" {
                        0
                    } else {
                        8
                    }
                }
                _ => 0,
            };
            let (_, event) = line.split_once(' ').unwrap();
            format!("{} {event}", at.checked_add_signed(shift).unwrap())
        })
        .collect();
    sort(&mut moved);
    moved
}

// Time, program counter and status without the data registers.
fn dispatches(rows: &[String]) -> Vec<String> {
    rows.iter()
        .map(|row| row.split(' ').take(4).collect::<Vec<_>>().join(" "))
        .collect()
}

#[test]
fn pal_cold_audio() {
    let mut windows = include_str!("../cases/audio/windows.txt")
        .lines()
        .peekable();
    for (name, program) in programs() {
        let (reference, events) = window(&mut windows, name);
        let (cpu, bus) = observe(program);
        // A poll of INTREQ may see the earlier request. Dispatch times,
        // program counters and bus waits never differ.
        if ["loop", "four", "one", "stop", "ackedge", "contend"].contains(&name) {
            assert_ne!(reference, cpu, "{name}");
            assert_eq!(dispatches(&reference), dispatches(&cpu), "{name}");
        } else {
            assert_eq!(compare(&reference, &cpu), Verdict::Exact, "{name}");
        }
        let direct = name.starts_with("direct") || name == "ackedge";
        let expected = registered(&events, direct);
        // A word or acknowledgement strobed next to a byte boundary falls
        // on the other side of it. These programs keep the first instance.
        let boundary = match name {
            "direct" => Some(("896 level 0 12 32", "896 level 0 56 32")),
            "directedge" => Some(("272 level 2 10 64", "3656 irq 200")),
            "ackedge" => Some(("37000 irq 80", "36992 level 0 11 64")),
            _ => None,
        };
        match (compare(&expected, &bus), boundary) {
            (Verdict::Exact, None) => {}
            (
                Verdict::Different {
                    expected, actual, ..
                },
                Some((old, new)),
            ) => {
                assert_eq!(expected.map(String::as_str), Some(old), "{name}");
                assert_eq!(actual.map(String::as_str), Some(new), "{name}");
            }
            (verdict, _) => panic!("{name}: {verdict:?}"),
        }
        assert_ne!(compare(&events, &bus), Verdict::Exact, "{name}");
    }
    assert_eq!(windows.next(), None);
}

#[derive(Default)]
struct Sink(Vec<(Tick, usize, AudioLevel)>, u64);
impl Output for Sink {
    fn video(&mut self, _: Tick, _: u16) {
        self.1 += 1;
    }
    fn audio(&mut self, at: Tick, channel: usize, level: AudioLevel) {
        self.0.push((at, channel, level));
    }
}
impl Output for &mut Sink {
    fn video(&mut self, at: Tick, rgb: u16) {
        Sink::video(self, at, rgb);
    }
    fn audio(&mut self, at: Tick, channel: usize, level: AudioLevel) {
        Sink::audio(self, at, channel, level);
    }
}

// The host sees every level of all four channels once, in time order.
#[test]
fn raw_output_follows_the_channel_pins() {
    let (_, program) = programs().find(|&(key, _)| key == "four").unwrap();
    let rom = rumiga_conformance::pal::program(program.split_whitespace());
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let (mut trace, mut sink, mut pins) = (Trace::default(), Sink::default(), Vec::new());
    let mut levels = [AudioLevel::default(); 4];
    c.connect_with_output(id, Probe::new(Model::M68000, 0), &mut trace, &mut sink)
        .unwrap();
    for _ in 0..3000 {
        for &(at, view) in trace.changes() {
            for (channel, (old, new)) in levels.iter_mut().zip(view.levels).enumerate() {
                if *old != new {
                    *old = new;
                    pins.push((at, channel, new));
                }
            }
        }
        trace.clear();
        c.step_cpu_with_output(&mut trace, &mut sink).unwrap();
    }
    assert!(sink.1 > 0);
    assert!((0..4).all(|n| sink.0.iter().filter(|event| event.1 == n).count() > 8));
    pins.truncate(sink.0.len());
    // A register strobe becomes audible at the next color clock.
    let rounded = |(at, n, level): (Tick, usize, AudioLevel)| (at.0.div_ceil(8), n, level);
    let heard: Vec<_> = sink.0.iter().copied().map(rounded).collect();
    assert_eq!(heard, pins.into_iter().map(rounded).collect::<Vec<_>>());
}

// Split a running loop with a modulated channel at every kind of edge.
#[test]
fn restored_channels_continue_without_allocating() {
    let (_, program) = programs().find(|&(key, _)| key == "both").unwrap();
    let rom = rumiga_conformance::pal::program(program.split_whitespace());
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    c.connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    for _ in 0..600 {
        trace.clear();
        c.step_cpu(&mut trace).unwrap();
    }
    c.suspend().unwrap();
    let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    let mut heard = Vec::with_capacity(4096);
    let count = rumiga_conformance::allocations(|| {
        for restore in [None, Some(saved)] {
            if let Some(snapshot) = restore {
                let _retired = c.change(id).unwrap().restore(snapshot);
            }
            c.resume().unwrap();
            for _ in 0..1000 {
                trace.clear();
                c.step_cpu(&mut trace).unwrap();
                for &(at, pins) in trace.changes() {
                    if heard.len() < heard.capacity() {
                        heard.push((at, pins.levels, pins.audio, pins.intreq));
                    }
                }
            }
            c.suspend().unwrap();
        }
    });
    assert_eq!(count, 0);
    let (first, second) = heard.split_at(heard.len() / 2);
    assert!(first.len() > 100 && heard.len() < heard.capacity());
    assert_eq!(first, second);
}
