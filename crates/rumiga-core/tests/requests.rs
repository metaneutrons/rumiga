//! PAL OCS cold start. `WinUAE` 877cde8b custom.cpp `handle_rga_out`,
//! disk.cpp DSKSYNC, `disk_doupdate_read_reallynothing` and `DISK_update`.
use rumiga_core::{A500, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

fn write(c: &mut MachineController<'_>, at: u64, addr: u32, value: u16) {
    let now = c.run_for(0).unwrap().end.0;
    c.schedule(
        c.generation(),
        Tick(at),
        Input::Write(addr, Lanes::Both, value),
    )
    .unwrap();
    assert_eq!(
        c.run_for(at - now).unwrap().observation,
        Some((Tick(at), Reply::Applied))
    );
}
fn expect(c: &mut MachineController<'_>, at: u64, request: u16) {
    let now = c.run_for(0).unwrap().end.0;
    c.run_for(at - now).unwrap();
    assert_eq!(c.pins().unwrap().intreq, request, "tick {at}");
}

#[test]
fn cold_blank_end_then_line_zero_once_per_field() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    write(&mut c, 1, 0xdf_f09a, 0xc020);
    expect(&mut c, 43615, 0);
    c.suspend().unwrap();
    let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
    let verify = |c: &mut MachineController<'_>| {
        c.resume().unwrap();
        for edge in [43_616, 564_808, 1_131_400] {
            expect(c, edge - 1, 0);
            expect(c, edge, 0x20);
            assert_eq!(c.pins().unwrap().ipl, 3);
            write(c, edge + 1, 0xdf_f09c, 0x20);
            expect(c, edge + 9, 0);
            assert_eq!(c.pins().unwrap().ipl, 0);
        }
        c.suspend().unwrap();
    };
    verify(&mut c);
    let _retired = c.change(id).unwrap().restore(saved);
    verify(&mut c);
}

#[test]
fn idle_recompare_and_interrupt_acknowledgement_are_separate() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut c = MachineController::default();
    c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    expect(&mut c, 9600, 0);
    write(&mut c, 9688, 0xdf_f07e, 0);
    expect(&mut c, 9695, 0);
    expect(&mut c, 9696, 0x1000);
    write(&mut c, 9768, 0xdf_f09c, 0x1000);
    write(&mut c, 9848, 0xdf_f07e, 0);
    expect(&mut c, 9927, 0);
    write(&mut c, 9928, 0xdf_f07e, 0x4489);
    write(&mut c, 10008, 0xdf_f07e, 0);
    expect(&mut c, 10016, 0x1000);
}

#[test]
fn deselection_compares_at_disk_access_or_next_line_service() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    for reg in [None, Some(0xdf_f09e), Some(0xdf_f024)] {
        let mut c = MachineController::default();
        c.start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
            .unwrap();
        write(&mut c, 9704, 0xbf_d100, 0x7f00);
        write(&mut c, 9824, 0xbf_d300, 0xff00);
        let edge = reg.map_or(10912, |addr| {
            write(&mut c, 9920, addr, 0x8000);
            9928
        });
        expect(&mut c, edge - 1, 0);
        expect(&mut c, edge, 0x1000);
        write(&mut c, edge + 8, 0xdf_f09c, 0x1000);
        expect(&mut c, 14000, 0);
    }
}
