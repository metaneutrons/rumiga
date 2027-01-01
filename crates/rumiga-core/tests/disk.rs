// PAL OCS WinUAE 877cde8b, disk.cpp DSKLEN_2 and custom.cpp handle_dmal.
use rumiga_core::{A500, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

fn put(c: &mut MachineController<'_>, at: u64, address: u32, value: u16) {
    let now = c.run_for(0).unwrap().end.0;
    let lane = if address >> 12 == 0xbfd {
        Lanes::Upper
    } else {
        Lanes::Both
    };
    c.schedule(c.generation(), Tick(at), Input::Write(address, lane, value))
        .unwrap();
    assert_eq!(
        c.run_for(at - now).unwrap().observation,
        Some((Tick(at), Reply::Applied)),
        "{address:x}"
    );
}
#[test]
fn disk_control_and_double_enable() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    put(&mut c, 1, 0xbf_d100, 0x7f00);
    put(&mut c, 2, 0xbf_d300, 0xff00);
    put(&mut c, 3, 0xbf_d100, 0x7700);
    put(&mut c, 4, 0xdf_f096, 0x8210);
    put(&mut c, 5, 0xdf_f024, 0x8000);
    c.run_for(40).unwrap();
    assert_eq!(c.pins().unwrap().intreq, 0);
    put(&mut c, 46, 0xdf_f024, 0x8000);
    c.run_for(15).unwrap();
    assert_eq!(c.pins().unwrap().intreq, 0);
    c.run_for(1).unwrap();
    assert_eq!(c.pins().unwrap().intreq, 2);
}
use rumiga_core::{DISK_WORDS, Error, Medium, Mode};

fn bench<'a>(rom: &'a [u8], ram: &'a mut [u8], disk: Medium<'a>) -> MachineController<'a> {
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], rom, ram).unwrap().with_disk(disk))
        .unwrap();
    put(&mut c, 1, 0xbf_d100, 0x7f00);
    put(&mut c, 2, 0xbf_d300, 0xff00);
    put(&mut c, 3, 0xbf_d100, 0x7700);
    put(&mut c, 4, 0xdf_f096, 0x8210);
    put(&mut c, 5, 0xdf_f09e, 0x8100);
    c
}
fn read(c: &mut MachineController<'_>, at: u64, addr: u32) -> u16 {
    let now = c.run_for(0).unwrap().end.0;
    c.schedule(c.generation(), Tick(at), Input::Read(addr))
        .unwrap();
    let Some((_, Reply::Data(value))) = c.run_for(at - now).unwrap().observation else {
        panic!("missing read")
    };
    value
}
#[test]
fn eject_between_grant_and_commit_preserves_accepted_words() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut image = vec![0; DISK_WORDS];
    image[..2].copy_from_slice(&[0x1234, 0x5698]);
    let mut c = bench(&rom, &mut ram, Medium::protected(&image).unwrap());
    let id = c.generation();
    put(&mut c, 6, 0xdf_f020, 7);
    put(&mut c, 7, 0xdf_f022, 0xffff);
    put(&mut c, 8, 0xdf_f024, 0x8002);
    put(&mut c, 9, 0xdf_f024, 0x8002);
    c.run_for(1912 - 9).unwrap();
    assert_eq!(c.pins().unwrap().disk.pending.unwrap().address, 0x7_fffe);
    c.suspend().unwrap();
    let state = c.capture().unwrap();
    assert_eq!(state.chip_word(0x7_fffe), Some(0));
    let mut saved = Some(state.copy_into(&rom, &mut spare).unwrap());
    for pass in 0..2 {
        let generation = c.generation();
        if pass == 1 {
            assert!(matches!(c.eject(id), Err(Error::StaleGeneration)));
        }
        let removed = c.eject(generation).unwrap();
        assert_eq!(c.mode(), Mode::Suspended);
        assert!(matches!(c.eject(generation), Err(Error::DriveEmpty)));
        c.resume().unwrap();
        c.run_for(7).unwrap();
        assert!(c.pins().unwrap().disk.pending.is_some());
        c.run_for(1).unwrap();
        assert_eq!(c.pins().unwrap().disk.address, 0);
        c.run_for(31).unwrap();
        assert_eq!(c.pins().unwrap().intreq, 0);
        c.run_for(1).unwrap();
        assert_eq!(c.pins().unwrap().intreq, 2);
        c.suspend().unwrap();
        let state = c.capture().unwrap();
        assert_eq!(state.chip_word(0x7_fffe), Some(0x1234));
        assert_eq!(state.chip_word(0), Some(0x5698));
        assert!(state.medium().is_none());
        assert_eq!(removed.words()[0], 0x1234);
        if pass == 0 {
            let _retired = c.change(id).unwrap().restore(saved.take().unwrap());
        }
    }
}

