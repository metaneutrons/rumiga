use rumiga_memory::{sample, strobe};
use rumiga_signals::Lanes;
#[test]
fn inactive_lane_is_untouched_and_bad_addresses_cannot_write() {
    let mut ram = [0x12, 0x34, 0x56, 0x78];
    assert!(strobe(&mut ram, 0, Lanes::Upper, 0xabcd));
    assert_eq!(sample(&ram, 0), Some(0xab34));
    assert!(strobe(&mut ram, 2, Lanes::Lower, 0xabcd));
    assert_eq!(sample(&ram, 2), Some(0x56cd));
    for offset in [1, 3, 4, usize::MAX - 1] {
        assert!(!strobe(&mut ram, offset, Lanes::Both, 0));
        assert_eq!(sample(&ram, offset), None);
    }
    assert_eq!(ram, [0xab, 0x34, 0x56, 0xcd]);
}
