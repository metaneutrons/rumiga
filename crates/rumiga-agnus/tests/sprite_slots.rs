// PAL OCS, WinUAE 877cde8b custom.cpp generate_sprites. The control
// program in conformance/roms/sprites.txt ("single") observes the first
// request at 43768. Drive the port directly around those three stages.
use rumiga_agnus::{DmaControl, Raster, Sprites};
use rumiga_signals::Tick;

#[test]
fn the_address_is_sampled_at_grant_and_wraps_on_the_chip_bus() {
    let mut sprites = Sprites::default();
    let mut raster = Raster::default();
    let mut dma = DmaControl::default();
    dma.write(0x8220);
    for reg in [0x11e, 0x121, 0x141, 0x144, 0x146, 0x17e, 0x180] {
        assert!(!sprites.write(&raster, reg, 0));
    }
    for t in (8..=43800).step_by(8) {
        let _ = raster.clock(Tick(t));
        sprites.clock(Tick(t), &raster, dma, false, 0x2c4a);
        let bus = sprites.view();
        match t {
            43768 => {
                assert_eq!(bus.selected, Some(0x140));
                assert!(sprites.write(&raster, 0x120, 0xffff));
                assert!(sprites.write(&raster, 0x122, 0xffff));
            }
            43776 => assert_eq!(bus.grant.unwrap().address, 0x7fffe),
            43784 => {
                assert_eq!(bus.fetch.unwrap().data, 0x2c4a);
                assert_eq!(bus.selected, Some(0x142));
            }
            43792 => {
                assert_eq!(bus.grant.unwrap().address, 0);
                dma.write(0x20);
            }
            43800 => {
                assert_eq!(bus.fetch.unwrap().grant.reg, 0x142);
                assert!(bus.selected.is_none());
            }
            _ => assert_eq!(bus, rumiga_agnus::SpriteBus::default()),
        }
    }
}

#[test]
fn master_enable_and_start_stop_equality() {
    for mask in [0x8020, 0x8200, 0x8220] {
        let mut sprites = Sprites::default();
        let mut raster = Raster::default();
        let mut dma = DmaControl::default();
        dma.write(mask);
        let mut requests = Vec::new();
        for t in (8..=2100).step_by(8) {
            let _ = raster.clock(Tick(t));
            if t == 8 {
                assert!(sprites.write(&raster, 0x140, 0x0200));
                assert!(sprites.write(&raster, 0x142, 0x0200));
            }
            sprites.clock(Tick(t), &raster, dma, false, 0);
            if let Some(reg) = sprites.view().selected {
                requests.push(reg);
            }
        }
        let expected: &[u16] = if mask == 0x8220 { &[0x140, 0x142] } else { &[] };
        assert_eq!(requests, expected);
    }
}