#[test]
fn write_preserves_unaligned_neighbors_and_restores_mid_word() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = vec![0x99; 512 * KIB];
    let mut tracks = vec![0xffff; DISK_WORDS];
    let mut backup = tracks.clone();
    let mut c = bench(&rom, &mut ram, Medium::writable(&mut tracks).unwrap());
    let id = c.generation();
    c.schedule(id, Tick(6), Input::Overlay(false)).unwrap();
    c.run_for(1).unwrap();
    put(&mut c, 7, 0, 0x2536);
    put(&mut c, 8, 2, 0x7890);
    put(&mut c, 9, 0xdf_f024, 0xc002);
    put(&mut c, 10, 0xdf_f024, 0xc002);
    c.run_for(444).unwrap();
    c.suspend().unwrap();
    assert!(matches!(c.change(id), Err(Error::DirtyMedia)));
    let state = c.capture().unwrap();
    assert!(matches!(
        state.copy_into(&rom, &mut spare),
        Err(Error::DiskCapacity)
    ));
    assert_eq!(spare[0], 0x99);
    let saved = state
        .copy_with_disk(&rom, &mut spare, Some(&mut backup))
        .unwrap();
    let partial = saved.dirty_medium().unwrap()[0];
    let finish = |c: &mut MachineController<'_>| {
        c.resume().unwrap();
        // First available transmit edge is 112. The 32nd is 1848.
        c.run_for(1863 - 454).unwrap();
        assert_eq!(c.pins().unwrap().intreq, 0);
        c.run_for(1).unwrap();
        assert_eq!(c.pins().unwrap().intreq, 2);
        let disk = c.eject(c.generation()).unwrap();
        assert!(disk.dirty());
        assert_eq!(&disk.words()[..3], &[0x929b, 0x3c48, 0x7fff]);
        assert_ne!(disk.words()[0], partial);
        assert_eq!(disk.into_writable().unwrap().len(), DISK_WORDS);
    };
    finish(&mut c);
    let _retired = c.change(id).unwrap().restore(saved);
    finish(&mut c);
}

#[test]
fn sync_match_and_read_to_clear_byte_do_not_consume_fifo() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut image = vec![0; DISK_WORDS];
    image[..3].copy_from_slice(&[0x4489, 0x4abc, 0x5698]);
    let mut c = bench(&rom, &mut ram, Medium::protected(&image).unwrap());
    put(&mut c, 6, 0xdf_f07e, 0x4489);
    put(&mut c, 7, 0xdf_f09e, 0x8400);
    put(&mut c, 8, 0xdf_f024, 0x8003);
    put(&mut c, 9, 0xdf_f024, 0x8003);
    assert_eq!(read(&mut c, 10, 0xdf_f010), 0x500);
    assert_eq!(read(&mut c, 11, 0xdf_f002), 0x210);
    // The drive delivers the sixteenth pulse at 899. The receive
    // window closes at 9 + 16 * 56, six ticks later.
    assert_eq!(read(&mut c, 899, 0xdf_f01a), 0xc044);
    assert_eq!(read(&mut c, 905, 0xdf_f01a), 0xd089);
    assert_eq!(read(&mut c, 906, 0xdf_f01a), 0x5089);
    assert_eq!(read(&mut c, 912, 0xdf_f01e), 0);
    assert_eq!(read(&mut c, 913, 0xdf_f01e), 0x1000);
    assert_eq!(read(&mut c, 1801, 0xdf_f01a), 0xc0bc);
    assert_eq!(c.pins().unwrap().disk_word, Some(0x4abc));
    put(&mut c, 1802, 0xdf_f024, 0x4000);
    c.run_for(3000).unwrap();
    assert_eq!(c.pins().unwrap().disk_word, None);
    assert_eq!(c.pins().unwrap().intreq, 0x1000);
    assert_eq!(c.pins().unwrap().disk.address, 0);
}

