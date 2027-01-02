// The single-word window in tools/conformance/cases/blitter. Save after
// the D grant with a delayed Paula request still in flight.
use rumiga_core::{A500, Input, KIB, Lanes, MachineController, Prepared, Reply, Tick};

fn write(c: &mut MachineController<'_>, at: u64, reg: u32, data: u16) {
    let now = c.run_for(0).unwrap().end.0;
    c.schedule(
        c.generation(),
        Tick(at),
        Input::Write(0xdf_f000 + reg, Lanes::Both, data),
    )
    .unwrap();
    assert_eq!(
        c.run_for(at - now).unwrap().observation,
        Some((Tick(at), Reply::Applied))
    );
}

#[test]
fn final_word_and_interrupt_survive_a_suspended_transfer() {
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut spare = ram.clone();
    let mut c = MachineController::default();
    let id = c
        .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
        .unwrap();
    c.schedule(id, Tick(1), Input::Overlay(false)).unwrap();
    c.run_for(1).unwrap();
    c.schedule(id, Tick(2), Input::Write(0x3000, Lanes::Both, 0xf12a))
        .unwrap();
    c.run_for(1).unwrap();
    for (at, (reg, data)) in (3..).zip([
        (0x040, 0x09f0),
        (0x044, 0xffff),
        (0x046, 0xffff),
        (0x052, 0x3000),
        (0x056, 0x4000),
        (0x09a, 0xc040),
        (0x096, 0x8240),
    ]) {
        write(&mut c, at, reg, data);
    }
    write(&mut c, 1072, 0x058, 0x41);
    assert_eq!(c.pins().unwrap().blit_status, 0);
    c.run_for(8).unwrap();
    assert_eq!(c.pins().unwrap().blit_status, 0x6000);
    c.run_for(24).unwrap();
    assert_eq!(c.pins().unwrap().blitter.unwrap().data, 0xf12a);
    c.run_for(16).unwrap();
    assert_eq!(c.pins().unwrap().blit_status, 0);
    assert_eq!(c.suspend().unwrap(), Tick(1120));
    let state = c.capture().unwrap();
    assert_eq!(state.chip_word(0x4000), Some(0));
    let saved = state.copy_into(&rom, &mut spare).unwrap();
    for restore in [None, Some(saved)] {
        if let Some(snapshot) = restore {
            let _retired = c.change(id).unwrap().restore(snapshot);
        }
        c.resume().unwrap();
        c.run_for(8).unwrap();
        let beat = c.pins().unwrap().blitter.unwrap();
        assert_eq!((beat.address, beat.data), (0x4000, 0xf12a));
        c.run_for(7).unwrap();
        let pins = c.pins().unwrap();
        assert_eq!((pins.ipl, pins.intreq), (0, 0));
        c.run_for(1).unwrap();
        let pins = c.pins().unwrap();
        assert_eq!((pins.ipl, pins.intreq), (3, 0x40));
        write(&mut c, 1137, 0x09c, 0x40);
        c.run_for(16).unwrap();
        assert_eq!(c.pins().unwrap().ipl, 0);
        c.suspend().unwrap();
        assert_eq!(c.capture().unwrap().chip_word(0x4000), Some(0xf12a));
    }
}

// Combine the existing DF0 receive fixture with a priority D-only blit.
// Disk slots retain priority over the blitter even with BLTPRI set.
#[test]
fn disk_slots_preempt_priority_blits() {
    disk_and_blitter(false);
}

#[test]
fn hires_reads_the_disk_words_while_the_priority_blit_waits() {
    disk_and_blitter(true);
}

