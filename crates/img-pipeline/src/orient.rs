use img_codecs::{CodecError, MAX_INPUT_PIXELS, try_alloc_rgba};

/// Applies EXIF orientation (1..=8) to a straight RGBA8 pixel buffer, returning the
/// physically upright `(width, height, rgba)`.
pub fn apply_orientation(
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    orientation: u16,
) -> Result<(u32, u32, Vec<u8>), CodecError> {
    if orientation <= 1 || orientation > 8 {
        return Ok((width, height, rgba));
    }

    let w = width as usize;
    let h = height as usize;
    let (out_w, out_h) = if matches!(orientation, 5..=8) {
        (height, width)
    } else {
        (width, height)
    };
    let ow = out_w as usize;
    let mut dst = try_alloc_rgba(out_w, out_h, MAX_INPUT_PIXELS)?;

    for y in 0..h {
        for x in 0..w {
            let (nx, ny) = match orientation {
                2 => (w - 1 - x, y),         // Flip horizontal
                3 => (w - 1 - x, h - 1 - y), // Rotate 180
                4 => (x, h - 1 - y),         // Flip vertical
                5 => (y, x),                 // Transpose
                6 => (h - 1 - y, x),         // Rotate 90 CW
                7 => (h - 1 - y, w - 1 - x), // Transverse
                8 => (y, w - 1 - x),         // Rotate 270 CW
                _ => (x, y),
            };
            let src_idx = (y * w + x) * 4;
            let dst_idx = (ny * ow + nx) * 4;
            dst[dst_idx..dst_idx + 4].copy_from_slice(&rgba[src_idx..src_idx + 4]);
        }
    }

    Ok((out_w, out_h, dst))
}