#[test]
fn disk_change_needs_a_step_with_media_inserted() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let image = vec![0; DISK_WORDS];
    let mut c = bench(&rom, &mut ram, Medium::protected(&image).unwrap());
    let id = c.generation();
    let Err((Error::DriveOccupied, other)) = c.insert(id, Medium::protected(&image).unwrap())
    else {
        panic!()
    };
    // No disk change at cold reset. /WPRO and /TK0 are both asserted.
    assert_eq!(read(&mut c, 6, 0xbf_e000) & 0x1c, 4);
    let _disk = c.eject(id).unwrap();
    assert_eq!(read(&mut c, 7, 0xbf_e000) & 0x1c, 0);
    put(&mut c, 8, 0xbf_d100, 0x7600);
    put(&mut c, 9, 0xbf_d100, 0x7700);
    assert_eq!(read(&mut c, 10, 0xbf_e000) & 0x1c, 0);
    assert!(c.insert(id, other).is_ok());
    assert_eq!(read(&mut c, 11, 0xbf_e000) & 0x1c, 0);
    put(&mut c, 12, 0xbf_d100, 0x7600);
    put(&mut c, 13, 0xbf_d100, 0x7700);
    assert_eq!(read(&mut c, 14, 0xbf_e000) & 0x1c, 4);
    assert!(c.drive().unwrap().running());
}
#[test]
fn scheduled_eject_disconnects_before_a_cell_and_keeps_writeback() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut disk = vec![0xffff; DISK_WORDS];
    let mut c = bench(&rom, &mut ram, Medium::writable(&mut disk).unwrap());
    let id = c.generation();
    put(&mut c, 6, 0xdf_f024, 0xc002);
    put(&mut c, 7, 0xdf_f024, 0xc002);
    // The second transmit edge falls at 3 * 56, independent of motor phase.
    c.schedule(id, Tick(168), Input::Eject).unwrap();
    assert!(matches!(c.eject(id), Err(Error::InvalidTransition)));
    assert_eq!(
        c.run_for(161).unwrap().observation,
        Some((Tick(168), Reply::Applied))
    );
    c.run_for(2200).unwrap();
    assert_eq!(
        c.schedule(id, Tick(2400), Input::Eject),
        Err(Error::DriveEmpty)
    );
    c.suspend().unwrap();
    assert!(c.capture().unwrap().medium().is_none());
    assert_eq!(c.capture().unwrap().ejected().unwrap().words()[0], 0xbfff);
    assert!(matches!(c.change(id), Err(Error::DirtyMedia)));
    let retired = c.eject(id).unwrap();
    assert!(retired.dirty());
    assert_eq!(retired.words()[0], 0xbfff);
    // WinUAE disk_doupdate_write completes even with no selected drive.
    assert_eq!(c.pins().unwrap().intreq, 2);
}

// HRM 3rd ed., chapter 8 ADKCON.FAST. A 4-us window includes two DD cells.
// WinUAE 877cde8b DISK_start, FS-UAE 3.2.35 DISK_start clear the fractional
// receiver clock on the second enable, retaining word alignment.
#[test]
fn receiver_rate_and_restart_leave_spindle_untouched() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut image = vec![0; DISK_WORDS];
    image[0] = 0x6184;
    for fast in [false, true] {
        let mut c = bench(&rom, &mut ram, Medium::protected(&image).unwrap());
        if !fast {
            put(&mut c, 6, 0xdf_f09e, 0x100);
        }
        put(&mut c, 7, 0xdf_f024, 0x8001);
        put(&mut c, 24, 0xdf_f024, 0x8001);
        let byte = if fast { 448 } else { 896 };
        assert_eq!(read(&mut c, 23 + byte, 0xdf_f01a) & 0x8000, 0);
        assert_eq!(
            read(&mut c, 24 + byte, 0xdf_f01a) & 0x80ff,
            if fast { 0x8061 } else { 0x80da }
        );
        assert_eq!(c.drive().unwrap().position(), ((byte / 56) as usize, 21));
        assert_eq!(read(&mut c, 39 + 2 * byte, 0xdf_f01e) & 2, 0);
        assert_eq!(read(&mut c, 40 + 2 * byte, 0xdf_f01e) & 2, 2);
    }
}

