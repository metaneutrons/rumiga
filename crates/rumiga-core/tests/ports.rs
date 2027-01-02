// PAL OCS cold register program "joytest", WinUAE 877cde8b
// inputdevice.cpp JOYTEST. CIA-B drive select and CIA-A fire share inputs.
use rumiga_core::{
    A500, Buttons, Error, GamePort, Input, KIB, Lanes, MachineController, PortInput, Prepared,
    Reply, Tick,
};

fn drive(board: &mut MachineController<'_>, at: u64, input: Input) -> Reply {
    let now = board.run_for(0).unwrap().end.0;
    board.schedule(board.generation(), Tick(at), input).unwrap();
    board.run_for(at - now).unwrap().observation.unwrap().1
}

#[test]
fn joytest_writes_both_upper_fields_and_leaves_phase_bits() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    assert_eq!(
        drive(&mut board, 1, Input::Write(0xdf_f036, Lanes::Both, 0xabcd)),
        Reply::Applied
    );
    for reg in [0x00a, 0x00c] {
        assert_eq!(
            drive(
                &mut board,
                reg,
                Input::Read(0xdf_f000 + u32::try_from(reg).unwrap())
            ),
            Reply::Data(0xa8cc)
        );
    }
}

#[test]
fn pot_output_and_sdr_readback() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    assert_eq!(
        drive(&mut board, 1, Input::Write(0xdf_f034, Lanes::Both, 0xff00)),
        Reply::Applied
    );
    assert_eq!(
        drive(&mut board, 2, Input::Read(0xdf_f016)),
        Reply::Data(0x5500)
    );
    assert_eq!(drive(&mut board, 3, Input::Read(0xbf_ec00)), Reply::Data(0));
}

#[test]
fn both_fire_lines_share_pra_with_df0() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let press = PortInput::Buttons(Buttons {
        fire: true,
        ..Buttons::default()
    });
    for (tick, event) in [
        (1, Input::Write(0xbf_d100, Lanes::Upper, 0x7f00)),
        (2, Input::Write(0xbf_d300, Lanes::Upper, 0xff00)),
        (3, Input::Write(0xbf_d100, Lanes::Upper, 0x7700)),
        (4, Input::Port(GamePort::Zero, press)),
        (5, Input::Port(GamePort::One, press)),
    ] {
        assert_eq!(drive(&mut c, tick, event), Reply::Applied);
    }
    assert_eq!(drive(&mut c, 6, Input::Read(0xbf_e000)), Reply::Data(0x23));
    drive(
        &mut c,
        7,
        Input::Port(GamePort::Zero, PortInput::Buttons(Buttons::default())),
    );
    assert_eq!(drive(&mut c, 8, Input::Read(0xbf_e000)), Reply::Data(0x63));
}

#[test]
fn secondary_buttons_ground_p9_and_p5_on_separate_sockets() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    drive(&mut c, 1, Input::Write(0xdf_f034, Lanes::Both, 0xff00));
    for (tick, port, second) in [(2, GamePort::Zero, true), (3, GamePort::One, false)] {
        let buttons = Buttons {
            fire: false,
            second,
            third: !second,
        };
        assert_eq!(
            drive(&mut c, tick, Input::Port(port, PortInput::Buttons(buttons))),
            Reply::Applied
        );
    }
    assert_eq!(
        drive(&mut c, 4, Input::Read(0xdf_f016)),
        Reply::Data(0x4100)
    );
    for (tick, port) in [(5, GamePort::Zero), (6, GamePort::One)] {
        drive(
            &mut c,
            tick,
            Input::Port(port, PortInput::Buttons(Buttons::default())),
        );
    }
    assert_eq!(
        drive(&mut c, 7, Input::Read(0xdf_f016)),
        Reply::Data(0x5500)
    );
}

#[test]
fn restore_mid_byte_with_a_pending_port_change() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    for (tick, reg, value) in [
        (1, 0xbf_ed00, 0x88),
        (2000, 0xbf_ee00, 0x40),
        (4600, 0xbf_ee00, 0),
    ] {
        assert_eq!(
            drive(&mut c, tick, Input::Write(reg, Lanes::Lower, value)),
            Reply::Applied
        );
    }
    c.run_for(5400).unwrap();
    c.schedule(
        id,
        Tick(11000),
        Input::Port(GamePort::One, PortInput::Motion { dx: -1, dy: 2 }),
    )
    .unwrap();
    assert_eq!(c.suspend().unwrap(), Tick(10000));
    let state = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    for restore in [None, Some(state)] {
        if let Some(snapshot) = restore {
            let _retired = c.change(id).unwrap().restore(snapshot);
        }
        c.resume().unwrap();
        assert_eq!(
            c.run_for(7652).unwrap().observation,
            Some((Tick(11000), Reply::Applied))
        );
        // ACK ends at 4600. The next 23 thirds end at 17653. Input stage
        // at 17664 and 17704, sync at 17728, data at 17744 and 17784, then
        // Paula at 17792.
        for (tick, sdr, icr, ports) in [
            (17653, 0, 0, 0),
            (17783, 0, 0, 0),
            (17784, 4, 0x88, 0),
            (17791, 4, 0x88, 0),
            (17792, 4, 0x88, 8),
        ] {
            let now = c.run_for(0).unwrap().end.0;
            c.run_for(tick - now).unwrap();
            let a = c.cia_serial().unwrap()[0];
            let pins = c.pins().unwrap();
            assert_eq!(
                (a.sdr, a.icr, pins.irq[0], pins.intreq & 8),
                (sdr, icr, icr != 0, ports),
                "at {tick}"
            );
        }
        for (tick, reg, val) in [
            (18501, 0xbf_ec00, 4),
            (18502, 0xbf_ed00, 0x88),
            (18503, 0xbf_ed00, 0),
            (18504, 0xdf_f00c, 0x2ff),
        ] {
            assert_eq!(drive(&mut c, tick, Input::Read(reg)), Reply::Data(val));
        }
        c.suspend().unwrap();
    }
}

