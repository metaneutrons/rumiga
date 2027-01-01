// Driven A500 pins, independent of CPU setup. See cases/interrupts.
use Input::{DiskAccept, DiskWord, Read, Write};
use Lanes::{Both, Lower, Upper};
use Reply::{Applied, Busy, Data, NoSelect};
use rumiga_core::{A500, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

fn bench<'a>(rom: &'a [u8], ram: &'a mut [u8]) -> MachineController<'a> {
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], rom, ram).unwrap()).unwrap();
    c
}

fn drive(c: &mut MachineController<'_>, at: u64, input: Input, want: Reply) {
    let now = c.run_for(0).unwrap().end.0;
    c.schedule(c.generation(), Tick(at), input).unwrap();
    let out = c.run_for(at - now).unwrap();
    assert_eq!(out.observation, Some((Tick(at), want)));
}

#[test]
fn cia_lanes_overlay_and_unsupported_registers() {
    let mut rom = vec![0; 256 * KIB];
    rom[1] = 7;
    let mut ram = vec![0; 512 * KIB];
    let mut c = bench(&rom, &mut ram);
    for (i, (input, reply)) in [
        (Write(0xbf_e200, Upper, 0x100), NoSelect),
        (Read(0), Data(7)),
        (Write(0xbf_e200, Lower, 1), Applied),
        (Read(0), Data(0)),
        (Write(0xbf_e000, Lower, 1), Applied),
        (Read(0), Data(7)),
        (Write(0xbf_d200, Lower, 0xff), NoSelect),
        (Write(0xbf_d200, Upper, 0x5500), Applied),
        (Read(0xbf_d200), Data(0x5500)),
        (Write(0xbf_eb00, Lower, 0xff), NoSelect),
        (Read(0xbf_db00), NoSelect),
        (Write(0xdf_f09a, Both, 0xc008), Applied),
        (Read(0xdf_f01c), Data(0x4008)),
        (Write(0xdf_f09c, Lower, 8), NoSelect),
        (Read(0xdf_f01e), Data(0)),
    ]
    .into_iter()
    .enumerate()
    {
        drive(&mut c, i as u64 + 1, input, reply);
    }
}

#[test]
fn sync_sources_share_phase_but_have_independent_count_and_alarm_edges() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = bench(&rom, &mut ram);
    for (i, input) in [
        Write(0xbf_e800, Lower, 1),
        Write(0xbf_d800, Upper, 0x100),
        Write(0xbf_ef00, Lower, 0x80),
        Write(0xbf_df00, Upper, 0x8000),
        Write(0xbf_e800, Lower, 2),
        Write(0xbf_d800, Upper, 0x200),
        Write(0xbf_ed00, Lower, 0x84),
        Write(0xbf_dd00, Upper, 0x8400),
        Write(0xdf_f09a, Both, 0xe008),
    ]
    .into_iter()
    .enumerate()
    {
        drive(&mut c, i as u64 + 1, input, Applied);
    }
    drive(&mut c, 127, Input::VsyncEnd, Applied);
    drive(&mut c, 128, Input::HsyncEnd, Applied);
    drive(&mut c, 129, Input::VsyncEnd, Busy);
    drive(&mut c, 439, Read(0xbf_e800), Data(1));
    drive(&mut c, 440, Read(0xbf_e800), Data(2));
    drive(&mut c, 599, Read(0xbf_d800), Data(0x100));
    drive(&mut c, 600, Read(0xbf_d800), Data(0x200));
    drive(&mut c, 663, Read(0xbf_ed00), Data(0));
    c.run_for(1).unwrap();
    assert_eq!(c.pins().unwrap().irq, [true, false]);
    assert_eq!(c.suspend().unwrap(), Tick(664));
    let state = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    c.resume().unwrap();
    finish_alarm(&mut c);
    let _retired = c.change(c.generation()).unwrap().restore(state);
    c.resume().unwrap();
    finish_alarm(&mut c);
}
fn finish_alarm(c: &mut MachineController<'_>) {
    drive(c, 671, Read(0xdf_f01e), Data(0));
    drive(c, 672, Read(0xdf_f01e), Data(8));
    assert_eq!(c.pins().unwrap().ipl, 2);
    // A held source must return without another terminal count.
    drive(c, 673, Write(0xdf_f09c, Both, 8), Applied);
    drive(c, 680, Read(0xdf_f01e), Data(0));
    drive(c, 681, Read(0xdf_f01e), Data(8));
    drive(c, 682, Read(0xbf_ed00), Data(0x84));
    drive(c, 683, Read(0xbf_ed00), Data(0));
    assert_eq!(c.pins().unwrap().irq, [false, false]);
    drive(c, 824, Read(0xbf_dd00), Data(0x8400));
    drive(c, 832, Read(0xdf_f01e), Data(0x2008));
    assert_eq!(c.pins().unwrap().ipl, 6);
    drive(c, 833, Write(0xdf_f09c, Both, 0x2000), Applied);
    drive(c, 840, Read(0xdf_f01e), Data(8));
    assert_eq!(c.pins().unwrap().ipl, 6);
    c.run_for(1).unwrap();
    assert_eq!(c.pins().unwrap().ipl, 2);
}

