//! Frozen `WinUAE` 877cde8b windows. Run references/disk.py for both
//! unabridged comparisons, including direct request edges.
use rumiga_conformance::{
    compare::{Verdict, compare},
    df0::{CASES, Reader, insertion_cell, observe},
};

fn expand(golden: &str) -> (Vec<String>, Vec<String>) {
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

#[test]
fn buffered_dma_and_cpu_competition() {
    assert_eq!(insertion_cell(), 29680);
    for (name, fixture) in CASES {
        let (cpu, bus, requests) = observe(name, insertion_cell(), Reader::Buffered);
        if !name.starts_with("sync") {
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