#[test]
fn a_full_keyboard_does_not_block_port_input() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    for i in 1..=16 {
        assert_eq!(drive(&mut c, i, Input::Key(0x40)), Reply::Applied);
    }
    assert_eq!(c.schedule(id, Tick(17), Input::Key(0xc0)), Err(Error::Full));
    assert_eq!(
        drive(
            &mut c,
            17,
            Input::Port(GamePort::Zero, PortInput::Pullups(false))
        ),
        Reply::Applied
    );
    assert_eq!(
        drive(&mut c, 200_000, Input::Read(0xdf_f016)),
        Reply::Data(0)
    );
}

// WinUAE 877cde8b, rumiga_boundary. An input targets the actual
// vertical wrap, even when LOF extends the current field.
#[test]
fn port_replay_uses_the_next_actual_wrap() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    assert_eq!(
        drive(&mut board, 8, Input::Write(0xdf_f02a, Lanes::Both, 0x8000)),
        Reply::Applied
    );
    board
        .schedule_port_at_wrap(id, GamePort::Zero, PortInput::Motion { dx: 8, dy: 4 })
        .unwrap();
    assert_eq!(
        board.schedule(id, Tick(9), Input::Read(0xdf_f00a)),
        Err(Error::Full)
    );
    assert_eq!(board.run_for(566_599 - 8).unwrap().observation, None);
    let mut spare = vec![0; 512 * KIB];
    board.suspend().unwrap();
    let state = board
        .capture()
        .unwrap()
        .copy_into(&rom, &mut spare)
        .unwrap();
    let _retired = board.change(id).unwrap().restore(state);
    board.resume().unwrap();
    assert_eq!(
        board.run_for(1).unwrap().observation,
        Some((Tick(566_600), Reply::Applied))
    );
    assert_eq!(
        drive(&mut board, 566_601, Input::Read(0xdf_f00a)),
        Reply::Data(0x0408)
    );
}

// WinUAE 877cde8b, PAL keyboard_mode=0. Poll every 16 line
// services. A poll just after E sync misses the current data edge.
#[test]
fn polled_keyboard_restores_the_ack_and_aligns_the_serial_irq() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut board = MachineController::default();
    let machine = Prepared::new(A500[0], &rom, &mut ram)
        .unwrap()
        .with_polled_keyboard();
    let id = board.start(machine).unwrap();
    let write = |v| Input::Write(0xbf_ee00, Lanes::Lower, v);
    let icr = Input::Read(0xbf_ed00);
    let sdr = Input::Read(0xbf_ec00);
    assert_eq!(drive(&mut board, 1, Input::Key(0x20)), Reply::Applied);
    assert_eq!(drive(&mut board, 27_247, icr), Reply::Data(0));
    assert_eq!(drive(&mut board, 27_248, icr), Reply::Data(8));
    assert_eq!(drive(&mut board, 28_000, write(0x40)), Reply::Applied);
    board.suspend().unwrap();
    let saved = board
        .capture()
        .unwrap()
        .copy_into(&rom, &mut spare)
        .unwrap();
    let run = |c: &mut MachineController<'_>| {
        c.resume().unwrap();
        assert_eq!(drive(c, 30_000, write(0)), Reply::Applied);
        assert_eq!(drive(c, 56_304, sdr), Reply::Data(4));
        assert_eq!(drive(c, 56_305, icr), Reply::Data(8));
        assert_eq!(drive(c, 57_000, write(0x40)), Reply::Applied);
        assert_eq!(drive(c, 60_000, write(0)), Reply::Applied);
        assert_eq!(drive(c, 85_360, sdr), Reply::Data(2));
        assert_eq!(drive(c, 85_361, icr), Reply::Data(8));
        assert_eq!(drive(c, 86_000, write(0x40)), Reply::Applied);
        assert_eq!(drive(c, 89_000, write(0)), Reply::Applied);
        assert_eq!(
            drive(c, 90_000, Input::Write(0xbf_ed00, Lanes::Lower, 0x88)),
            Reply::Applied
        );
        assert_eq!(drive(c, 114_416, sdr), Reply::Data(0xbf));
        assert_eq!(drive(c, 114_503, icr), Reply::Data(0));
        assert_eq!(drive(c, 114_504, icr), Reply::Data(0x88));
        c.suspend().unwrap();
    };
    run(&mut board);
    let _retired = board.change(id).unwrap().restore(saved);
    run(&mut board);
}

