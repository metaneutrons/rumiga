use rumiga_core::{A500, Error, Input, KIB, Lanes, MachineController, Mode, Prepared, Reply, Tick};

#[test]
fn failed_changes_preserve_dirty_state_and_future_input() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut tracks = vec![0; rumiga_core::DISK_WORDS];
    let mut medium = rumiga_core::Medium::writable(&mut tracks).unwrap();
    let mut drive = rumiga_core::Drive::default();
    drive.select(0x77, true);
    for _ in 0..56 {
        drive.tick(Some(&mut medium), Some(true));
    }
    let mut other = vec![1; 1024 * KIB];
    let mut c = MachineController::default();
    assert_eq!(c.mode(), Mode::Stopped);
    assert_eq!(c.suspend(), Err(Error::InvalidTransition));
    let id = c
        .start(
            Prepared::new(A500[0], &rom, &mut ram)
                .unwrap()
                .with_disk(medium),
        )
        .unwrap();
    c.schedule(id, Tick(5), Input::Overlay(false)).unwrap();
    assert!(matches!(
        Prepared::new(A500[1], &rom, &mut [0; 16]),
        Err(Error::RamCapacity)
    ));
    assert!(matches!(
        Prepared::new(A500[1], &rom[..1], &mut [0; 16]),
        Err(Error::RomGeometry)
    ));
    let next = Prepared::new(A500[1], &rom, &mut other).unwrap();
    assert!(matches!(c.change(id), Err(Error::DirtyMedia)));
    assert_eq!(c.mode(), Mode::Running);
    assert_eq!(
        c.run_for(5).unwrap().observation,
        Some((Tick(5), Reply::Applied))
    );
    assert_eq!(c.suspend(), Ok(Tick(5)));
    assert_eq!(c.run_for(1), Err(Error::InvalidTransition));
    assert_eq!(c.capture().unwrap().dirty_medium().unwrap()[0], 0x8000);
    let retired = c.stop(id).unwrap();
    assert_eq!(retired.dirty_medium().unwrap()[0], 0x8000);
    assert_eq!(c.mode(), Mode::Stopped);
    assert!(c.capture().is_err());
    c.start(next).unwrap();
}

#[test]
fn reconfigure_and_restore_at_a_nonzero_phase() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut slow = vec![0; 1024 * KIB];
    let mut spare = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    c.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
    c.run_for(1).unwrap();
    c.schedule(id, Tick(2), Input::Write(0, Lanes::Both, 0xcafe))
        .unwrap();
    c.run_for(36).unwrap();
    c.schedule(id, Tick(40), Input::Read(0)).unwrap();
    assert_eq!(c.suspend(), Ok(Tick(37)));
    let snapshot = c.capture().unwrap();
    assert!(matches!(
        snapshot.copy_into(&[1; 4], &mut []),
        Err(Error::WrongRom)
    ));
    let saved = snapshot.copy_into(&rom, &mut spare).unwrap();
    c.resume().unwrap();
    let original = c.run_for(4).unwrap();
    assert_eq!(original.observation, Some((Tick(40), Reply::Data(0xcafe))));
    assert_eq!(original.e_edges, 1);
    c.schedule(id, Tick(43), Input::Overlay(false)).unwrap();
    let expanded = c
        .change(id)
        .unwrap()
        .activate(Prepared::new(A500[1], &rom, &mut slow).unwrap())
        .generation;
    assert_eq!(
        c.schedule(id, Tick(1), Input::Read(0)),
        Err(Error::StaleGeneration)
    );
    c.schedule(
        expanded,
        Tick(1),
        Input::Write(0xc0_0000, Lanes::Both, 0x1234),
    )
    .unwrap();
    assert_eq!(
        c.run_for(1).unwrap().observation,
        Some((Tick(1), Reply::Applied))
    );
    c.schedule(expanded, Tick(2), Input::Read(0xc0_0000))
        .unwrap();
    assert_eq!(
        c.run_for(42).unwrap().observation,
        Some((Tick(2), Reply::Data(0x1234)))
    );
    let restored = c.change(expanded).unwrap().restore(saved).generation;
    assert_eq!(c.mode(), Mode::Suspended);
    assert_eq!(c.capture().unwrap().board(), A500[0].resolve().unwrap());
    c.resume().unwrap();
    assert_eq!(c.run_for(4).unwrap(), original);
    c.schedule(restored, Tick(42), Input::Read(0xc0_0000))
        .unwrap();
    assert_eq!(
        c.run_for(1).unwrap().observation,
        Some((Tick(42), Reply::NoSelect))
    );
}

#[test]
fn a_stopped_board_can_be_reinstalled_only_as_a_suspended_continuation() {
    let rom = vec![0; 256 * KIB];
    let wrong = vec![1; rom.len()];
    let mut ram = vec![0; 512 * KIB];
    let mut scratch = vec![0x55; 512 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    c.run_for(39).unwrap();
    assert!(matches!(c.capture(), Err(Error::InvalidTransition)));
    assert_eq!(c.resume(), Err(Error::InvalidTransition));
    let state = c.stop(id).unwrap();
    assert!(matches!(
        state.copy_into(&wrong, &mut scratch),
        Err(Error::WrongRom)
    ));
    assert!(matches!(
        state.copy_into(&rom, &mut scratch[..1]),
        Err(Error::RamCapacity)
    ));
    assert!(scratch.iter().all(|&byte| byte == 0x55));
    let next = c.change(id).unwrap().restore(state).generation;
    assert_ne!(next, id);
    assert_eq!(c.suspend(), Err(Error::InvalidTransition));
    assert!(matches!(c.stop(id), Err(Error::StaleGeneration)));
    c.schedule(next, Tick(40), Input::Read(0)).unwrap();
    c.resume().unwrap();
    let result = c.run_for(1).unwrap();
    assert_eq!(result.e_edges, 1);
    assert_eq!(result.observation, Some((Tick(40), Reply::Data(0))));
}

#[test]
fn stale_switch_cannot_replace_a_new_machine() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    let old = c.generation();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    assert!(matches!(c.change(old), Err(Error::StaleGeneration)));
    {
        let _cancelled = c.change(id).unwrap();
    }
    assert_eq!(c.generation(), id);
    assert_eq!(c.mode(), Mode::Running);
}

#[test]
fn starting_twice_cannot_reset_an_active_board() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = vec![0; 1024 * KIB];
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    c.run_for(39).unwrap();
    assert_eq!(
        c.start(Prepared::new(A500[1], &rom, &mut spare).unwrap()),
        Err(Error::InvalidTransition)
    );
    assert_eq!(c.generation(), id);
    assert_eq!(c.run_for(1).unwrap().e_edges, 1);
    assert_eq!(c.suspend().unwrap(), Tick(40));
    assert_eq!(c.capture().unwrap().board(), A500[0].resolve().unwrap());
}
