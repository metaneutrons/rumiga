//! The board fans the two DE-9 connectors out to three chips. Movement
//! changes the Denise counters, fire grounds PA6/7 and the other buttons
//! ground the P9/P5 inputs on Paula.
use crate::io::Io;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GamePort {
    Zero,
    One,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Buttons {
    pub fire: bool,
    pub second: bool,
    pub third: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PortInput {
    /// Completed quadrature steps since the last event.
    Motion {
        dx: i16,
        dy: i16,
    },
    /// A single contact edge. Preserve ordering across diagonal changes.
    Contact(Direction, bool),
    Buttons(Buttons),
    /// Whether P5 and P9 have pull-up resistors on the peripheral.
    Pullups(bool),
}

#[derive(Clone, Copy)]
pub struct Ports {
    contacts: [[bool; 4]; 2],
    fire: u8,
    ground: u8,
    pullups: u8,
}

impl Default for Ports {
    fn default() -> Self {
        // Commodore mouse on port 0 and a passive stick on port 1.
        Self {
            contacts: [[false; 4]; 2],
            fire: 0,
            ground: 0,
            pullups: 3,
        }
    }
}

impl Io {
    pub(crate) fn port_input(&mut self, port: GamePort, input: PortInput) {
        let n = port as usize;
        let second = port == GamePort::One;
        let pins = &mut self.ports;
        match input {
            PortInput::Motion { dx, dy } => self.denise.motion(second, dx, dy),
            PortInput::Contact(direction, down) => {
                pins.contacts[n][direction as usize] = down;
                self.denise.directions(second, pins.contacts[n]);
            }
            PortInput::Buttons(buttons) => {
                let fire = 0x40 << n;
                pins.fire = (pins.fire & !fire) | (u8::from(buttons.fire) * fire);
                let grounded = u8::from(buttons.third) | (u8::from(buttons.second) << 1);
                pins.ground = (pins.ground & !(3 << (2 * n))) | (grounded << (2 * n));
            }
            PortInput::Pullups(present) => {
                let mask = 3 << (2 * n);
                pins.pullups = (pins.pullups & !mask) | (u8::from(present) * mask);
            }
        }
    }

    pub(crate) fn pot_sample(&mut self, line: bool) {
        self.paula
            .pot_sample(self.ports.ground, self.ports.pullups, line);
    }
}

impl Ports {
    pub(crate) const fn pra(self, drive: u8) -> u8 {
        drive & !self.fire
    }
}