#[test]
fn pending_disk_accept_and_full_fifo_survive_suspend() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = bench(&rom, &mut ram);
    drive(&mut c, 1, DiskAccept, Busy);
    for word in 1..=3u16 {
        drive(&mut c, u64::from(word) + 1, DiskWord(word), Applied);
    }
    drive(&mut c, 5, DiskWord(4), Busy);
    c.schedule(c.generation(), Tick(8), DiskAccept).unwrap();
    assert_eq!(c.pins().unwrap().disk_word, Some(1));
    c.suspend().unwrap();
    let state = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    c.resume().unwrap();
    let finish = |c: &mut MachineController<'_>| {
        assert_eq!(c.run_for(3).unwrap().observation, Some((Tick(8), Data(1))));
        drive(c, 9, DiskWord(4), Applied);
        for word in 2..=4u16 {
            drive(c, u64::from(word) + 8, DiskAccept, Data(word));
        }
        assert_eq!(c.pins().unwrap().disk_word, None);
    };
    finish(&mut c);
    let _retired = c.change(c.generation()).unwrap().restore(state);
    c.resume().unwrap();
    finish(&mut c);
}
/// PAL OCS `WinUAE` 877cde8b, custom.cpp `check_hsyncs_hardwired`.
/// The two TOD inputs must run even without scripted sync or CPU activity.
#[test]
fn raster_drives_sync_ends_through_the_tod_pipelines() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = bench(&rom, &mut ram);
    drive(&mut c, 1, Write(0xbf_e800, Lower, 0), Applied);
    drive(&mut c, 2, Write(0xbf_d800, Upper, 0), Applied);
    for (tick, reg, value) in [
        (599, 0xbf_d800, 0),
        (600, 0xbf_d800, 0x100),
        (2519, 0xbf_d800, 0x100),
        (2520, 0xbf_d800, 0x200),
        (7799, 0xbf_e800, 0),
        (7800, 0xbf_e800, 1),
        (574_359, 0xbf_e800, 1),
        (574_360, 0xbf_e800, 2),
        (574_361, 0xbf_d900, 0x100),
        (574_362, 0xbf_d800, 0x3c00),
    ] {
        drive(&mut c, tick, Read(reg), Data(value));
    }
}

// WinUAE 877cde8b, PAL, no genlock. A VSYNC-end transfer already
// launched at 7408 must finish even after external sync is selected.
#[test]
fn restore_pending_vertical_sync_and_held_beam() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = bench(&rom, &mut ram);
    drive(&mut c, 1, Write(0xbf_e800, Lower, 0), Applied);
    drive(&mut c, 2, Write(0xbf_d800, Upper, 0), Applied);
    drive(&mut c, 7416, Write(0xdf_f100, Both, 2), Applied);
    c.suspend().unwrap();
    let state = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    let finish = |c: &mut MachineController<'_>| {
        c.resume().unwrap();
        drive(c, 7799, Read(0xbf_e800), Data(0));
        drive(c, 7800, Read(0xbf_e800), Data(1));
        drive(c, 9200, Read(0xdf_f006), Data(0x0500));
        assert_eq!(c.run_for(4000).unwrap().e_edges, 100);
        drive(c, 13201, Read(0xbf_d800), Data(0x0400));
        drive(c, 13208, Write(0xdf_f100, Both, 0), Applied);
        drive(c, 13216, Read(0xdf_f006), Data(0x0500));
        drive(c, 13224, Read(0xdf_f006), Data(0x0501));
        drive(c, 14000, Read(0xbf_d800), Data(0x0500));
    };
    finish(&mut c);
    let _retired = c.change(c.generation()).unwrap().restore(state);
    finish(&mut c);
}

// PAL OCS, see cases/sync "TOD phase controls". The two programs put
// VSYNC end in the same four-E phase. Drive the edge directly to separate
// the register boundary from 68000 instruction and raster scheduling.
#[test]
fn tod_transfer_is_independent_of_polling_and_alarm_prediction() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    for alarm in [1, 2] {
        for poll in [false, true] {
            let mut board = bench(&rom, &mut ram);
            drive(&mut board, 1, Write(0xbf_e800, Lower, 0), Applied);
            drive(&mut board, 2, Write(0xbf_ef00, Lower, 0x80), Applied);
            drive(&mut board, 3, Write(0xbf_e800, Lower, alarm), Applied);
            // The initial zero matched the reset alarm. Clear that cause
            // separately so the final ICR still isolates the VSYNC pulse.
            drive(&mut board, 4, Read(0xbf_ed00), Data(4));
            let edge = 96;
            drive(&mut board, edge, Input::VsyncEnd, Applied);
            if poll {
                drive(&mut board, edge + 208, Read(0xbf_e800), Data(0));
                drive(&mut board, edge + 343, Read(0xbf_e800), Data(0));
            }
            for delay in [344, 448, 688] {
                drive(&mut board, edge + delay, Read(0xbf_e800), Data(1));
            }
            let cause = if alarm == 1 { 4 } else { 0 };
            drive(&mut board, edge + 689, Read(0xbf_ed00), Data(cause));
            assert!(!board.pins().unwrap().irq[0]);
        }
    }
}
