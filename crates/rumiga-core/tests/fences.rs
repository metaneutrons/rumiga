use rumiga_core::{
    A500, Error, Input, KIB, Lanes, MachineController, Prepared, Tick,
    probe::{Edge, Model, Probe, Trace},
};

fn rom(pc: u32, words: &str) -> Vec<u8> {
    let mut rom = vec![0; 256 * KIB];
    rom[..4].copy_from_slice(&0x4000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&pc.to_be_bytes());
    for (i, s) in words.split_whitespace().enumerate() {
        let offset = (pc as usize & 0x3_ffff) + i * 2;
        rom[offset..offset + 2].copy_from_slice(&u16::from_str_radix(s, 16).unwrap().to_be_bytes());
    }
    rom
}
const RMW: &str = include_str!("../../../tools/conformance/roms/rmw.hex");
const STOP: &str = include_str!("../../../tools/conformance/roms/stop.hex");
#[test]
fn ipl_hold_survives_writeback_and_restore() {
    let image = rom(0xfc_0008, RMW);
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut machine = MachineController::default();
    let id = machine
        .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    let mut config = Probe::new(Model::M68000, 0x04_0000);
    machine
        .schedule(id, Tick(1), Input::Overlay(false))
        .unwrap();
    machine.run_for(128).unwrap();
    config.ipl = Some((Tick(192), 3));
    machine.connect(id, config, &mut trace).unwrap();
    assert_eq!(machine.suspend().unwrap(), Tick(160));
    let state = machine
        .capture()
        .unwrap()
        .copy_into(&image, &mut spare)
        .unwrap();
    machine.resume().unwrap();
    trace.clear();
    let step = machine.step_cpu(&mut trace).unwrap();
    assert!(
        trace.events().contains(&(Tick(192), Edge::Hold(0))),
        "{:?}",
        trace.events()
    );
    assert!(!trace.events().contains(&(Tick(192), Edge::Sample(3))));
    let replay = trace.clone();
    let _change = machine.change(id).unwrap().restore(state);
    machine.resume().unwrap();
    trace.clear();
    assert_eq!(step, machine.step_cpu(&mut trace).unwrap());
    assert_eq!(trace.events(), replay.events());
}
#[test]
fn stop_waits_then_acknowledges_at_the_bus_edge() {
    for cut in 0..=2 {
        check_stop_replay(cut);
    }
}

fn check_stop_replay(cut: usize) {
    let image = rom(0xfc_0008, STOP);
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut machine = MachineController::default();
    let id = machine
        .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    for (time, event) in [
        (1, Input::Overlay(false)),
        (2, Input::Write(0x68, Lanes::Both, 0xfc)),
        (3, Input::Write(0x6a, Lanes::Both, 12)),
    ] {
        machine.schedule(id, Tick(time), event).unwrap();
        machine.run_for(1).unwrap();
    }
    machine.run_for(157).unwrap();
    let mut config = Probe::new(Model::M68000, 0);
    config.ipl = Some((Tick(240), 2));
    let mut trace = Trace::default();
    machine.connect(id, config, &mut trace).unwrap();
    for _ in 0..cut {
        assert!(machine.step_cpu(&mut trace).unwrap().stopped);
    }
    assert_eq!(
        machine.suspend().unwrap(),
        [Tick(192), Tick(208), Tick(224)][cut]
    );
    let state = machine
        .capture()
        .unwrap()
        .copy_into(&image, &mut spare)
        .unwrap();
    machine.resume().unwrap();
    trace.clear();
    for _ in cut..2 {
        assert!(machine.step_cpu(&mut trace).unwrap().stopped);
    }
    let step = machine.step_cpu(&mut trace).unwrap();
    assert!(!step.stopped);
    assert_eq!(step.end, Tick(416));
    let data: Vec<_> = trace
        .events()
        .iter()
        .filter_map(|(t, e)| match e {
            Edge::Strobe(a, v) => Some((t.0, *a, *v)),
            _ => None,
        })
        .collect();
    assert_eq!(
        data,
        [
            (272, 0x3ffe, 12),
            (320, 0x3ffa, 0x2000),
            (336, 0x3ffc, 0xfc),
            (352, 0x68, 0xfc),
            (368, 0x6a, 12),
            (384, 0xfc_000c, 0x4e71),
            (408, 0xfc_000e, 0)
        ]
    );
    let iacks: Vec<_> = trace
        .events()
        .iter()
        .filter_map(|(t, e)| match e {
            Edge::Acknowledge(level) => Some((t.0, *level)),
            _ => None,
        })
        .collect();
    assert_eq!(iacks, [(296, 2)]);
    let _change = machine.change(id).unwrap().restore(state);
    machine.resume().unwrap();
    let mut replay = Trace::default();
    for _ in cut..2 {
        assert!(machine.step_cpu(&mut replay).unwrap().stopped);
    }
    assert_eq!(machine.step_cpu(&mut replay).unwrap(), step);
    assert_eq!(trace.events(), replay.events());
    assert_eq!(machine.run_for(1), Err(Error::InvalidTransition));
}

