//! Frozen `WinUAE` 877cde8b windows. Run `cargo xtask compare disk --all` for both
//! unabridged comparisons, including direct request edges.
use rumiga_conformance::{
    compare::{Verdict, compare},
    df0::{CASES, Reader, insertion_cell, observe},
    pal::expand,
};

#[test]
fn buffered_dma_and_cpu_competition() {
    assert_eq!(insertion_cell(), 29680);
    for (name, fixture) in CASES {
        let (cpu, bus, requests) = observe(name, insertion_cell(), Reader::Buffered);
        if !name.starts_with("sync") && !name.starts_with("phase") {
            let (raw_cpu, raw_bus, raw_requests) = observe(name, insertion_cell(), Reader::Spindle);
            assert_eq!(compare(&cpu, &raw_cpu), Verdict::Exact, "{name}");
            assert_eq!(bus, raw_bus, "{name}");
            assert_eq!(requests, raw_requests, "{name}");
        }
        let (expected, events) = expand(fixture);
        match name {
            "latches" => assert_eq!(
                requests,
                [
                    "9696 request 1000",
                    "10144 request 1000",
                    "43616 request 20",
                    "564808 request 20"
                ]
            ),
            "unselected" => assert_eq!(requests, ["10528 request 1000"]),
            "eject" => assert_eq!(requests, ["43616 request 20", "566608 request 1000"]),
            "phasestep" => assert_eq!(requests, ["43616 request 20"]),
            "phasehold" => assert_eq!(requests, ["83784 request 20"]),
            "phaseidle" | "phaseselect" => {
                assert_eq!(requests, ["12728 request 1000", "43616 request 20"]);
            }
            "phaseclock" => assert_eq!(requests, ["14544 request 1000", "43616 request 20"]),
            "sync" => assert_eq!(requests, ["43616 request 20", "124176 request 1000"]),
            "syncshift" => assert_eq!(requests, ["43616 request 20", "124120 request 1000"]),
            "syncwrap" => assert_eq!(requests, ["43616 request 20", "123672 request 1000"]),
            "syncack" => assert_eq!(
                requests,
                [
                    "5368 request 1000",
                    "43616 request 20",
                    "122024 request 1000"
                ]
            ),
            "syncfast" => assert_eq!(requests, ["5368 request 1000", "43616 request 20"]),
            _ => {}
        }
        assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}");
        if name == "eject" {
            assert_eq!(bus, [] as [String; 0]);
            assert!(cpu.last().unwrap().ends_with(" ee e2 4000"));
            assert!(cpu.last().unwrap().starts_with("619040 "));
        } else {
            assert_eq!(compare(&events, &bus), Verdict::Exact, "{name}");
        }
    }
}

// Keep the physical clock independent of reference scheduling. Markers
// start at sector 3 after 350 gap words, 3 sectors and 2 preamble words.
#[test]
fn spindle_uses_only_time_since_motor_selection() {
    for (name, motor, start) in [
        ("sync", 10184, 10760),
        ("syncshift", 10264, 10840),
        ("syncwrap", 10704, 11280),
        ("syncack", 5464, 6040),
    ] {
        let marker = (350 + 3 * 544 + 3) * 16;
        let cells = marker - insertion_cell() - (start - motor) / 56;
        let irq = start + cells * 56 + 8;
        let (_, bus, requests) = observe(name, insertion_cell(), Reader::Spindle);
        assert!(bus.last().unwrap().ends_with(" irq 2"));
        assert_eq!(
            requests.last(),
            Some(&format!("{irq} request 1000")),
            "{name}"
        );
    }
}

#[test]
fn no_allocation_during_dma_or_surface_copy() {
    for reader in [Reader::Spindle, Reader::Buffered] {
        check_allocations(reader);
    }
}

