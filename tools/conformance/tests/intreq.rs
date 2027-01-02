// Device-order controls and the EXTER sampling window. See cases/interrupts.
use rumiga_conformance::rom;
use rumiga_core::{
    A500, DISK_WORDS, Input, KIB, Lanes, MachineController, Medium, Prepared, Reply, TRACK_WORDS,
    Tick,
    probe::{Edge, Model, Probe, Trace},
};
use rumiga_paula::{EXTER, PORTS};

const READ: &str = "3039 00df f01e "; // MOVE.W INTREQR,D0
const INTREQR: u32 = 0xdf_f01e;

#[derive(Default)]
struct Capture {
    reads: Vec<(u64, u32)>,
    irq: [Option<u64>; 2],
    request: [Option<u64>; 2],
    level_six: Option<u64>,
}

// Retain actual data strobes, not the value of INTREQ at instruction retirement.
fn capture(c: &mut MachineController<'_>, count: usize) -> Capture {
    let mut trace = Trace::default();
    c.connect(c.generation(), Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    let mut result = Capture::default();
    for _ in 0..648 {
        trace.clear();
        let step = c.step_cpu(&mut trace).unwrap();
        assert!(!trace.overflowed());
        for &(tick, pins) in trace.changes() {
            for (i, bit) in [PORTS, EXTER].into_iter().enumerate() {
                if pins.irq[i] {
                    result.irq[i].get_or_insert(tick.0);
                }
                if pins.intreq & bit != 0 {
                    result.request[i].get_or_insert(tick.0);
                }
            }
            if pins.ipl == 6 {
                result.level_six.get_or_insert(tick.0);
            }
        }
        for &(tick, event) in trace.events() {
            if let Edge::Strobe(INTREQR, value) = event {
                assert_eq!(step.d0, value);
                result.reads.push((tick.0, value));
            }
        }
        if result.reads.len() == count {
            return result;
        }
    }
    panic!("missing INTREQR read");
}

#[test]
fn masked_timer_acknowledgements_match_a500_ecs() {
    // Reduced vAmigaTS intreqcia1..4. Both timer A one-shots start on TAHI.
    let source = include_str!("../roms/irq-intreq.hex").replace("\r\n", "\n");
    let blocks: Vec<_> = source.trim().split("\n\n").collect();
    let [setup, read, paula, cias] = blocks[..] else {
        panic!("invalid program")
    };
    let cases = include_str!("../cases/interrupts/intreq.txt");
    assert_eq!(cases.lines().count(), 4);
    for line in cases.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let [order, tick, value] = fields[..] else {
            panic!("invalid case")
        };
        let ack = order
            .split('-')
            .map(|device| match device {
                "paula" => paula,
                "cias" => cias,
                _ => panic!("unknown device"),
            })
            .collect::<Vec<_>>()
            .join(" ");
        // Match the existing WinUAE cold timer probes. Early CIA accesses
        // during reset are outside its cycle-accurate mode.
        let program = format!("{}{setup} {read} {ack} {read} 60fe", "4e71 ".repeat(600));
        let rom = rom(0xfc_0008, &program);
        let mut ram = vec![0; 512 * KIB];
        let mut c = MachineController::default();
        c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
            .unwrap();
        let result = capture(&mut c, 2);
        let last = (
            tick.parse::<u64>().unwrap(),
            u32::from_str_radix(value, 16).unwrap(),
        );
        assert_eq!(result.reads, [(11_008, 0x2008), last], "{order}");
        assert_eq!(result.irq, [Some(10_424), Some(10_784)]);
        assert_eq!(result.request, [Some(10_432), Some(10_792)]);
        assert_eq!(result.level_six, None);
    }
}

fn index_board<'a>(
    rom: &'a [u8],
    ram: &'a mut [u8],
    disk: &'a [u16],
    cells: usize,
) -> MachineController<'a> {
    let mut board = Prepared::new(A500[0], rom, ram)
        .unwrap()
        .with_disk(Medium::protected(disk).unwrap());
    board.set_disk_cell(TRACK_WORDS * 16 - cells).unwrap();
    let mut c = MachineController::default();
    c.start(board).unwrap();
    c
}

#[test]
fn cpu_selected_drive_brackets_the_index_request() {
    // Program CIAB PRB/DDRB, enable FLAG and EXTER, then select DF0 at 544.
    let setup = "13fc 007f 00bf d100 13fc 00ff 00bf d300 13fc 0090 00bf dd00
                 33fc e000 00df f09a 13fc 0077 00bf d100";
    let rom = rom(0xfc_0008, &format!("{setup} {}60fe", READ.repeat(6)));
    let disk = vec![0; DISK_WORDS];
    for cells in 5..=7 {
        let mut ram = vec![0; 512 * KIB];
        let mut c = index_board(&rom, &mut ram, &disk, cells);
        let result = capture(&mut c, 6);
        let irq = 544 + 56 * u64::try_from(cells).unwrap();
        assert_eq!(result.irq[1], Some(irq));
        assert_eq!(result.level_six, Some(irq + 8));
        for (i, &(tick, value)) in result.reads.iter().enumerate() {
            assert_eq!(tick, 624 + 64 * u64::try_from(i).unwrap());
            // These legal reads miss the interval where the hypotheses differ.
            assert!(!(irq + 4..irq + 8).contains(&tick));
            assert_eq!(value, if tick > irq { u32::from(EXTER) } else { 0 });
        }
    }
}

#[test]
fn scripted_drive_phase_resolves_the_four_tick_window() {
    // Deliberately move motor select off the normal E grid. Only the setup
    // uses scripted strobes. The 68000 still performs every INTREQR read.
    let rom = rom(0xfc_0008, &format!("{}60fe", READ.repeat(4)));
    let disk = vec![0; DISK_WORDS];
    for select in 8..=16 {
        let mut ram = vec![0; 512 * KIB];
        let mut c = index_board(&rom, &mut ram, &disk, 5);
        let mut now = 0;
        for (at, addr, lane, word) in [
            (1, 0xbf_d100, Lanes::Upper, 0x7f00),
            (2, 0xbf_d300, Lanes::Upper, 0xff00),
            (3, 0xbf_dd00, Lanes::Upper, 0x9000),
            (4, 0xdf_f09a, Lanes::Both, 0xe000),
            (select, 0xbf_d100, Lanes::Upper, 0x7700),
        ] {
            c.schedule(c.generation(), Tick(at), Input::Write(addr, lane, word))
                .unwrap();
            assert_eq!(
                c.run_for(at - now).unwrap().observation,
                Some((Tick(at), Reply::Applied))
            );
            now = at;
        }
        c.run_for(32 - now).unwrap();
        let result = capture(&mut c, 4);
        let irq = select + 280;
        assert_eq!(result.irq[1], Some(irq));
        assert_eq!(result.level_six, Some(irq + 8));
        let expected = if irq + 8 <= 296 { u32::from(EXTER) } else { 0 };
        assert_eq!(result.reads[3], (296, expected), "IRQ at {irq}");
    }
}