#[test]
fn ec020_snapshot_retains_the_queue_cache_and_overlap() {
    let image = rom(0xf8_0008, &"4e71 ".repeat(160));
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    c.connect(id, Probe::new(Model::Ec020 { cache: true }, 0), &mut trace)
        .unwrap();
    assert_eq!(c.step_cpu(&mut trace).unwrap().end, Tick(34));
    c.suspend().unwrap();
    let saved = c.capture().unwrap().copy_into(&image, &mut spare).unwrap();
    c.resume().unwrap();
    trace.clear();
    let first = [0; 10].map(|_| c.step_cpu(&mut trace).unwrap());
    let _change = c.change(id).unwrap().restore(saved);
    c.resume().unwrap();
    let mut copy = Trace::default();
    assert_eq!(first, [0; 10].map(|_| c.step_cpu(&mut copy).unwrap()));
    assert_eq!(trace.events(), copy.events());
    for _ in 0..128 {
        c.step_cpu(&mut copy).unwrap();
    }
    assert!(copy.overflowed());
    copy.clear();
    assert!(!copy.overflowed());
}

#[test]
fn movem_long_and_byte_writes_preserve_word_order_and_strobes() {
    // MOVEQ #1,D0 / MOVEQ #2,D1 / MOVEM.L D0-D1,(A0) / MOVE.B D1,(A0) / MOVE.B (A0),D0
    let image = rom(
        0xfc_0008,
        include_str!("../../../tools/conformance/roms/movem.hex"),
    );
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    c.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
    c.run_for(128).unwrap();
    let mut trace = Trace::default();
    c.connect(id, Probe::new(Model::M68000, 0x100), &mut trace)
        .unwrap();
    for _ in 0..4 {
        c.step_cpu(&mut trace).unwrap();
    }
    let writes: Vec<_> = trace
        .events()
        .iter()
        .filter_map(|(_, edge)| match edge {
            Edge::Strobe(a, v) if *a < 0x200 => Some((*a, *v)),
            _ => None,
        })
        .collect();
    assert_eq!(
        writes,
        [(0x100, 0), (0x102, 1), (0x104, 0), (0x106, 2), (0x100, 2)]
    );
    assert_eq!(c.step_cpu(&mut trace).unwrap().d0, 2);
}

#[test]
fn divider_polls_ipl_two_cpu_clocks_before_the_final_fetch() {
    // MOVEQ #100,D0 / MOVEQ #-3,D1 / DIVS.W D1,D0
    let image = rom(0xfc_0008, "7064 72fd 81c1 4e71 4e71");
    for (tick, level) in [(639, 3), (640, 3), (641, 0)] {
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
            .unwrap();
        let mut trace = Trace::default();
        let mut probe = Probe::new(Model::M68000, 0);
        probe.ipl = Some((Tick(tick), 3));
        c.connect(id, probe, &mut trace).unwrap();
        for _ in 0..2 {
            c.step_cpu(&mut trace).unwrap();
        }
        trace.clear();
        c.step_cpu(&mut trace).unwrap();
        assert_eq!(
            trace.events(),
            [
                (Tick(64), Edge::Internal(144)),
                (Tick(640), Edge::Sample(level)),
                (Tick(640), Edge::Hold(level)),
                (Tick(640), Edge::Internal(2)),
                (
                    Tick(648),
                    Edge::Request(rumiga_core::probe::Access {
                        kind: rumiga_core::probe::Kind::Fetch,
                        addr: 0xfc_0010,
                        width: rumiga_core::probe::Width::Word,
                        value: 0
                    })
                ),
                (Tick(656), Edge::Strobe(0xfc_0010, 0x4e71)),
                (Tick(664), Edge::Ready(0xfc_000e))
            ]
        );
    }
}

// Already sampled pins, including the level-seven exception to the STOP
// entry gate in WinUAE 98487502 newcpu.cpp MakeFromSR_STOP.
#[test]
fn stop_sample_distinguishes_entry_and_subsequent_poll_edges() {
    let image = rom(0xfc_0008, STOP);
    for (tick, level, wake) in [
        (208, 7, 208),
        (208, 2, 224),
        (239, 2, 240),
        (240, 2, 240),
        (241, 2, 256),
    ] {
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
            .unwrap();
        c.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
        c.run_for(160).unwrap();
        let mut trace = Trace::default();
        let mut probe = Probe::new(Model::M68000, 0);
        probe.ipl = Some((Tick(tick), level));
        c.connect(id, probe, &mut trace).unwrap();
        for at in (208..wake).step_by(16) {
            trace.clear();
            let step = c.step_cpu(&mut trace).unwrap();
            assert!(step.stopped);
            assert_eq!(step.end, Tick(at));
            let pins = if at >= tick { level } else { 0 };
            assert!(trace.events().contains(&(Tick(at), Edge::Sample(pins))));
            if at != 208 {
                assert_eq!(trace.events(), [(Tick(at), Edge::Sample(pins))]);
            }
        }
        trace.clear();
        assert!(!c.step_cpu(&mut trace).unwrap().stopped);
        assert!(trace.events().contains(&(Tick(wake), Edge::Sample(level))));
        assert!(
            trace
                .events()
                .contains(&(Tick(wake + 56), Edge::Acknowledge(level)))
        );
    }
}