// Last raw cell, index wrap, and a pending DKRD transition in the
// six-tick interval between the spindle edge and the receiver edge.
#[test]
fn cold_angle_and_unshifted_pulse_survive_restore() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut image = vec![0; DISK_WORDS];
    let words = rumiga_core::TRACK_WORDS;
    image[words - 1] = 1;
    let mut board = Prepared::new(A500[0], &rom, &mut ram).unwrap();
    assert_eq!(board.set_disk_cell(0), Err(Error::DriveEmpty));
    let mut board = board.with_disk(Medium::protected(&image).unwrap());
    board.set_disk_cell(words * 16 - 1).unwrap();
    assert_eq!(board.set_disk_cell(words * 16), Err(Error::DiskPosition));
    let mut c = MachineController::default();
    let id = c.start(board).unwrap();
    assert_eq!(c.drive().unwrap().position(), (words * 16 - 1, 0));
    put(&mut c, 1, 0xbf_d100, 0x7f00);
    put(&mut c, 2, 0xbf_d300, 0xff00);
    put(&mut c, 3, 0xbf_d100, 0x7700);
    put(&mut c, 4, 0xdf_f096, 0x8210);
    put(&mut c, 5, 0xdf_f09e, 0x8100);
    put(&mut c, 8, 0xdf_f024, 0x8002);
    put(&mut c, 9, 0xdf_f024, 0x8002);
    c.run_for(52).unwrap();
    assert_eq!(c.drive().unwrap().position(), (0, 2));
    c.suspend().unwrap();
    let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    let finish = |c: &mut MachineController<'_>| {
        c.resume().unwrap();
        assert_eq!(read(c, 457, 0xdf_f01a) & 0x80ff, 0x8080);
        c.run_for(448).unwrap();
        assert_eq!(c.pins().unwrap().disk_word, Some(0x8000));
        c.suspend().unwrap();
    };
    finish(&mut c);
    let _retired = c.change(id).unwrap().restore(saved);
    finish(&mut c);
}

// Reduce the two observed first-block phases (WinUAE 877cde8b
// disk.cpp DISK_update and custom.cpp dmal_emu_disk). Only move an
// idle ADKCON strobe by one CCK. The head and DMA start stay fixed.
#[test]
fn idle_service_changes_the_receive_phase_before_motor_start() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let image = vec![0x5555; DISK_WORDS];
    // HP 3 splits the line into 0 + 32 samples, HP 4 into 0 + 31.
    // Seed 3 adds five transient bits, then 19 selected samples
    // arrive before DSKLEN. The divider thus starts at 8 or 7.
    for (adk, depth, time, data) in [(24, 3, 50936, 0xaaaa), (32, 2, 50952, 0x5555)] {
        let board = Prepared::new(A500[0], &rom, &mut ram)
            .unwrap()
            .with_disk(Medium::protected(&image).unwrap())
            .with_buffered_dd(3);
        let mut c = MachineController::default();
        c.start(board).unwrap();
        put(&mut c, 9, 0xbf_d100, 0x7f00);
        put(&mut c, 10, 0xbf_d300, 0xff00);
        put(&mut c, adk, 0xdf_f09e, 0x8100);
        put(&mut c, 1825, 0xbf_d100, 0x7700);
        put(&mut c, 1826, 0xdf_f096, 0x8210);
        put(&mut c, 2848, 0xdf_f024, 0x8040);
        put(&mut c, 2896, 0xdf_f024, 0x8040);
        assert_eq!(c.drive().unwrap().position(), (19, 0));
        c.run_for(50856 - 2896).unwrap();
        let disk = c.pins().unwrap().disk;
        assert_eq!(disk.address, 102);
        assert_eq!(disk.depth, depth);
        c.run_for(time - 50856 - 1).unwrap();
        assert_eq!(c.pins().unwrap().disk.address, 102);
        c.run_for(1).unwrap();
        assert_eq!(c.pins().unwrap().disk.address, 104);
        c.suspend().unwrap();
        assert_eq!(c.capture().unwrap().chip_word(102), Some(data));
    }
}

