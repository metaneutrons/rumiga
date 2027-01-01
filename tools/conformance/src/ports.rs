//! Synthetic PAL port programs. Asterisk counts are runs of reset ROM NOPs.
use rumiga_core::{
    A500, Buttons, Direction, GamePort, Input, KIB, MachineController, PortInput, Prepared, Tick,
};
use std::fmt::Write;

/// # Panics
/// Every input case must have a name.
pub fn programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    named(include_str!("../roms/ports.txt"))
}

pub fn sync_programs() -> impl Iterator<Item = (&'static str, &'static str)> {
    named(include_str!("../roms/sync.txt"))
}

fn named(cases: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    cases.lines().map(|line| line.split_once(' ').unwrap())
}

/// Decode a port-zero mouse recording with at most one action per field.
/// # Errors
/// Reject malformed rows, repeated fields and unsupported contact changes.
pub fn recording(s: &str) -> Result<Vec<(u64, PortInput)>, String> {
    let mut lines = s.lines();
    if lines.next() != Some("rumiga.input-recording.v1") {
        return Err("unexpected input format".into());
    }
    let mut last = 0;
    let mut events = Vec::new();
    for line in lines {
        let mut words = line.split_whitespace();
        let field = words
            .next()
            .and_then(|v| v.parse().ok())
            .filter(|&n| n > last)
            .ok_or("reordered event")?;
        let mut value = || words.next().ok_or("missing input");
        let event = match (value()?, value()?, value()?) {
            ("mouse", x, y) => PortInput::Motion {
                dx: x.parse().map_err(|_| "invalid dx")?,
                dy: y.parse().map_err(|_| "invalid dy")?,
            },
            ("buttons", b @ ("0" | "1"), "0") => PortInput::Buttons(Buttons {
                fire: b == "1",
                ..Buttons::default()
            }),
            _ => return Err("unexpected event".into()),
        };
        if words.next().is_some() {
            return Err("extra input".into());
        }
        last = field;
        events.push((field, event));
    }
    Ok(events)
}

fn events(kind: &str, x: i16, y: i16, buttons: u8) -> Vec<(Tick, Input)> {
    let port = if kind == "stick" {
        GamePort::One
    } else {
        GamePort::Zero
    };
    // First PAL field marker in the WinUAE trace. Preserve contact order.
    // These guest programs are executing NOPs until all lines have settled.
    let mut list = Vec::new();
    let mut push = |signal| {
        let tick = Tick(564_784 + 16 * list.len() as u64);
        list.push((tick, Input::Port(port, signal)));
    };
    match kind {
        "none" => return list,
        "keys" => return vec![(Tick(512), Input::Key(0x20)), (Tick(528), Input::Key(0xa0))],
        "mouse" => push(PortInput::Motion { dx: x, dy: y }),
        "stick" => {
            for (i, direction) in [
                Direction::Left,
                Direction::Right,
                Direction::Up,
                Direction::Down,
            ]
            .into_iter()
            .enumerate()
            {
                if x & (1 << i) != 0 {
                    push(PortInput::Contact(direction, true));
                }
            }
        }
        _ => panic!("invalid source"),
    }
    push(PortInput::Buttons(Buttons {
        fire: buttons & 1 != 0,
        second: buttons & 2 != 0,
        third: false,
    }));
    list
}

/// # Panics
/// Fixture words and inputs must be valid and reach the terminal branch.
#[must_use]
pub fn observe(program: &str, floating: bool) -> Vec<String> {
    let mut fields = program.split_whitespace();
    let kind = fields.next().unwrap();
    let x = fields.next().unwrap().parse().unwrap();
    let y = fields.next().unwrap().parse().unwrap();
    let buttons = fields.next().unwrap().parse().unwrap();
    let mut words = String::new();
    for field in fields {
        if let Some(n) = field.strip_prefix('*') {
            words.push_str(&"4e71 ".repeat(n.parse().unwrap()));
        } else {
            write!(words, "{field} ").unwrap();
        }
    }
    words.push_str("60fe");
    let rom = crate::rom(0xfc_0008, &words);
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let setup = floating.then_some((
        Tick(33),
        Input::Port(GamePort::Zero, PortInput::Pullups(false)),
    ));
    let inputs = setup.into_iter().chain(events(kind, x, y, buttons));
    crate::pal::run(&mut board, &rom, inputs, |_, _| {})
}
