//! Synthetic disk experiments. See cases/disk for the measurement boundaries.
use crate::rom;
use rumiga_core::{
    A500, DISK_WORDS, KIB, MachineController, Medium, PinsView, Prepared, TRACK_WORDS,
    probe::{Edge, Trace},
};

pub const CASES: [(&str, &str); 23] = [
    ("phaseselect", include_str!("../cases/disk/phaseselect.txt")),
    ("phaseread", include_str!("../cases/disk/phaseread.txt")),
    ("phaseedge", include_str!("../cases/disk/phaseedge.txt")),
    ("phasestep", include_str!("../cases/disk/phasestep.txt")),
    ("phaseidle", include_str!("../cases/disk/phaseidle.txt")),
    ("phasehold", include_str!("../cases/disk/phasehold.txt")),
    ("phaseclock", include_str!("../cases/disk/phaseclock.txt")),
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

pub const SEED: u32 = 34952;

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

const SECTORS: usize = 11;
const WORDS: usize = 544;
const GAP_WORDS: usize = TRACK_WORDS - SECTORS * WORDS;
const MASK: u32 = 0x5555_5555;
pub const ADF_BYTES: usize = 160 * SECTORS * 512;

/// Attach the gap geometry used by `encode_adf` to a disposable surface.
pub fn adf_medium(surface: &mut [u16]) -> Option<Medium<'_>> {
    Medium::writable(surface)?.with_index_gap(GAP_WORDS)
}

const fn put(dst: &mut [u16], at: usize, value: u32) {
    let [a, b, c, d] = value.to_be_bytes();
    dst[at] = u16::from_be_bytes([a, b]);
    dst[at + 1] = u16::from_be_bytes([c, d]);
}

const fn split(dst: &mut [u16], at: usize, distance: usize, value: u32) -> u32 {
    let (odd, even) = ((value >> 1) & MASK, value & MASK);
    put(dst, at, odd);
    put(dst, at + distance, even);
    odd ^ even
}

const fn preamble(previous: u16) -> u16 {
    if previous & 1 == 0 { 0xaaaa } else { 0x2aaa }
}

/// Encode a standard 80-cylinder double-sided `AmigaDOS` ADF for the
/// host fixture. See `WinUAE` 877cde8b disk.cpp `decode_amigados`.
#[must_use]
pub fn encode_adf(data: &[u8]) -> Option<Vec<u16>> {
    if data.len() != ADF_BYTES {
        return None;
    }
    let mut surface = vec![0xaaaa; DISK_WORDS];
    let mut sectors = data.as_chunks::<512>().0.iter();
    for (track, words) in (0u8..).zip(surface.as_chunks_mut::<TRACK_WORDS>().0.iter_mut()) {
        let mut previous = 0;
        for (sector, raw) in (0u8..).zip(words[GAP_WORDS..].as_chunks_mut::<WORDS>().0.iter_mut()) {
            raw[0] = preamble(previous);
            raw[2..4].fill(0x4489);
            let id = u32::from_be_bytes([255, track, sector, 11 - sector]);
            let header = split(raw, 4, 2, id);
            split(raw, 24, 2, header);
            let mut checksum = 0;
            for (i, &bytes) in sectors.next()?.as_chunks::<4>().0.iter().enumerate() {
                checksum ^= split(raw, 32 + 2 * i, 256, u32::from_be_bytes(bytes));
            }
            split(raw, 28, 2, checksum);
            previous = 0;
            for word in &mut raw[4..] {
                let bits = *word & 0x5555;
                let clocks = !(bits << 1 | bits >> 1 | previous << 15) & 0xaaaa;
                *word = bits | clocks;
                previous = bits & 1;
            }
        }
        words[0] = preamble(previous);
    }
    Some(surface)
}

fn blank() -> Vec<u16> {
    encode_adf(&vec![0; ADF_BYTES]).expect("blank DD geometry")
}

/// # Panics
/// The named fixture must contain valid 68000 words and fit the ROM.
#[must_use]
pub fn program(name: &str) -> Vec<u8> {
    if let Some((_, fields)) = include_str!("../roms/df0-phase.txt")
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|&(key, _)| key == name)
    {
        return crate::pal::program(fields.split_whitespace());
    }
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
        .with_disk(adf_medium(&mut disk).unwrap());
    if reader == Reader::Buffered {
        board = board.with_buffered_dd(SEED);
    }
    board.set_disk_cell(cell).unwrap();
    c.start(board).unwrap();
    let mut bus = Vec::new();
    let mut requests = Vec::new();
    let stimulus =
        (name == "eject").then_some((rumiga_core::Tick(564_784), rumiga_core::Input::Eject));
    let rows = crate::pal::run(&mut c, &image, stimulus, |trace, before| {
        collect(trace, before, &mut bus, &mut requests);
    });
    (rows, bus, requests)
}

// The frozen grant trace alone cannot detect a lost partial cell.
// Exercise the same collision as the board test through a real CPU grant.
#[test]
fn phaseedge_retains_tail_at_next_dispatch() {
    use rumiga_core::probe::{Model, Probe};
    let image = program("phaseedge");
    let mut disk = blank();
    let mut ram = vec![0; 512 * KIB];
    let mut board = Prepared::new(A500[0], &image, &mut ram)
        .unwrap()
        .with_buffered_dd(SEED)
        .with_disk(adf_medium(&mut disk).unwrap());
    board.set_disk_cell(insertion_cell()).unwrap();
    let mut c = MachineController::default();
    let id = c.start(board).unwrap();
    let mut trace = Trace::default();
    let mut at = c
        .connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    while at.0 < 10928 {
        trace.clear();
        at = c.step_cpu(&mut trace).unwrap().end;
    }
    assert_eq!(at.0, 10928);
    assert_eq!(c.drive().unwrap().position(), (29737, 16));
}