// WinUAE 877cde8b custom.cpp fakehsync_handler and cia.cpp
// CIA_hsync_posthandler. Five regular services precede the hold at HP=0.
// Eleven more, spaced by a line from that edge, complete the first poll.
#[test]
fn keyboard_service_does_not_move_a_held_beam() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut board = MachineController::default();
    let machine = Prepared::new(A500[0], &rom, &mut ram)
        .unwrap()
        .with_polled_keyboard();
    board.start(machine).unwrap();
    assert_eq!(
        drive(&mut board, 7416, Input::Write(0xdf_f100, Lanes::Both, 2)),
        Reply::Applied
    );
    let icr = Input::Read(0xbf_ed00);
    let beam = Input::Read(0xdf_f006);
    assert_eq!(drive(&mut board, 9200, beam), Reply::Data(0x0500));
    assert_eq!(drive(&mut board, 29_055, icr), Reply::Data(0));
    assert_eq!(drive(&mut board, 29_056, icr), Reply::Data(8));
    assert_eq!(drive(&mut board, 29_057, beam), Reply::Data(0x0500));
}

// HRM Appendix G. A nominal third of a bit lasts 20 microseconds.
// This profile starts on the first board tick with no MCU delay.
#[test]
fn keyboard_waveform_and_external_count_share_the_same_pin() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    assert!(c.cia_serial().is_none());
    c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    for (tick, reg, data) in [(1, 4, 32), (2, 5, 0), (160, 14, 0x21)] {
        assert_eq!(
            drive(
                &mut c,
                tick,
                Input::Write(0xbf_e000 + reg * 256, Lanes::Lower, data)
            ),
            Reply::Applied
        );
    }
    for (tick, sp, cnt) in [
        (567, false, true),
        (568, false, false),
        (1135, false, false),
        (1136, false, true),
        (1703, true, true),
    ] {
        let now = c.run_for(0).unwrap().end.0;
        c.run_for(tick - now).unwrap();
        let [a, b] = c.cia_serial().unwrap();
        assert_eq!(
            (a.pins.sp, a.pins.cnt, a.sdr, a.icr),
            (sp, cnt, 0, 0),
            "at {tick}"
        );
        assert!(b.pins.sp && b.pins.cnt);
    }
    assert_eq!(drive(&mut c, 1704, Input::Read(0xbf_e400)), Reply::Data(31));
}

/// Run CIA-B accesses at the 68000's spacing of three E periods, which
/// absolute MOVE.B instructions reach on the cold A500. Return ICR and SDR.
fn cia_b(program: &[(u32, Option<u16>)]) -> u16 {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    let mut reads = 0;
    let mut tick = 24;
    for &(reg, value) in program {
        let at = 0xbf_d000 + reg * 256;
        if let Some(value) = value {
            let input = Input::Write(at, Lanes::Upper, value << 8);
            assert_eq!(drive(&mut c, tick, input), Reply::Applied);
        } else {
            let Reply::Data(word) = drive(&mut c, tick, Input::Read(at)) else {
                panic!("no CIA-B data");
            };
            reads = (reads << 8) | (word >> 8);
        }
        tick += 120;
    }
    reads
}

// vAmigaTS 119af0ad CIA/CIA/ser, A500 ECS photographs. PA0 and PA1 of
// CIA-B are wired to its own SP and CNT. Interrupts stay masked.
#[test]
fn cia_b_port_clocks_its_own_shift_register_like_the_photographs() {
    let clock = |bits: u8, count: u32| {
        (0..count).rev().flat_map(move |i| {
            let sp = u16::from(bits >> i) & 1;
            [(0, Some(sp)), (0, Some(sp | 2))]
        })
    };
    let start = [(0, Some(0)), (2, Some(0xff)), (12, Some(0x8f)), (13, None)];
    let read = [(13, None), (12, None)];

    let ser1: Vec<_> = start
        .into_iter()
        .chain(clock(0xa5, 8))
        .chain(read)
        .collect();
    assert_eq!(cia_b(&ser1), 0x00a5);

    // One more access lets the cause through.
    let mut late = ser1;
    late.insert(late.len() - 2, (3, Some(0)));
    assert_eq!(cia_b(&late), 0x08a5);

    // ser6 turns the port around in the access after the eighth clock.
    let ser6: Vec<_> = start
        .into_iter()
        .chain(clock(0xa5, 8))
        .chain([(14, Some(0x40)), (14, Some(0))])
        .chain(read)
        .collect();
    assert_eq!(cia_b(&ser6), 0x088f);
}

#[test]
fn cia_b_shift_register_output_is_readable_on_port_a() {
    let idle = [(14, Some(0x40)), (0, None), (14, Some(0)), (0, None)];
    assert_eq!(cia_b(&idle), 0xfeff);
}
