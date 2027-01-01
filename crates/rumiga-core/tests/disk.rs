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
        c.run_for(1866 - 454).unwrap();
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
    assert_eq!(read(&mut c, 899, 0xdf_f01a), 0xd089);
    assert_eq!(read(&mut c, 900, 0xdf_f01a), 0x5089);
    assert_eq!(read(&mut c, 906, 0xdf_f01e), 0);
    assert_eq!(read(&mut c, 907, 0xdf_f01e), 0x1000);
    assert_eq!(read(&mut c, 1795, 0xdf_f01a), 0xc0bc);
    assert_eq!(c.pins().unwrap().disk_word, Some(0x4abc));
    put(&mut c, 1796, 0xdf_f024, 0x4000);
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
    assert_eq!(read(&mut c, 6, 0xbf_e000) & 0x1c, 0);
    put(&mut c, 7, 0xbf_d100, 0x7600);
    put(&mut c, 8, 0xbf_d100, 0x7700);
    assert_eq!(read(&mut c, 9, 0xbf_e000) & 0x1c, 4);
    let _disk = c.eject(id).unwrap();
    assert_eq!(read(&mut c, 10, 0xbf_e000) & 0x1c, 0);
    assert!(c.insert(id, other).is_ok());
    assert_eq!(read(&mut c, 11, 0xbf_e000) & 0x1c, 0);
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
    c.schedule(id, Tick(171), Input::Eject).unwrap();
    assert!(matches!(c.eject(id), Err(Error::InvalidTransition)));
    assert_eq!(
        c.run_for(164).unwrap().observation,
        Some((Tick(171), Reply::Applied))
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
    assert_eq!(c.pins().unwrap().intreq, 0);
}
