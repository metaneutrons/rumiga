//! Synthetic disk experiments. See cases/disk for the measurement boundaries.
use crate::rom;
use rumiga_core::{
    A500, DISK_WORDS, KIB, MachineController, Medium, PinsView, Prepared, TRACK_WORDS,
    probe::{Edge, Model, Probe, Trace},
};

pub const CASES: [(&str, &str); 16] = [
    ("read", include_str!("../cases/disk/read.txt")),
    ("write", include_str!("../cases/disk/write.txt")),
    ("latches", include_str!("../cases/disk/latches.txt")),
    ("one", include_str!("../cases/disk/one.txt")),
    ("zero", include_str!("../cases/disk/zero.txt")),
    ("abort", include_str!("../cases/disk/abort.txt")),
    ("arm", include_str!("../cases/disk/arm.txt")),
    ("sync", include_str!("../cases/disk/sync.txt")),
    ("syncshift", include_str!("../cases/disk/syncshift.txt")),
    ("syncwrap", include_str!("../cases/disk/syncwrap.txt")),
    ("syncack", include_str!("../cases/disk/syncack.txt")),
    ("syncfast", include_str!("../cases/disk/syncfast.txt")),
    ("unselected", include_str!("../cases/disk/unselected.txt")),
    ("race130", include_str!("../cases/disk/race130.txt")),
    ("race131", include_str!("../cases/disk/race131.txt")),
    ("eject", include_str!("../cases/disk/eject.txt")),
];

const SEED: u32 = 34952;

/// Initial angular position for the pinned A500 recorder.
///
/// `rndseed=34952`, `memory_pattern=false`. `WinUAE`
/// 877cde8b main.cpp xorshift32 and disk.cpp `drive_insert`. The four
/// insertions end on draws 9, 12, 14 and 16. Use only the final pair.
/// This is an input to a fresh board, independent of the guest program.
#[must_use]
pub fn insertion_cell() -> usize {
    let mut x = SEED;
    let mut draw = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x
    };
    for _ in 0..14 {
        draw();
    }
    ((draw() | (draw() << 16)) & 0x00ff_ffff) as usize % (TRACK_WORDS * 16)
}

// Blank DD ADF. Each sector consists of sync, odd/even header, zero
// label, header checksum, zero data checksum and zero payload.
fn blank() -> Vec<u16> {
    let mut surface = vec![0xaaaa; DISK_WORDS];
    for (track, words) in (0u8..).zip(surface.as_chunks_mut::<TRACK_WORDS>().0.iter_mut()) {
        for (sector, raw) in (0u8..).zip(
            words[TRACK_WORDS - 11 * 544..]
                .as_chunks_mut::<544>()
                .0
                .iter_mut(),
        ) {
            raw[2..4].fill(0x4489);
            let id = u32::from_be_bytes([255, track, sector, 11 - sector]);
            let (odd, even) = ((id >> 1) & 0x5555_5555, id & 0x5555_5555);
            for (offset, value) in [(4, odd), (6, even), (24, 0), (26, odd ^ even)] {
                let [a, b, c, d] = value.to_be_bytes();
                raw[offset] = u16::from_be_bytes([a, b]);
                raw[offset + 1] = u16::from_be_bytes([c, d]);
            }
            let mut last = true;
            for w in &mut raw[4..29] {
                *w &= 0x5555;
                for i in (0..16).rev().step_by(2) {
                    let data = *w & (1 << (i - 1)) != 0;
                    if !last && !data {
                        *w |= 1 << i;
                    }
                    last = data;
                }
            }
        }
    }
    surface
}

