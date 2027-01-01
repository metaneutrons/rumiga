use rumiga_floppy::{CELL, DISK_WORDS, Drive, Medium, READY_TICKS, TRACK_BITS, TRACK_WORDS};
#[test]
fn rotation_and_step_are_independent_of_selection() {
    let mut image = vec![0; DISK_WORDS];
    image[0] = 0x8000;
    image[TRACK_WORDS * 3] = 0x2000;
    assert!(Medium::writable(&mut image[1..]).is_none());
    assert!(Medium::protected(&image[1..]).is_none());
    let mut disk = Medium::protected(&image).unwrap();
    let mut d = Drive::default();
    assert_eq!(d.status(None), 0xff);
    d.select(0x77, true);
    assert_eq!(d.status(Some(&disk)) & 0x3c, 0x24);
    for _ in 1..CELL {
        assert!(d.tick(Some(&mut disk), None).bit.is_none());
    }
    assert_eq!(d.tick(Some(&mut disk), Some(false)).bit, Some(true));
    assert!(!disk.dirty());
    d.select(0x7f, true);
    for _ in 0..CELL {
        assert_eq!(d.tick(Some(&mut disk), None).bit, None);
    }
    d.select(0x70, true);
    d.select(0x71, true);
    assert_eq!(d.track(), 3);
    for _ in 1..CELL {
        d.tick(Some(&mut disk), None);
    }
    assert_eq!(d.tick(Some(&mut disk), None).bit, Some(true));
    assert_eq!(d.status(Some(&disk)) & 0x3c, 0x34);
    for _ in 0..(TRACK_BITS - 3) * usize::from(CELL) - 1 {
        assert!(!d.tick(Some(&mut disk), None).index);
    }
    assert!(d.tick(Some(&mut disk), None).index);
    assert_eq!(d.position(), (0, 0));
    for _ in TRACK_BITS * usize::from(CELL)..READY_TICKS as usize - 1 {
        d.tick(Some(&mut disk), None);
    }
    assert_ne!(d.status(Some(&disk)) & 0x20, 0);
    d.tick(Some(&mut disk), None);
    assert_eq!(d.status(Some(&disk)) & 0x20, 0);
    d.select(0x76, true);
    d.select(0x77, true);
    assert_eq!(d.track(), 0);
    d.select(0xff, true);
    d.select(0xf7, true);
    assert!(!d.running());
    assert!(disk.into_writable().is_none());
}

// WinUAE 877cde8b disk.cpp decode_amigados and disk_doupdate_read.
// A 350-word gap puts skipoffset at cell 1866. Only a selected
// buffered reader traversing an explicitly marked gap skips cells.
#[test]
fn buffered_gap_changes_angle_without_emitting_an_extra_sample() {
    let image = vec![0; DISK_WORDS];
    let raw = Medium::protected(&image).unwrap();
    let marked = Medium::protected(&image)
        .unwrap()
        .with_index_gap(350)
        .unwrap();
    let copy = marked.duplicate(None).unwrap();
    for (medium, fast, start, skip, end) in [
        (&raw, true, 1865, 2, 1866),
        (&marked, true, 1865, 2, 1868),
        (&copy, true, 1865, 1, 1867),
        (&copy, false, 1864, 3, 1872),
        (&marked, false, 1865, 3, 1867),
    ] {
        let mut drive = Drive::at_cell(start).unwrap();
        drive.select(0x77, true);
        let pulse = drive.buffered_read(medium, fast, skip);
        assert_eq!(pulse.bit, Some(false));
        assert!(!pulse.index);
        assert_eq!(drive.position(), (end, 0));
    }
}

// WinUAE 877cde8b disk.cpp getonebit, including a pair across the index.
#[test]
fn buffered_pairs_and_fraction_are_track_local() {
    let mut image = vec![0; DISK_WORDS];
    image[0] = 0x8000;
    let disk = Medium::protected(&image).unwrap();
    let mut d = Drive::at_cell(TRACK_BITS - 1).unwrap();
    assert_eq!(d.buffered_read(&disk, false, 0).bit, None);
    d.select(0x77, true);
    assert_eq!(d.read_windows(55), 0);
    assert_eq!(d.read_windows(2), 1);
    let pulse = d.buffered_read(&disk, false, 0);
    assert_eq!(pulse.bit, Some(true));
    assert!(pulse.index);
    assert_eq!(d.position(), (2, 1));
    d.restart_window();
    assert_eq!(d.buffered_read(&disk, false, 0).bit, Some(false));
    assert_eq!(d.position(), (4, 0));
    d.select(0x7f, true);
    assert_eq!(d.buffered_read(&disk, false, 0).bit, None);
    assert_eq!(d.position(), (5, 0));
}
