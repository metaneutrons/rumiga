// PAL OCS, WinUAE 877cde8b custom.cpp coppercomp and generate_copper.
// Isolate WAIT and SKIP sampling by driving the blitter busy input directly.
use rumiga_agnus::{CCK, Copper, DmaControl, Raster};
use rumiga_signals::Tick;

fn first_move(second: u16, busy_until: u64) -> Option<u64> {
    let list = [0x0101, second, 0x009c, 0x8010, 0xffff, 0xfffe];
    let mut raster = Raster::default();
    let mut control = DmaControl::default();
    let mut copper = Copper::default();
    copper.write(0x088, 0);
    control.write(0x8280);
    for tick in (CCK..=512).step_by(8) {
        let at = Tick(tick);
        let _ = raster.clock(at);
        let data = copper.address().map_or(0, |a| list[a as usize / 2]);
        if let Some(write) = copper.retire(data) {
            assert_eq!(write, (0x009c, 0x8010));
            return Some(tick);
        }
        copper.clock(at, &raster, control, tick < busy_until, false);
    }
    None
}

#[test]
fn wait_rechecks_busy_but_skip_samples_it_once() {
    assert_eq!(first_move(0x7ffe, 513), None);
    let release = first_move(0x7ffe, 240).unwrap();
    assert!(release > 240);
    let bypass = first_move(0xfffe, 513).unwrap();
    assert!(bypass < 240);
    assert_eq!(Some(bypass), first_move(0x7ffe, 0));
    assert_eq!(first_move(0x7fff, 0), None);
    assert_eq!(first_move(0xffff, 513), None);
    assert!(first_move(0x7fff, 513).unwrap() < 240);
}

#[test]
fn queued_reload_waits_for_master_and_wraps_at_the_chip_boundary() {
    let mut raster = Raster::default();
    let mut control = DmaControl::default();
    let mut copper = Copper::default();
    copper.write(0x084, 0xffff);
    copper.write(0x086, 0xffff);
    copper.write(0x08a, 0);
    control.write(0x8080);
    let mut reads = Vec::new();
    for tick in (8..=240).step_by(8) {
        if tick == 128 {
            control.write(0x8200);
        }
        let at = Tick(tick);
        let _ = raster.clock(at);
        let _ = copper.retire(if copper.address() == Some(0) {
            0xfffe
        } else {
            0xffff
        });
        copper.clock(at, &raster, control, false, false);
        if let Some(address) = copper.address() {
            assert!(tick > 128);
            reads.push(address);
        }
    }
    assert_eq!(reads, [0, 0x7_fffe, 0]);
}
