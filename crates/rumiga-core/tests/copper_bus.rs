// Wrap window from WinUAE 877cde8b. Combine with the board's disk and IPL probes.
use rumiga_core::{
    A500, DISK_WORDS, Input, KIB, Lanes, MachineController, Medium, Prepared, Reply, Tick,
};

fn drive(c: &mut MachineController<'_>, input: Input) {
    let at = Tick(c.run_for(0).unwrap().end.0 + 1);
    c.schedule(c.generation(), at, input).unwrap();
    assert_eq!(
        c.run_for(1).unwrap().observation,
        Some((at, Reply::Applied))
    );
}

fn until(c: &mut MachineController<'_>, at: u64) {
    let now = c.run_for(0).unwrap().end.0;
    c.run_for(at - now).unwrap();
}

#[test]
fn restore_between_dummy_and_move_keeps_both_dma_channels() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut image = vec![0; DISK_WORDS];
    image[..2].copy_from_slice(&[0x1234, 0x5698]);
    let mut c = MachineController::default();
    c.start(
        Prepared::new(A500[0], &rom, &mut ram)
            .unwrap()
            .with_disk(Medium::protected(&image).unwrap()),
    )
    .unwrap();
    drive(&mut c, Input::Overlay(false));
    let list = [
        0x01df, 0xfffe, 0x009c, 0x8010, 0x0180, 1, 0x0180, 2, 0x0180, 3, 0xffff, 0xfffe,
    ];
    for (addr, word) in (0x2000..).step_by(2).zip(list) {
        drive(&mut c, Input::Write(addr, Lanes::Both, word));
    }
    for (addr, data) in [
        (0xbf_d100, 0x7f00),
        (0xbf_d300, 0xff00),
        (0xbf_d100, 0x7700),
    ] {
        drive(&mut c, Input::Write(addr, Lanes::Upper, data));
    }
    for (reg, data) in [
        (0x082, 0x2000),
        (0x09a, 0xc010),
        (0x096, 0x8290),
        (0x09e, 0x8100),
        (0x024, 0x8002),
        (0x024, 0x8002),
        (0x088, 0),
    ] {
        drive(&mut c, Input::Write(0xdf_f000 + reg, Lanes::Both, data));
    }
    until(&mut c, 1824);
    let pins = c.pins().unwrap();
    assert_eq!(pins.copper.unwrap().address, 0);
    assert_eq!(pins.copper_address, Some(0x2006));
    c.suspend().unwrap();
    let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    for restore in [None, Some(saved)] {
        if let Some(state) = restore {
            let _retired = c.change(c.generation()).unwrap().restore(state);
        }
        c.resume().unwrap();
        until(&mut c, 1831);
        assert_eq!(c.pins().unwrap().intreq, 0);
        until(&mut c, 1832);
        assert_eq!(c.pins().unwrap().intreq, 0x10);
        until(&mut c, 1839);
        assert_eq!(c.pins().unwrap().ipl, 0);
        until(&mut c, 1840);
        assert_eq!(c.pins().unwrap().ipl, 3);
        until(&mut c, 1912);
        let pins = c.pins().unwrap();
        assert_eq!(pins.copper.unwrap().address, 0x2010);
        assert_eq!(pins.disk.pending.unwrap().address, 0);
        until(&mut c, 1920);
        assert!(c.pins().unwrap().copper.is_none());
        assert_eq!(c.pins().unwrap().copper_address, Some(0x2012));
        until(&mut c, 1928);
        assert_eq!(c.pins().unwrap().copper.unwrap().write, Some((0x180, 3)));
        until(&mut c, 1960);
        assert_eq!(c.pins().unwrap().intreq, 0x12);
        c.suspend().unwrap();
        let state = c.capture().unwrap();
        assert_eq!(state.chip_word(0), Some(0x1234));
        assert_eq!(state.chip_word(2), Some(0x5698));
    }
}