// WinUAE 877cde8b disk.cpp update_jitter and disk_doupdate_read.
// Start FAST one cell before the gap marker. The first active sample
// precedes line service, so it must use the upcoming draw exactly once.
#[test]
fn buffered_gap_uses_the_service_draw_across_restore() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let image = vec![0xaaaa; DISK_WORDS];
    // Service at 8, ADKCON, ready and transient length, transient
    // bits, then two DSKLEN writes. The next xorshift draws are
    // numbers 13, 8 and 12 respectively for these seeds.
    for (seed, skip) in [(34952, 1), (6, 2), (7, 3)] {
        let disk = Medium::protected(&image)
            .unwrap()
            .with_index_gap(350)
            .unwrap();
        let mut b = Prepared::new(A500[0], &rom, &mut ram)
            .unwrap()
            .with_disk(disk)
            .with_buffered_dd(seed);
        b.set_disk_cell(1865).unwrap();
        let mut c = MachineController::default();
        let id = c.start(b).unwrap();
        put(&mut c, 9, 0xdf_f09e, 0x8100);
        put(&mut c, 10, 0xbf_d100, 0x7f00);
        put(&mut c, 11, 0xbf_d300, 0xff00);
        put(&mut c, 12, 0xbf_d100, 0x7700);
        put(&mut c, 13, 0xdf_f024, 0x8006);
        put(&mut c, 14, 0xdf_f024, 0x8006);
        c.run_for(55).unwrap();
        assert_eq!(c.drive().unwrap().position(), (1865, 0));
        c.suspend().unwrap();
        let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
        let sample = |c: &mut MachineController<'_>| {
            c.resume().unwrap();
            c.run_for(1).unwrap();
            assert_eq!(
                c.drive().unwrap().position(),
                (1866 + skip, 0),
                "seed {seed}"
            );
            c.run_for(56).unwrap();
            assert_eq!(c.drive().unwrap().position(), (1867 + skip, 0));
            c.suspend().unwrap();
        };
        sample(&mut c);
        let _retired = c.change(id).unwrap().restore(saved);
        sample(&mut c);
    }
}

// Buffered DD, WinUAE 877cde8b disk.cpp DISK_update and DISK_start.
// Independently verify the cell at the second DSKLEN. The guest programs
// in tools/conformance/cases/disk also check the complete bus sequence.
#[test]
fn buffered_rotation_and_word_sync_survive_a_partial_window() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut image = vec![0xaaaa; DISK_WORDS];
    image[1984..1986].fill(0x4489);
    for (motor, cell, edge) in [
        (10184, 29735, 124_176),
        (10264, 29738, 124_120),
        (10704, 29754, 123_672),
    ] {
        let mut b = Prepared::new(A500[0], &rom, &mut ram)
            .unwrap()
            .with_buffered_dd(34952)
            .with_disk(Medium::protected(&image).unwrap());
        b.set_disk_cell(29680).unwrap();
        let mut c = MachineController::default();
        let id = c.start(b).unwrap();
        put(&mut c, motor - 240, 0xbf_d100, 0x7f00);
        put(&mut c, motor - 120, 0xbf_d300, 0xff00);
        put(&mut c, motor, 0xbf_d100, 0x7700);
        assert_eq!(c.drive().unwrap().position(), (29680, 0));
        put(&mut c, motor + 256, 0xdf_f096, 0x8210);
        put(&mut c, motor + 336, 0xdf_f09e, 0x8500);
        put(&mut c, motor + 416, 0xdf_f07e, 0x4489);
        put(&mut c, motor + 496, 0xdf_f024, 0x8006);
        put(&mut c, motor + 576, 0xdf_f024, 0x8006);
        assert_eq!(c.drive().unwrap().position(), (cell, 0));
        c.run_for(edge - 9 - (motor + 576)).unwrap();
        c.suspend().unwrap();
        let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
        let finish = |c: &mut MachineController<'_>| {
            c.resume().unwrap();
            assert_eq!(read(c, edge - 1, 0xdf_f01e), 0x20);
            assert_eq!(read(c, edge, 0xdf_f01e), 0x1020);
            c.run_for(131_000 - edge).unwrap();
            c.suspend().unwrap();
            let state = c.capture().unwrap();
            assert_eq!(state.chip_word(0), Some(0x4489));
            assert_eq!(state.chip_word(8), Some(0xaaaa));
            assert_eq!(state.chip_word(10), Some(0));
            assert_eq!(c.pins().unwrap().intreq, 0x1022);
        };
        finish(&mut c);
        let _retired = c.change(id).unwrap().restore(saved);
        finish(&mut c);
    }
}

