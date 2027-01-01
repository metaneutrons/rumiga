// Line two of the PAL OCS "low" fetch window. Save between grant and data.
use rumiga_core::{A500, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

#[test]
fn restore_keeps_a_grant_and_dma_disable_only_stops_new_fetches() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut board = MachineController::default();
    let id = board
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    board.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
    board.run_for(1).unwrap();
    for (at, (address, value)) in (2..).zip([
        (0x3000, 0x1101),
        (0xdf_f08e, 0x0281),
        (0xdf_f090, 0x90c1),
        (0xdf_f092, 0x38),
        (0xdf_f094, 0x48),
        (0xdf_f0e2, 0x3000),
        (0xdf_f100, 0x1200),
        (0xdf_f096, 0x8300),
    ]) {
        board
            .schedule(id, Tick(at), Input::Write(address, Lanes::Both, value))
            .unwrap();
        assert_eq!(
            board.run_for(1).unwrap().observation,
            Some((Tick(at), Reply::Applied))
        );
    }
    board.run_for(2344 - 9).unwrap();
    assert_eq!(board.suspend().unwrap(), Tick(2344));
    let state = board
        .capture()
        .unwrap()
        .copy_into(&rom, &mut spare)
        .unwrap();
    for restore in [None, Some(state)] {
        if let Some(saved) = restore {
            let _retired = board.change(id).unwrap().restore(saved);
        }
        board.resume().unwrap();
        assert_eq!(
            board.pins().unwrap().bitplanes.grant.unwrap().address,
            0x3000
        );
        board
            .schedule(
                board.generation(),
                Tick(2345),
                Input::Write(0xdf_f096, Lanes::Both, 0x0100),
            )
            .unwrap();
        board.run_for(7).unwrap();
        assert!(board.pins().unwrap().bitplanes.fetch.is_none());
        board.run_for(1).unwrap();
        let data = board.pins().unwrap().bitplanes.fetch.unwrap();
        assert_eq!((data.plane, data.address, data.data), (1, 0x3000, 0x1101));
        for _ in 0..16 {
            board.run_for(8).unwrap();
            assert_eq!(
                board.pins().unwrap().bitplanes,
                rumiga_agnus::BitplaneBus::default()
            );
        }
        assert_eq!(board.pins().unwrap().intreq, 0);
        board.suspend().unwrap();
    }
}
