//! Host-side crop and conversion of the raw OCS pin stream.
use rumiga_core::{
    A500, KIB, MachineController, Prepared,
    probe::{Model, Probe, Trace},
};

pub const WIDTH: usize = 752;
pub const HEIGHT: usize = 286;

/// # Panics
/// Every synthetic ROM needs a case name.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    include_str!("../roms/denise.txt")
        .lines()
        .map(|line| line.split_once(' ').unwrap())
}

const fn rgb565(rgb: u16) -> u16 {
    let r = (rgb >> 8) * 17;
    let g = ((rgb >> 4) & 15) * 17;
    let b = (rgb & 15) * 17;
    ((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)
}

const LINE: u64 = 227 * 8;
const FIRST: u64 = 25 * LINE + 32 + 184 * 2 + 2;
const LAST: u64 = FIRST + (HEIGHT as u64 - 1) * LINE + (WIDTH as u64 - 1) * 2;

/// One progressive PAL active window per observed vertical wrap.
/// The cold raster starts at VPOS 1 on tick 8. Subsequent fields
/// start at VPOS 0. Keep the last complete window across blanking.
#[derive(Default)]
pub struct Capture {
    first: Option<u64>,
    next: Option<u64>,
    current: Vec<u16>,
    complete: Vec<u16>,
    number: u64,
    completed: u64,
}

impl Capture {
    pub const fn wrap(&mut self, at: rumiga_core::Tick) {
        // The fixed broadcast crop can cross the Agnus wrap by 40
        // Hires dots. Keep its tail until the next active window.
        self.next = Some(at.0 + LINE + FIRST - 8);
    }

    pub fn dot(&mut self, tick: rumiga_core::Tick, rgb: u16) {
        if self.next.is_some_and(|start| tick.0 >= start) {
            self.first = self.next.take();
            self.current.clear();
            self.number += 1;
        }
        let first = self.first.unwrap_or(FIRST);
        if tick.0 >= first
            && tick.0 - first <= LAST - FIRST
            && (tick.0 - first) % LINE < WIDTH as u64 * 2
        {
            self.current.push(rgb565(rgb));
            if self.current.len() == WIDTH * HEIGHT {
                core::mem::swap(&mut self.complete, &mut self.current);
                self.completed = self.number + 1;
            }
        }
    }

    #[must_use]
    pub fn latest(&self) -> (u64, &[u16]) {
        (self.completed, &self.complete)
    }
}

/// The first output word ends two ticks after its leading edge. The PAL
/// reference crops 184 Hires samples from the left and starts on VPOS 26.
/// # Panics
/// The program must remain on the supported bus through the entire field.
#[must_use]
pub fn field(program: &str) -> Vec<u16> {
    let rom = crate::bitplanes::image(program);
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut trace = Trace::default();
    let mut at = board
        .connect(id, Probe::new(Model::M68000, 0), &mut trace)
        .unwrap();
    let mut capture = Capture::default();
    while at.0 < LAST {
        trace.clear();
        let step = board
            .step_cpu_with_output(&mut trace, |tick, rgb| capture.dot(tick, rgb))
            .unwrap();
        at = step.end;
        assert!(!trace.overflowed());
    }
    let field = capture.complete;
    assert_eq!(field.len(), WIDTH * HEIGHT);
    field
}
