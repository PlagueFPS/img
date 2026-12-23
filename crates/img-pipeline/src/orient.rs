use img_codecs::{CodecError, MAX_INPUT_PIXELS, try_alloc_rgba};
use img_core::Parallelism;
use rayon::prelude::*;

/// Rows and columns are swapped in squares of this many pixels, so that both the pixels that are
/// read and those that are written stay in the cache.
const TILE: usize = 32;

type Pixel = [u8; 4];

/// Applies EXIF orientation (1..=8) to a straight RGBA8 pixel buffer, returning the
/// physically upright `(width, height, rgba)`.
pub fn apply_orientation(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    orientation: u16,
    parallelism: Parallelism,
) -> Result<(u32, u32, Vec<u8>), CodecError> {
    if orientation <= 1 || orientation > 8 {
        return Ok((width, height, rgba));
    }

    let (out_w, out_h) = if matches!(orientation, 5..=8) {
        (height, width)
    } else {
        (width, height)
    };
    let mut dst = try_alloc_rgba(out_w, out_h, MAX_INPUT_PIXELS)?;

    let (w, h) = (width as usize, height as usize);
    let src = rgba.as_chunks::<4>().0;
    let row = |y: usize| &src[y * w..(y + 1) * w];
    let fill = |(band, rows): (usize, &mut [Pixel])| {
        let top = band * TILE;
        match orientation {
            // Flip horizontal
            2 => fill_rows(rows, w, |y, to| copy_reversed(row(top + y), to)),
            // Rotate 180
            3 => fill_rows(rows, w, |y, to| copy_reversed(row(h - 1 - top - y), to)),
            // Flip vertical
            4 => fill_rows(rows, w, |y, to| to.copy_from_slice(row(h - 1 - top - y))),
            // Transpose
            5 => fill_tiles(rows, h, |x, y| src[x * w + top + y]),
            // Rotate 90 CW
            6 => fill_tiles(rows, h, |x, y| src[(h - 1 - x) * w + top + y]),
            // Transverse
            7 => fill_tiles(rows, h, |x, y| src[(h - 1 - x) * w + w - 1 - top - y]),
            // Rotate 270 CW
            _ => fill_tiles(rows, h, |x, y| src[x * w + w - 1 - top - y]),
        }
    };

    let band_len = out_w as usize * TILE;
    let pixels = dst.as_chunks_mut::<4>().0;
    match parallelism {
        Parallelism::WithinImage => {
            pixels.par_chunks_mut(band_len).enumerate().for_each(fill);
        }
        Parallelism::AcrossImages => pixels.chunks_mut(band_len).enumerate().for_each(fill),
    }

    Ok((out_w, out_h, dst))
}

fn copy_reversed(from: &[Pixel], to: &mut [Pixel]) {
    for (to, from) in to.iter_mut().zip(from.iter().rev()) {
        *to = *from;
    }
}

fn fill_rows(rows: &mut [Pixel], width: usize, fill_row: impl Fn(usize, &mut [Pixel])) {
    for (y, row) in rows.chunks_exact_mut(width).enumerate() {
        fill_row(y, row);
    }
}

/// `pixel` gets the column and the row, counted from the first of `rows`.
fn fill_tiles(rows: &mut [Pixel], width: usize, pixel: impl Fn(usize, usize) -> Pixel) {
    for left in (0..width).step_by(TILE) {
        for (y, row) in rows.chunks_exact_mut(width).enumerate() {
            for (x, to) in (left..).zip(row[left..].iter_mut().take(TILE)) {
                *to = pixel(x, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the pixel at `x` and `y` goes.
    fn moved(orientation: u16, (w, h): (usize, usize), (x, y): (usize, usize)) -> (usize, usize) {
        match orientation {
            2 => (w - 1 - x, y),
            3 => (w - 1 - x, h - 1 - y),
            4 => (x, h - 1 - y),
            5 => (y, x),
            6 => (h - 1 - y, x),
            7 => (h - 1 - y, w - 1 - x),
            8 => (y, w - 1 - x),
            _ => (x, y),
        }
    }

    #[test]
    fn every_pixel_goes_where_the_orientation_says() {
        for (w, h) in [(1, 1), (1, 40), (40, 1), (31, 33), (64, 32), (101, 67)] {
            let rgba: Vec<u8> = (0..w * h).flat_map(|i| (i as u32).to_le_bytes()).collect();
            for orientation in 0..=9 {
                for parallelism in [Parallelism::AcrossImages, Parallelism::WithinImage] {
                    let (out_w, _, out) = apply_orientation(
                        w as u32,
                        h as u32,
                        rgba.clone(),
                        orientation,
                        parallelism,
                    )
                    .unwrap();
                    for y in 0..h {
                        for x in 0..w {
                            let (to_x, to_y) = moved(orientation, (w, h), (x, y));
                            let (from, to) = (y * w + x, to_y * out_w as usize + to_x);
                            assert_eq!(rgba[from * 4..][..4], out[to * 4..][..4]);
                        }
                    }
                }
            }
        }
    }
}
