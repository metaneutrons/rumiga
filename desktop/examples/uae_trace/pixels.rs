// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Compare the complete double-height UAE raster before host scaling.

use rumiga_core::playfield::{DISPLAY_HEIGHT, DISPLAY_LEFT_HPOS, DISPLAY_WIDTH};
use std::io::{self, Read, Write};

const WIDTH: usize = 752;
const HEIGHT: usize = 572;
const STRIDE: usize = DISPLAY_WIDTH as usize;
/// First line under PAL and NTSC, and the rows of a short field. The
/// recording pads NTSC to the PAL height.
const RASTERS: [(u16, usize); 2] = [(26, HEIGHT), (21, 482)];
const _: () = assert!(DISPLAY_LEFT_HPOS == 92 && STRIDE >= WIDTH);
const _: () = assert!(DISPLAY_HEIGHT as usize * 2 >= HEIGHT);

pub struct Reference<R> {
    stream: R,
    raster: Vec<u8>,
}

impl<R: Read> Reference<R> {
    pub(super) fn new(stream: R) -> Self {
        Self {
            stream,
            raster: vec![0; WIDTH * HEIGHT * 2],
        }
    }

    pub(super) fn compare(
        &mut self,
        field: u32,
        first_line: u16,
        screen: &[u16],
        out: &mut impl Write,
    ) -> io::Result<()> {
        let height = RASTERS.iter().find(|raster| raster.0 == first_line);
        let Some(&(_, height)) = height else {
            return Err(io::Error::other("expected the native framebuffer"));
        };
        if screen.len() != STRIDE * DISPLAY_HEIGHT as usize {
            return Err(io::Error::other("expected the native framebuffer"));
        }
        let mut id = [0; 4];
        self.stream.read_exact(&mut id)?;
        if u32::from_le_bytes(id) != field {
            return Err(io::Error::other(format!("expected pixel field {field}")));
        }
        self.stream.read_exact(&mut self.raster)?;
        let mut count = 0;
        let mut first = None;
        let (lines, _) = self.raster.as_chunks::<{ WIDTH * 2 }>();
        for (y, line) in lines[..height].iter().enumerate() {
            // Check both physical lines. Rumiga stores each line once
            // and has two more columns at the right edge than the reference raster.
            let start = (y / 2) * STRIDE;
            let row = &screen[start..start + WIDTH];
            let (words, _) = line.as_chunks::<2>();
            for (x, (&bytes, &actual)) in words.iter().zip(row).enumerate() {
                let expected = u16::from_le_bytes(bytes);
                if expected != actual {
                    count += 1;
                    first.get_or_insert((x, y, expected, actual));
                }
            }
        }
        if field == 1 {
            writeln!(
                out,
                "field,differing_pixels,first_x,first_y,vpos,reference_rgb565,rumiga_rgb565"
            )?;
        }
        if let Some((x, y, expected, actual)) = first {
            let vpos = usize::from(first_line) + y / 2;
            writeln!(
                out,
                "{field},{count},{x},{y},{vpos},{expected:04X},{actual:04X}"
            )
        } else {
            writeln!(out, "{field},0,,,,,")
        }
    }

    pub(super) fn finish(mut self) -> io::Result<()> {
        if self.stream.read(&mut [0])? != 0 {
            return Err(io::Error::other("trailing data in UAE pixel reference"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank() -> (Vec<u8>, Vec<u16>) {
        let mut bytes = vec![0; 4 + WIDTH * HEIGHT * 2];
        bytes[..4].copy_from_slice(&1_u32.to_le_bytes());
        (bytes, vec![0; STRIDE * DISPLAY_HEIGHT as usize])
    }

    #[test]
    fn compares_both_rows_at_the_native_stride_without_padding() {
        let (mut bytes, mut screen) = blank();
        screen[WIDTH] = 0xffff;
        screen[STRIDE + 5] = 0x1234;
        for y in [2, 3] {
            let pos = 4 + 2 * (y * WIDTH + 5);
            bytes[pos..pos + 2].copy_from_slice(&[0x34, 0x12]);
        }
        let mut out = vec![];
        let mut reference = Reference::new(bytes.as_slice());
        reference
            .compare(1, RASTERS[0].0, &screen, &mut out)
            .unwrap();
        reference.finish().unwrap();
        assert!(out.ends_with(b"1,0,,,,,\n"));

        // Only the second copy differs. Include the last pixel too.
        bytes[4 + 2 * (3 * WIDTH + 5)] = 0x35;
        *bytes.last_mut().unwrap() = 0x80;
        let mut reference = Reference::new(bytes.as_slice());
        reference
            .compare(1, RASTERS[0].0, &screen, &mut out)
            .unwrap();
        assert!(out.ends_with(b"1,2,5,3,27,1235,1234\n"));
    }

    #[test]
    fn ntsc_ends_at_the_last_line_of_a_short_field() {
        let (bytes, mut screen) = blank();
        screen[241 * STRIDE] = 1;
        let mut out = vec![];
        let mut reference = Reference::new(bytes.as_slice());
        reference.compare(1, 21, &screen, &mut out).unwrap();
        assert!(out.ends_with(b"1,0,,,,,\n"));
        screen[240 * STRIDE] = 1;
        let mut reference = Reference::new(bytes.as_slice());
        reference.compare(1, 21, &screen, &mut out).unwrap();
        assert!(out.ends_with(b"1,2,0,480,261,0000,0001\n"));
    }

    #[test]
    fn rejects_wrong_geometry_field_number_short_and_trailing_data() {
        let (mut bytes, screen) = blank();
        let mut out = vec![];
        let mut reference = Reference::new(bytes.as_slice());
        assert!(reference.compare(1, 22, &screen, &mut out).is_err());
        assert!(
            reference
                .compare(2, RASTERS[0].0, &screen, &mut out)
                .is_err()
        );
        bytes.pop();
        let mut short = Reference::new(bytes.as_slice());
        assert!(short.compare(1, RASTERS[0].0, &screen, &mut out).is_err());
        bytes.extend([0, 0]);
        let mut long = Reference::new(bytes.as_slice());
        long.compare(1, RASTERS[0].0, &screen, &mut out).unwrap();
        assert!(long.finish().is_err());
    }
}