#[test]
fn unsupported_access_ends_the_probe_and_blocks_scripted_time() {
    let image = rom(0xf8_0008, "2010 4e71 4e71 4e71 4e71");
    for addr in [0x04_0001, 0xa0_0000] {
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
            .unwrap();
        let mut trace = Trace::default();
        let probe = Probe::new(Model::Ec020 { cache: false }, addr);
        c.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
        assert_eq!(
            c.connect(id, probe, &mut trace),
            Err(Error::InvalidTransition)
        );
        c.run_for(1).unwrap();
        c.connect(id, probe, &mut trace).unwrap();
        assert_eq!(
            c.schedule(id, Tick(80), Input::Read(0)),
            Err(Error::InvalidTransition)
        );
        trace.clear();
        assert_eq!(c.step_cpu(&mut trace), Err(Error::UnsupportedPort));
        assert!(
            matches!(trace.events(), [(_,Edge::Request(a))] if a.addr==addr),
            "{:?}",
            trace.events()
        );
        assert_eq!(c.step_cpu(&mut trace), Err(Error::InvalidTransition));
    }
}

// All sixteen 68000 longwords split into independent Chip RAM beats.
// WinUAE 877cde8b, 68000 cycle-exact MOVEM.L, full register mask.
#[test]
fn single_movem_fits_the_trace_sink() {
    let image = rom(0xfc_0008, "4cd0 ffff 4e71 4e71");
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    board.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
    board.run_for(128).unwrap();
    let mut trace = Trace::default();
    board
        .connect(id, Probe::new(Model::M68000, 0x100), &mut trace)
        .unwrap();
    trace.clear();
    board.step_cpu(&mut trace).unwrap();
    assert!(!trace.overflowed());
    assert_eq!(
        trace
            .events()
            .iter()
            .filter(|(_, edge)| matches!(edge, Edge::Strobe(0x100..=0x13f, _)))
            .count(),
        32
    );
}

// WinUAE 877cde8b, memory.cpp kickmem_wput. A write to the A500
// ROM completes on the bus. The same word remains at either alias.
#[test]
fn rom_write_completes_without_modifying_either_alias() {
    let image = rom(
        0xfc_0008,
        "7000 33c0 00f8 0004 3039 00fc 0004 3239 00f8 0004 4e71 4e71",
    );
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    c.connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    c.step_cpu(&mut trace).unwrap();
    let write = c.step_cpu(&mut trace).unwrap();
    assert_eq!(write.end, Tick(112));
    assert!(
        trace
            .events()
            .iter()
            .any(|(_, e)| matches!(e, Edge::Strobe(0xf8_0004, 0)))
    );
    assert_eq!(c.step_cpu(&mut trace).unwrap().d0, 0xfc);
    assert_eq!(c.step_cpu(&mut trace).unwrap().d1, 0xfc);
}

// WinUAE 877cde8b and FS-UAE 3.2.35, PAL A500 without RTC.
// Copy a program into Chip RAM and observe the prefetched instruction
// on a word read and an odd byte read of the unpopulated clock socket.
#[test]
fn empty_clock_reads_the_prefetched_word_from_chip_execution() {
    for bank in ["00d8", "00db", "00dc", "00dd"] {
        let code = concat!(
            "13fc 0003 00bf e201 13fc 0002 00bf e001 ",
            "23fc 3039 00dc 0000 0400 23fc 0000 72aa 0000 0404 ",
            "23fc 1039 00dc 0000 0408 23fc 0001 72bb 0000 040c ",
            "23fc 60fe 4e71 0000 0410 4ef9 0000 0400",
        )
        .replace("00dc", bank);
        let image = rom(0xfc_0008, &code);
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &image, &mut ram).unwrap())
            .unwrap();
        let mut trace = Trace::default();
        c.connect(id, Probe::new(Model::M68000, 0), &mut trace)
            .unwrap();
        for _ in 0..8 {
            trace.clear();
            c.step_cpu(&mut trace).unwrap();
        }
        let word = c.step_cpu(&mut trace).unwrap();
        assert_eq!((word.end, word.d0), (Tick(936), 0x72aa));
        c.step_cpu(&mut trace).unwrap();
        let byte = c.step_cpu(&mut trace).unwrap();
        assert_eq!((byte.end, byte.d0), (Tick(1016), 0x72bb));
    }
}