fn program(name: &str) -> Vec<u8> {
    if name == "latches" {
        return rom(
            0xfc_0008,
            &format!(
                "{}{} {}33fc 0020 00df f09c {}4e71 60fe",
                "4e71 ".repeat(600),
                include_str!("../roms/latches.hex"),
                "4e71 ".repeat(2200),
                "4e71 ".repeat(33000)
            ),
        );
    }
    let setup = include_str!("../roms/df0.hex").replace(
        "8100",
        if name.starts_with("sync") {
            "8500"
        } else {
            "8100"
        },
    );
    let setup = match name {
        "unselected" => setup.replace("13fc 0077", "13fc 007f"),
        "syncshift" => setup.replace("13fc 0077", "4e71 4e71 4e71 4e71 13fc 0077"),
        "syncfast" | "syncack" => setup
            .replace("33fc 8500 00df f09e", "")
            .replace("13fc 0077", "33fc 8500 00df f09e 13fc 0077"),
        _ => setup,
    };
    let body = if name == "eject" {
        format!(
            "13fc 0076 00bf d100 13fc 0077 00bf d100 1039 00bf e001 {}1239 00bf e001 4e71",
            "4e71 ".repeat(38000)
        )
    } else {
        let length = match name {
            "write" | "unselected" => 0xc006,
            "one" => 0x8001,
            "zero" => 0x8000,
            _ => 0x8006,
        };
        let start =
            format!("33fc {length:04x} 00df f024 ").repeat(if name == "arm" { 1 } else { 2 });
        let abort = if name == "abort" {
            "33fc 4000 00df f024 "
        } else {
            ""
        };
        let wait = match name {
            n if n.starts_with("sync") => "4e71 ".repeat(24000),
            "race130" | "race131" => format!(
                "{}3038 1000 {}",
                "4e71 ".repeat(if name == "race130" { 130 } else { 131 }),
                "4e71 ".repeat(650)
            ),
            _ => "4e71 ".repeat(650),
        };
        let sync = if name == "syncack" {
            "33fc 4489 00df f07e 33fc 1000 00df f09c "
        } else if name.starts_with("sync") {
            "33fc 4489 00df f07e "
        } else {
            ""
        };
        format!("{sync}{start}{abort}{wait}3038 1000 3238 100a 4e71")
    };
    rom(
        0xfc_0008,
        &format!(
            "{}{setup} {body} 60fe",
            "4e71 ".repeat(match name {
                "syncfast" | "syncack" => 300,
                "syncwrap" => 632,
                _ => 600,
            })
        ),
    )
}

fn collect(trace: &Trace, mut before: PinsView, bus: &mut Vec<String>, requests: &mut Vec<String>) {
    for &(at, edge) in trace.events() {
        if let Edge::Strobe(0xdf_f024, v) = edge {
            bus.push(format!("{} len {v:x}", at.0));
        }
    }
    for &(at, p) in trace.changes() {
        let t = at.0;
        if let Some(beat) = p.disk.pending
            && before.disk.pending.is_none()
        {
            bus.push(format!("{t} grant {:x}", beat.slot));
        }
        if !before.disk.block_pending && p.disk.block_pending {
            bus.push(format!("{t} end {:x}", before.disk.address));
        }
        if let Some(beat) = before.disk.pending
            && p.disk.address != before.disk.address
        {
            bus.push(format!("{t} ram {:x}", beat.address));
        }
        if p.intreq & 2 != 0 && before.intreq & 2 == 0 {
            bus.push(format!("{t} irq 2"));
        }
        let rising = p.intreq & !before.intreq & 0x1020;
        if rising != 0 {
            requests.push(format!("{t} request {rising:x}"));
        }
        before = p;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Spindle,
    Buffered,
}

/// # Panics
/// The start cell must be in range and the program must reach its terminal branch.
#[must_use]
pub fn observe(name: &str, cell: usize, reader: Reader) -> (Vec<String>, Vec<String>, Vec<String>) {
    let image = program(name);
    let mut disk = blank();
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let mut board = Prepared::new(A500[0], &image, &mut ram)
        .unwrap()
        .with_disk(Medium::writable(&mut disk).unwrap());
    if reader == Reader::Buffered {
        board = board.with_buffered_dd(SEED);
    }
    board.set_disk_cell(cell).unwrap();
    let id = c.start(board).unwrap();
    let mut trace = Trace::default();
    let mut at = c
        .connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    let r = trace.initial.unwrap();
    let inputs = c.pins().unwrap();
    let mut rows = vec![format!(
        "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
        at.0, r.pc, r.sr, inputs.intena, inputs.intreq, r.d0, r.d1, r.sp
    )];
    let mut bus = Vec::new();
    let mut requests = Vec::new();
    if name == "eject" {
        c.schedule(id, rumiga_core::Tick(564_784), rumiga_core::Input::Eject)
            .unwrap();
    }
    for _ in 0..40000 {
        trace.clear();
        let before = c.pins().unwrap();
        let step = c.step_cpu(&mut trace).unwrap();
        assert!(!trace.overflowed());
        collect(&trace, before, &mut bus, &mut requests);
        let p = c.pins().unwrap();
        at = step.end;
        rows.push(format!(
            "{} pc {:x} {:x} {:x} {:x} {:x} {:x} {:x}",
            at.0, step.next_pc, step.sr, p.intena, p.intreq, step.d0, step.d1, step.sp
        ));
        let offset = step.next_pc as usize & 0x3_ffff;
        if image[offset..offset + 2] == [0x60, 0xfe] {
            return (rows, bus, requests);
        }
    }
    panic!("No terminal branch")
}
