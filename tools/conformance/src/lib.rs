//! Host-side comparison of independently recorded observations.
pub mod compare;
pub mod stop;
use rumiga_core::KIB;

/// Count host-allocator calls within the current test thread.
pub fn allocations(run: impl FnOnce()) -> u64 {
    allocation_counter::measure(run).count_total
}

/// Synthetic reset vectors and a window of original guest words.
/// # Panics
/// The fixture must fit the board and use valid hexadecimal.
#[must_use]
pub fn rom(pc: u32, words: &str) -> Vec<u8> {
    let mut image = vec![0; 256 * KIB];
    image[..4].copy_from_slice(&0x4000_u32.to_be_bytes());
    image[4..8].copy_from_slice(&pc.to_be_bytes());
    for (i, s) in words.split_whitespace().enumerate() {
        let offset = (pc as usize & 0x3_ffff) + i * 2;
        image[offset..offset + 2]
            .copy_from_slice(&u16::from_str_radix(s, 16).unwrap().to_be_bytes());
    }
    image
}
pub mod audio;
pub mod bitplanes;
pub mod blitter;
pub mod copper;
pub mod denise;
pub mod df0;
pub mod pal;
pub mod ports;
pub mod rtl;
pub mod sprites;
