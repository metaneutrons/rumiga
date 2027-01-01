//! Independent, externally anchored windows. See references/README.md.
use rumiga_conformance::{
    compare::{Verdict, compare},
    rom,
};
use rumiga_core::{
    A500, Input, KIB, MachineController, Prepared, Tick,
    probe::{Edge, Kind, Model, Probe, Trace, Width},
};

const STREAM: &str = include_str!("../roms/stream.hex");
const RMW: &str = include_str!("../roms/rmw.hex");
const LOAD: &str = include_str!("../roms/load.hex");
const MOVEM: &str = include_str!("../roms/movem.hex");
const WINDOWS: &str = include_str!("../references/windows.txt");

fn run(image: &[u8], origin: u64, config: Probe, count: usize, cut: Option<usize>) -> Trace {
    let mut ram = vec![0; 512 * KIB];
    let mut spare = vec![0; 512 * KIB];
    let mut controller = MachineController::default();
    let id = controller
        .start(Prepared::new(A500[0], image, &mut ram).unwrap())
        .unwrap();
    if origin != 0 {
        controller
            .schedule(id, Tick(1), Input::Overlay(false))
            .unwrap();
        controller.run_for(origin).unwrap();
    }
    let mut trace = Trace::default();
    controller.connect(id, config, &mut trace).unwrap();
    let prefix = cut.unwrap_or(count);
    for _ in 0..prefix {
        controller.step_cpu(&mut trace).unwrap();
    }
    if cut.is_some() {
        controller.suspend().unwrap();
        let state = controller
            .capture()
            .unwrap()
            .copy_into(image, &mut spare)
            .unwrap();
        let _change = controller.change(id).unwrap().restore(state);
        controller.resume().unwrap();
        for _ in prefix..count {
            controller.step_cpu(&mut trace).unwrap();
        }
    }
    assert!(!trace.overflowed());
    trace
}

fn check(name: &str, pc: u32, program: &str, origin: u64, config: Probe, count: usize) -> Trace {
    let image = rom(pc, program);
    let trace = run(&image, origin, config, count, None);
    for cut in 0..count {
        let replay = run(&image, origin, config, count, Some(cut));
        assert_eq!(
            compare(trace.events(), replay.events()),
            Verdict::Exact,
            "{name} resume at {cut}"
        );
    }
    let expected: Vec<_> = WINDOWS
        .lines()
        .find(|row| row.split_ascii_whitespace().next() == Some(name))
        .unwrap()
        .split_ascii_whitespace()
        .skip(1)
        .map(str::to_owned)
        .collect();
    let actual: Vec<_> = trace
        .events()
        .iter()
        .filter_map(|&(tick, event)| {
            let (kind, addr) = match event {
                Edge::Ready(addr) => ("pc", addr),
                Edge::Grant(addr) => ("strobe", addr),
                Edge::Request(a) if origin == 0 && a.kind == Kind::Fetch => ("miss", a.addr),
                Edge::CacheHit(addr) if origin == 0 => ("hit", addr),
                _ => return None,
            };
            Some(format!("{}:{kind}:{addr:x}", tick.0))
        })
        .collect();
    assert_eq!(
        compare(&expected, &actual),
        Verdict::Exact,
        "{name}: {:?}",
        trace.events()
    );
    trace
}

#[test]
fn refresh_stalls_either_half_of_a_68000_read_modify_write() {
    for pad in 92..=96_u32 {
        // CIA setup ends at 312. Each padding NOP costs 16 ticks. Start
        // the driven window two prefetch words before the RMW dispatch.
        let trace = check(
            &format!("rmw{pad}"),
            0xfc_001e + 2 * pad,
            RMW,
            312 + 16 * u64::from(pad) - 32,
            Probe::new(Model::M68000, 0x04_0000),
            1,
        );
        let data: Vec<_> = trace
            .events()
            .iter()
            .filter_map(|(_, e)| match e {
                Edge::Strobe(0x04_0000, v) => Some(*v),
                _ => None,
            })
            .collect();
        assert_eq!(data, [0, 1]);
    }
}

#[test]
fn cold_ec020_stream_preserves_sub_cck_dispatch_and_fetch_edges() {
    check(
        "cold",
        0xf8_0008,
        STREAM,
        0,
        Probe::new(Model::Ec020 { cache: false }, 0),
        8,
    );
}

#[test]
fn chip_longword_alignment_changes_real_beats_not_just_nominal_cost() {
    for (name, addr, width, beats) in [
        ("aligned", 0x04_0000, Width::Long, 3),
        ("split", 0x04_0002, Width::Word, 6),
    ] {
        let trace = check(
            name,
            0xf8_001e,
            LOAD,
            174,
            Probe::new(Model::Ec020 { cache: false }, addr),
            3,
        );
        let reads: Vec<_> = trace
            .events()
            .iter()
            .filter_map(|(_, e)| match e {
                Edge::Request(a) if a.kind == Kind::Read => Some(a.width),
                _ => None,
            })
            .collect();
        assert_eq!(reads, vec![width; beats]);
    }
}

#[test]
fn active_copper_takes_the_first_even_request_slot() {
    use rumiga_conformance::copper::{image, programs};
    for (name, case) in [("copper", "busy"), ("idle", "idle")] {
        let (_, loader) = programs().find(|&(key, _)| key == case).unwrap();
        let rom = image(loader);
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
            .unwrap();
        let mut trace = Trace::default();
        c.connect(id, Probe::new(Model::M68000, 0), &mut trace)
            .unwrap();
        let mut actual = vec![name.to_owned()];
        for _ in 0..24 {
            trace.clear();
            let step = c.step_cpu(&mut trace).unwrap();
            assert!(!trace.overflowed());
            for &(at, event) in trace.events() {
                match event {
                    Edge::Ready(pc @ 0xfc_006e..=0xfc_0074) => {
                        actual.push(format!("{}:pc:{pc:x}", at.0));
                    }
                    Edge::Grant(0x04_0000) => actual.push(format!("{}:strobe:40000", at.0)),
                    _ => {}
                }
            }
            if step.next_pc == 0xfc_0074 {
                break;
            }
        }
        assert_eq!(
            actual.join(" "),
            WINDOWS.lines().find(|row| row.starts_with(name)).unwrap()
        );
    }
}

#[test]
fn movem_retires_each_word_before_the_following_byte_transfer() {
    check(
        "movem",
        0xfc_001e,
        MOVEM,
        280,
        Probe::new(Model::M68000, 0x04_0000),
        5,
    );
}
