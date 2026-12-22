//! The image data of a PNG, compressed in pieces that several threads can work on.
//!
//! Each piece is a fixed number of rows, whatever the number of threads, so the output is always
//! the same. A piece may refer back to the rows before it, as if it were all one stream.

use flate2::{Compress, CompressError, Compression, FlushCompress, Status};
use img_core::Parallelism;

use crate::error::CodecError;

/// Smaller pieces keep more threads busy, but each one costs a few bytes.
const PIECE_LEN: usize = 128 * 1024;
/// How far back deflate can refer.
const WINDOW_LEN: usize = 32 * 1024;
/// The filters look at 32 bytes at a time, which compilers turn into SIMD.
const LANES: usize = 32;

/// The size of the uncompressed image.
#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub row_len: usize,
    pub height: usize,
    pub bytes_per_pixel: usize,
}

/// Returns a zlib stream of the filtered rows. `read_row` stores the samples of the row it is given.
pub fn compress(
    read_row: impl Fn(usize, &mut [u8]) + Sync,
    layout: Layout,
    level: u32,
    parallelism: Parallelism,
) -> Result<Vec<u8>, CodecError> {
    let filtered_len = layout.row_len + 1;
    let rows_per_piece = PIECE_LEN.div_ceil(filtered_len);
    let count = layout.height.div_ceil(rows_per_piece);

    let pieces = parallelism.map(count, |index| {
        let start = index * rows_per_piece;
        let end = (start + rows_per_piece).min(layout.height);
        let window_rows = WINDOW_LEN.div_ceil(filtered_len).min(start);

        let filtered = filter_rows(&read_row, layout, start - window_rows, end);
        let (window, piece) = filtered.split_at(window_rows * filtered_len);
        let window = &window[window.len().saturating_sub(WINDOW_LEN)..];
        let checksum = simd_adler32::adler32(&piece);
        deflate(window, piece, level, end == layout.height)
            .map(|compressed| (compressed, checksum, piece.len()))
    });

    // RFC 1950: deflate with a window of 32 KB, and a hint about the level.
    let mut out = vec![0x78, if level >= 7 { 0xDA } else { 0x9C }];
    let mut checksum = 1;
    for piece in pieces {
        let (compressed, piece_checksum, len) = piece.map_err(|err| CodecError::Encode {
            format: "png",
            message: err.to_string(),
        })?;
        out.extend_from_slice(&compressed);
        checksum = joined_checksum(checksum, piece_checksum, len);
    }
    out.extend_from_slice(&checksum.to_be_bytes());
    Ok(out)
}

fn deflate(
    window: &[u8],
    piece: &[u8],
    level: u32,
    is_last: bool,
) -> Result<Vec<u8>, CompressError> {
    let mut stream = Compress::new(Compression::new(level), false);
    if !window.is_empty() {
        stream.set_dictionary(window)?;
    }
    // A sync flush ends at a whole byte, so that the next piece can follow.
    let flush = if is_last {
        FlushCompress::Finish
    } else {
        FlushCompress::Sync
    };
    let mut out = Vec::with_capacity(piece.len() / 2 + 64);
    loop {
        let consumed = usize::try_from(stream.total_in()).unwrap_or(usize::MAX);
        let status = stream.compress_vec(&piece[consumed.min(piece.len())..], &mut out, flush)?;
        // Room to spare means that there was nothing left to write.
        if status == Status::StreamEnd || (!is_last && out.len() < out.capacity()) {
            return Ok(out);
        }
        out.reserve(piece.len() / 4 + 64);
    }
}

/// The Adler-32 of two parts from that of each. The second one is `len` long.
fn joined_checksum(first: u32, second: u32, len: usize) -> u32 {
    const BASE: u64 = 65_521;
    let halves = |sum: u32| (u64::from(sum & 0xFFFF), u64::from(sum >> 16));
    let ((a1, b1), (a2, b2)) = (halves(first), halves(second));
    let a = (a1 + a2 + BASE - 1) % BASE;
    // The first sum was added to the second one for each byte that followed.
    let b = (b1 + b2 + (len as u64 % BASE) * (a1 + BASE - 1)) % BASE;
    u32::try_from(b << 16 | a).unwrap_or_default()
}

/// Rows `start..end`, each behind the number of its filter.
fn filter_rows(
    read_row: impl Fn(usize, &mut [u8]),
    layout: Layout,
    start: usize,
    end: usize,
) -> Vec<u8> {
    let Layout {
        row_len,
        bytes_per_pixel,
        ..
    } = layout;
    let mut above = vec![0; row_len];
    let mut current = vec![0; row_len];
    if start > 0 {
        read_row(start - 1, &mut above);
    }
    let mut candidate = vec![0; row_len];
    let mut out = vec![0; (end - start) * (row_len + 1)];
    for (y, out) in (start..end).zip(out.chunks_exact_mut(row_len + 1)) {
        read_row(y, &mut current);
        if let Some((number, best)) = out.split_first_mut() {
            *number = filter_row(&current, &above, bytes_per_pixel, &mut candidate, best);
        }
        std::mem::swap(&mut above, &mut current);
    }
    out
}