// WinUAE 877cde8b custom.cpp fakehsync_handler services the disk even
// without genlock sync. Extend phasehold beyond a u16 interval and
// restore between callbacks, independently of the guest CPU.
#[test]
fn buffered_disk_keeps_time_while_raster_is_held() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let image = vec![0xaaaa; DISK_WORDS];
    let b = Prepared::new(A500[0], &rom, &mut ram)
        .unwrap()
        .with_buffered_dd(34952)
        .with_disk(Medium::protected(&image).unwrap());
    let mut c = MachineController::default();
    let id = c.start(b).unwrap();
    put(&mut c, 1000, 0xbf_d100, 0x7f00);
    put(&mut c, 1120, 0xbf_d300, 0xff00);
    put(&mut c, 1240, 0xbf_d100, 0x7700);
    put(&mut c, 1504, 0xdf_f09e, 0x8100);
    put(&mut c, 7416, 0xdf_f100, 2);
    assert_eq!(read(&mut c, 9200, 0xdf_f006), 0x0500);
    let (cell, phase) = c.drive().unwrap().position();
    c.suspend().unwrap();
    let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    let finish = |c: &mut MachineController<'_>| {
        c.resume().unwrap();
        let elapsed = 40 * 1816;
        assert_eq!(read(c, 9200 + elapsed, 0xdf_f006), 0x0500);
        let (after, fraction) = c.drive().unwrap().position();
        assert_eq!(
            (after - cell) * 56 + usize::from(fraction),
            usize::from(phase) + 40 * 1816
        );
    };
    finish(&mut c);
    let _retired = c.change(id).unwrap().restore(saved);
    finish(&mut c);
}

// WinUAE 877cde8b, disk.cpp DISK_update, DISK_start, DISK_hsync.
// phaseedge starts at cell 29736. The hpos 1 write precedes service
// of the previous line's final nine CCK. The old fraction is discarded.
#[test]
fn buffered_start_at_horizontal_service() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let image = vec![0xaaaa; DISK_WORDS];
    let mut b = Prepared::new(A500[0], &rom, &mut ram)
        .unwrap()
        .with_buffered_dd(34952)
        .with_disk(Medium::protected(&image).unwrap());
    b.set_disk_cell(29680).unwrap();
    let mut c = MachineController::default();
    c.start(b).unwrap();
    put(&mut c, 9944, 0xbf_d100, 0x7f00);
    put(&mut c, 10064, 0xbf_d300, 0xff00);
    put(&mut c, 10184, 0xbf_d100, 0x7700);
    put(&mut c, 10440, 0xdf_f096, 0x8210);
    put(&mut c, 10520, 0xdf_f09e, 0x8100);
    put(&mut c, 10824, 0xdf_f024, 0x8006);
    assert_eq!(c.drive().unwrap().position(), (29736, 8));
    put(&mut c, 10904, 0xdf_f024, 0x8006);
    assert_eq!(c.drive().unwrap().position(), (29737, 16));
}

// WinUAE 877cde8b, phaseselect and the two adjacent CIA-B strobes.
// The motor stays on across deselection. The drive keeps its fraction,
// while an undriven receiver counts only complete cells in each line.
#[test]
fn buffered_selection_at_line_service_uses_the_new_port_value() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let image = vec![0xaaaa; DISK_WORDS];
    for (select, cell, done, word) in [
        (47184, 30407, 76520, 0xaaaa),
        (47224, 30408, 76520, 0xaaaa),
        (47264, 30409, 76576, 0x5555),
    ] {
        let mut b = Prepared::new(A500[0], &rom, &mut ram)
            .unwrap()
            .with_buffered_dd(34952)
            .with_disk(Medium::protected(&image).unwrap());
        b.set_disk_cell(29680).unwrap();
        let mut c = MachineController::default();
        c.start(b).unwrap();
        put(&mut c, 9944, 0xbf_d100, 0x7f00);
        put(&mut c, 10064, 0xbf_d300, 0xff00);
        put(&mut c, 10184, 0xbf_d100, 0x7700);
        put(&mut c, 10360, 0xdf_f022, 0x1000);
        put(&mut c, 10440, 0xdf_f096, 0x8210);
        put(&mut c, 10520, 0xdf_f09e, 0x8100);
        put(&mut c, 11424, 0xbf_d100, 0xff00);
        put(&mut c, select - 120, 0xbf_d100, 0x7f00);
        put(&mut c, select, 0xbf_d100, 0x7700);
        put(&mut c, select + 1168, 0xdf_f024, 0x8020);
        put(&mut c, select + 1248, 0xdf_f024, 0x8020);
        assert_eq!(c.drive().unwrap().position(), (cell, 0));
        assert_eq!(read(&mut c, done - 1, 0xdf_f01e) & 2, 0);
        assert_eq!(read(&mut c, done, 0xdf_f01e) & 2, 2);
        c.suspend().unwrap();
        assert_eq!(c.capture().unwrap().chip_word(0x1000), Some(word));
    }
}
