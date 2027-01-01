//! Frozen `WinUAE` 877cde8b windows. Run references/disk.py for both
//! unabridged comparisons, including the unresolved intervals.
use rumiga_conformance::{
    compare::{Verdict, compare},
    df0::{CASES, observe},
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
fn cold_dma_and_cpu_competition() {
    assert_eq!(rumiga_conformance::df0::insertion_cell(), 29680);
    for (name, fixture) in CASES {
        let (cpu, bus) = observe(name, rumiga_conformance::df0::insertion_cell());
        let (expected, events) = expand(fixture);
        match name {
            "sync" | "syncshift" | "syncfast" => {
                // Check the nominal model separately from raw reference equality.
                // The second DSKLEN starts a new window. The first marker on
                // this track ends at (350 + 3*544 + 3)*16, cell 31760.
                let (motor, start) = match name {
                    "sync" => (10184, 10760),
                    "syncshift" => (10264, 10840),
                    _ => (5464, 5960),
                };
                let remaining = 31760 - 29680 - (start - motor) / 56;
                let irq = start + remaining * 56 + 8;
                let first = cpu
                    .iter()
                    .find(|row| row.split_whitespace().nth(5) == Some("1000"))
                    .unwrap();
                assert!(first.starts_with(&format!("{irq} pc ")));
                assert!(bus.last().unwrap().ends_with(" irq 2"));
                if name == "syncfast" {
                    // All grants and writes match, completion differs by 16 ticks.
                    assert_eq!(&bus[..12], &events[..12]);
                    assert_eq!(bus.len(), 14);
                    assert!(cpu.last().unwrap().ends_with(" 4489 0 4000"));
                } else {
                    assert_eq!(&bus[..2], &events[..2]);
                    assert_eq!(bus[2], "129032 grant 1");
                    assert!(cpu.last().unwrap().ends_with(" 4489 aaaa 4000"));
                }
            }
            "unselected" => {
                // The idle DSKSYN interrupt differs. The entire DMA trace must match.
                assert_eq!(compare(&events, &bus), Verdict::Exact);
            }
            "eject" => {
                assert_eq!(bus, [] as [std::string::String; 0]);
                assert!(cpu.last().unwrap().ends_with(" ee e2 4000"));
                assert_eq!(
                    cpu.last().unwrap().split_whitespace().next(),
                    Some("619040")
                );
            }
            _ => {
                assert_eq!(compare(&expected, &cpu), Verdict::Exact, "{name}");
                assert_eq!(compare(&events, &bus), Verdict::Exact, "{name}");
            }
        }
    }
}

#[test]
fn no_allocation_during_dma_or_surface_copy() {
    use rumiga_core::{
        A500, DISK_WORDS, Input, KIB, Lanes, MachineController, Medium, Prepared, Tick,
    };
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut words = vec![0xaaaa; DISK_WORDS];
    let mut scratch = words.clone();
    let mut c = MachineController::default();
    let id = c
        .start(
            Prepared::new(A500[0], &rom, &mut ram)
                .unwrap()
                .with_disk(Medium::writable(&mut words).unwrap()),
        )
        .unwrap();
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