fn check_allocations(reader: Reader) {
    use rumiga_core::{
        A500, DISK_WORDS, Input, KIB, Lanes, MachineController, Medium, Prepared, Tick,
    };
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut words = vec![0xaaaa; DISK_WORDS];
    let mut scratch = words.clone();
    let mut c = MachineController::default();
    let mut board = Prepared::new(A500[0], &rom, &mut ram)
        .unwrap()
        .with_disk(Medium::writable(&mut words).unwrap());
    if reader == Reader::Buffered {
        board = board.with_buffered_dd(34952);
    }
    let id = c.start(board).unwrap();
    let count = rumiga_conformance::allocations(|| {
        for (i, (a, v)) in [
            (0xbf_d100, 0x7700),
            (0xbf_d300, 0xff00),
            (0xdf_f096, 0x8210),
            (0xdf_f09e, 0x8100),
            (0xdf_f024, 0x8006),
            (0xdf_f024, 0x8006),
        ]
        .into_iter()
        .enumerate()
        {
            c.schedule(id, Tick(i as u64 + 1), Input::Write(a, Lanes::Both, v))
                .unwrap();
            c.run_for(1).unwrap();
        }
        c.run_for(6200).unwrap();
        assert_eq!(c.pins().unwrap().intreq, 2);
        c.suspend().unwrap();
        let snapshot = c
            .capture()
            .unwrap()
            .copy_with_disk(&rom, &mut spare, Some(&mut scratch))
            .unwrap();
        assert_eq!(snapshot.chip_word(0), Some(0xaaaa));
    });
    assert_eq!(count, 0);
}

// WinUAE 877cde8b disk.cpp decode_amigados, standard DD geometry.
// Exercise both bit lanes, the track seam, and nonzero data checksums.
#[test]
fn adf_surface_preserves_data_and_clock_boundaries() {
    use rumiga_conformance::df0::{ADF_BYTES, encode_adf};
    use rumiga_core::TRACK_WORDS;
    let mut image = vec![0; ADF_BYTES];
    assert!(encode_adf(&image[1..]).is_none());
    image[..4].copy_from_slice(&0xa509_7390u32.to_be_bytes());
    image[511] = 1;
    image[ADF_BYTES - 1] = 1;
    let raw = encode_adf(&image).unwrap();
    let gap = TRACK_WORDS - 11 * 544;
    let word = |i: usize| (u32::from(raw[i]) << 16 | u32::from(raw[i + 1])) & 0x5555_5555;
    for (n, sector) in image.as_chunks::<512>().0.iter().enumerate() {
        let start = (n / 11) * TRACK_WORDS + gap + (n % 11) * 544;
        assert_eq!(&raw[start + 2..start + 4], &[0x4489, 0x4489]);
        let id = (word(start + 4) << 1) | word(start + 6);
        assert_eq!(
            id.to_be_bytes(),
            [
                255,
                u8::try_from(n / 11).unwrap(),
                u8::try_from(n % 11).unwrap(),
                u8::try_from(11 - n % 11).unwrap()
            ]
        );
        for (i, payload) in sector.as_chunks::<4>().0.iter().enumerate() {
            let odd = start + 32 + i * 2;
            assert_eq!(
                (word(odd) << 1) | word(odd + 256),
                u32::from_be_bytes(*payload)
            );
        }
        for range in [4..28, 28..544] {
            assert_eq!(range.step_by(2).fold(0, |v, i| v ^ word(start + i)), 0);
        }
    }
    assert_eq!(raw[gap + 544], 0x2aaa);
    assert_eq!(raw[159 * TRACK_WORDS], 0x2aaa);
    assert_eq!(raw[0], 0xaaaa);
}

// WinUAE 877cde8b and FS-UAE 3.2.35, A500, cold DD already present.
// Both report /CHNG and /WPRO high on selection, including before STEP.
#[test]
fn cold_media_is_not_a_live_exchange() {
    use rumiga_core::{
        A500, DISK_WORDS, KIB, MachineController, Medium, Prepared,
        probe::{Model, Probe, Trace},
    };
    let image = rumiga_conformance::rom(0xfc_0008, include_str!("../roms/df0-status.hex"));
    let mut ram = vec![0; 512 * KIB];
    let mut words = vec![0; DISK_WORDS];
    let mut machine = Prepared::new(A500[0], &image, &mut ram)
        .unwrap()
        .with_disk(Medium::writable(&mut words).unwrap());
    machine.set_disk_cell(insertion_cell()).unwrap();
    let mut c = MachineController::default();
    let id = c.start(machine).unwrap();
    let mut trace = Trace::default();
    c.connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    for (steps, tick, pins) in [(7, 864, 0xee), (3, 1224, 0xee), (2, 1464, 0xfe)] {
        for _ in 1..steps {
            trace.clear();
            c.step_cpu(&mut trace).unwrap();
        }
        trace.clear();
        let state = c.step_cpu(&mut trace).unwrap();
        assert_eq!((state.end.0, state.d0), (tick, pins));
    }
}