/// Puts the row that likely compresses best into `best` and returns the number of its filter.
fn filter_row(
    current: &[u8],
    above: &[u8],
    bytes_per_pixel: usize,
    candidate: &mut [u8],
    best: &mut [u8],
) -> u8 {
    const UP: u8 = 2;
    const SUB: u8 = 1;
    const AVERAGE: u8 = 3;
    const PAETH: u8 = 4;

    let mut least = u64::MAX;
    let mut choice = 0;
    // The order decides between filters that are equally good.
    for number in [UP, SUB, AVERAGE, PAETH] {
        match number {
            UP => predict(current, above, bytes_per_pixel, candidate, |_, up, _| up),
            SUB => predict(current, above, bytes_per_pixel, candidate, |left, _, _| {
                left
            }),
            AVERAGE => predict(current, above, bytes_per_pixel, candidate, |left, up, _| {
                (left & up) + ((left ^ up) >> 1)
            }),
            _ => predict(current, above, bytes_per_pixel, candidate, paeth),
        }
        let sum = sum_of_magnitudes(candidate);
        if sum <= least {
            least = sum;
            choice = number;
            best.copy_from_slice(candidate);
            if sum == 0 {
                break;
            }
        }
    }
    choice
}

/// Stores how far each byte is from what `predictor` makes of the bytes to the left, above, and
/// above to the left.
#[inline(always)]
fn predict(
    current: &[u8],
    above: &[u8],
    bytes_per_pixel: usize,
    out: &mut [u8],
    predictor: impl Fn(u8, u8, u8) -> u8,
) {
    let (first_out, out) = out.split_at_mut(bytes_per_pixel);
    let (first, rest) = current.split_at(bytes_per_pixel);
    let (first_up, up) = above.split_at(bytes_per_pixel);
    for ((out, &byte), &up) in first_out.iter_mut().zip(first).zip(first_up) {
        *out = byte.wrapping_sub(predictor(0, up, 0));
    }

    let (left, up_left) = (&current[..rest.len()], &above[..rest.len()]);
    let (out, out_tail) = out.as_chunks_mut::<LANES>();
    let (rest, rest_tail) = rest.as_chunks::<LANES>();
    let (left, left_tail) = left.as_chunks::<LANES>();
    let (up, up_tail) = up.as_chunks::<LANES>();
    let (up_left, up_left_tail) = up_left.as_chunks::<LANES>();
    for ((((out, byte), left), up), up_left) in
        out.iter_mut().zip(rest).zip(left).zip(up).zip(up_left)
    {
        for i in 0..LANES {
            out[i] = byte[i].wrapping_sub(predictor(left[i], up[i], up_left[i]));
        }
    }
    for ((((out, &byte), &left), &up), &up_left) in out_tail
        .iter_mut()
        .zip(rest_tail)
        .zip(left_tail)
        .zip(up_tail)
        .zip(up_left_tail)
    {
        *out = byte.wrapping_sub(predictor(left, up, up_left));
    }
}

/// RFC 2083 section 6.6, without leaving 8 bits.
#[inline(always)]
fn paeth(left: u8, up: u8, up_left: u8) -> u8 {
    let to_left = up.abs_diff(up_left);
    let to_up = left.abs_diff(up_left);
    // If `up_left` is between the others, its distance is the difference of theirs. If it is
    // beyond both, it is the farthest and can be left out.
    let is_between = (up_left >= left) != (up_left >= up);
    let to_up_left = if is_between {
        to_left.abs_diff(to_up)
    } else {
        u8::MAX
    };
    if to_left <= to_up && to_left <= to_up_left {
        left
    } else if to_up <= to_up_left {
        up
    } else {
        up_left
    }
}

fn sum_of_magnitudes(bytes: &[u8]) -> u64 {
    let magnitude = |&byte: &u8| u32::from(byte.cast_signed().unsigned_abs());
    let (chunks, tail) = bytes.as_chunks::<LANES>();
    let chunks = chunks
        .iter()
        .map(|chunk| u64::from(chunk.iter().map(magnitude).sum::<u32>()));
    chunks.sum::<u64>() + u64::from(tail.iter().map(magnitude).sum::<u32>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paeth_is_that_of_the_specification() {
        for left in 0..=255_u8 {
            for up in (0..=255_u8).step_by(3) {
                for up_left in 0..=255_u8 {
                    let [a, b, c] = [left, up, up_left].map(i16::from);
                    let estimate = a + b - c;
                    let distances = [a, b, c].map(|it| (estimate - it).abs());
                    let expected = if distances[0] <= distances[1] && distances[0] <= distances[2] {
                        left
                    } else if distances[1] <= distances[2] {
                        up
                    } else {
                        up_left
                    };
                    assert_eq!(paeth(left, up, up_left), expected, "{left} {up} {up_left}");
                }
            }
        }
    }

    #[test]
    fn checksums_can_be_joined() {
        let bytes: Vec<u8> = (0..200_000_u32).map(|i| (i * 31 % 251) as u8).collect();
        for middle in [0, 1, 65_520, 65_521, 65_522, 131_072, bytes.len()] {
            let (first, second) = bytes.split_at(middle);
            let joined = joined_checksum(
                simd_adler32::adler32(&first),
                simd_adler32::adler32(&second),
                second.len(),
            );
            assert_eq!(joined, simd_adler32::adler32(&bytes.as_slice()));
        }
    }
}