fn disk_and_blitter(display: bool) {
    use rumiga_core::{DISK_WORDS, Medium};
    let rom = vec![0; 256 * KIB];
    let mut ram = vec![0; 512 * KIB];
    let mut image = vec![0; DISK_WORDS];
    image[..2].copy_from_slice(&[0x1234, 0x5698]);
    let mut c = MachineController::default();
    let id = c
        .start(
            Prepared::new(A500[0], &rom, &mut ram)
                .unwrap()
                .with_disk(Medium::protected(&image).unwrap()),
        )
        .unwrap();
    for (at, (addr, data)) in (1..).zip([
        (0xbf_d100, 0x7f00),
        (0xbf_d300, 0xff00),
        (0xbf_d100, 0x7700),
    ]) {
        c.schedule(id, Tick(at), Input::Write(addr, Lanes::Upper, data))
            .unwrap();
        c.run_for(1).unwrap();
    }
    for (at, (reg, data)) in (4..).zip([
        (0x096, 0x8650),
        (0x09e, 0x8100),
        (0x024, 0x8002),
        (0x024, 0x8002),
        (0x040, 0x01ff),
        (0x056, 0x4000),
    ]) {
        write(&mut c, at, reg, data);
    }
    if display {
        for (at, (reg, data)) in (10..).zip([
            (0x08e, 0x0281),
            (0x090, 0x90c1),
            (0x092, 0x18),
            (0x094, 0x28),
            (0x100, 0xc200),
            (0x096, 0x8100),
        ]) {
            write(&mut c, at, reg, data);
        }
    }
    write(&mut c, 1712, 0x058, 0x60);
    let mut writes = 0;
    let mut reads = 0;
    for t in (1720..=2656).step_by(8) {
        c.run_for(8).unwrap();
        let pins = c.pins().unwrap();
        if t == 2400 && !display {
            assert_eq!(pins.intreq, 0x42);
            assert_eq!(writes, 32);
        }
        if t == 1920 || t == 1936 {
            assert!(pins.blitter.is_none());
        }
        if let Some(fetch) = pins.bitplanes.fetch {
            assert!(pins.blitter.is_none());
            assert_eq!(t, 2040 + reads * 8);
            let address = (reads / 4) * 2;
            assert_eq!(u64::from(fetch.address), address);
            assert_eq!(fetch.data, image[usize::try_from(address / 2).unwrap()]);
            reads += 1;
        }
        if let Some(beat) = pins.blitter {
            assert_eq!((beat.address, beat.data), (0x4000 + 2 * writes, 0xffff));
            writes += 1;
        }
    }
    assert_eq!(reads, if display { 24 } else { 0 });
    assert_eq!(writes, 32);
    // The following zero bits also match the reset DSKSYNC word in both runs.
    assert_eq!(c.pins().unwrap().intreq, 0x1042);
    c.suspend().unwrap();
    let state = c.capture().unwrap();
    assert_eq!(state.chip_word(0), Some(0x1234));
    assert_eq!(state.chip_word(2), Some(0x5698));
    assert_eq!(state.chip_word(0x403e), Some(0xffff));
}

// WinUAE 877cde8b, tailshort and taillong in the cold blitter suite.
// Keep sprite 0 active past the end of the field. Suspend between the
// last line compare and the internal blanking edge, then check both
// the sprite bus and the independent vertical interrupt.
#[test]
fn final_line_suppresses_sprite_dma_before_vertb_across_restore() {
    let rom = vec![0; 256 * KIB];
    for (lof, last_line) in [(0, 311), (0x8000, 312)] {
        let mut ram = vec![0; 512 * KIB];
        let mut spare = ram.clone();
        let mut c = MachineController::default();
        let id = c
            .start(Prepared::new(A500[0], &rom, &mut ram).unwrap())
            .unwrap();
        write(&mut c, 320, 0x02a, lof);
        // Program POS and CTL directly after the line 25 header load.
        write(&mut c, 45000, 0x140, 0x3640);
        write(&mut c, 45016, 0x142, 0x3a06);
        write(&mut c, 45032, 0x096, 0x8260);
        write(&mut c, 50000, 0x09c, 0x20);
        let last = (last_line - 1) * 1816 + 8;
        let previous_fetch = last - 1816 + 192;
        c.run_for(previous_fetch - 50000).unwrap();
        assert_eq!(c.pins().unwrap().sprites.fetch.unwrap().grant.reg, 0x144);
        c.run_for(last - previous_fetch).unwrap();
        assert_eq!(c.suspend().unwrap(), Tick(last));
        let saved = c.capture().unwrap().copy_into(&rom, &mut spare).unwrap();
        for restore in [None, Some(saved)] {
            if let Some(state) = restore {
                let _retired = c.change(id).unwrap().restore(state);
            }
            c.resume().unwrap();
            for _ in 0..28 {
                c.run_for(8).unwrap();
                assert_eq!(
                    c.pins().unwrap().sprites,
                    rumiga_agnus::SpriteBus::default()
                );
            }
            c.run_for(1816 + 23 - 28 * 8).unwrap();
            assert_eq!(c.pins().unwrap().intreq & 0x20, 0);
            c.run_for(1).unwrap();
            assert_eq!(c.pins().unwrap().intreq & 0x20, 0x20);
            c.suspend().unwrap();
        }
    }
}
