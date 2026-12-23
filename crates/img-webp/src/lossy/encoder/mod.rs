//! Pixels to VP8, as libwebp does it with method 4.

mod analysis;
mod bool_writer;
mod border;
mod candidates;
mod chroma;
mod cost;
mod header;
mod luma;
mod memo;
mod picture;
mod rows;
mod segments;
mod tokens;

use self::bool_writer::BoolWriter;
use self::cost::Costs;
use self::header::Modes;
use self::picture::Picture;
use self::rows::{Bottoms, Neighbors, Stretch};
use self::segments::{Coding, Segments};
use self::tokens::Tokens;
use super::{CoefficientProbabilities, FRAME_HEADER_LEN, SEGMENTS};
use crate::error::{Error, Result};
use crate::slice::InBounds;
use crate::threads::Threads;
use crate::vec;

// https://github.com/webmproject/libwebp/blob/4fa21912338357f89e4fd51cf2368325b59e9bd9/src/enc/frame_enc.c#L37
const MAX_MODES_COST: u64 = ((header::MAX_FIRST_PARTITION_LEN as u64 + 1) - 2048) << 11;

/// The payload of a `VP8 ` chunk, padded to an even length.
// https://github.com/webmproject/libwebp/blob/4fa21912338357f89e4fd51cf2368325b59e9bd9/src/enc/frame_enc.c#L788
// It and its stages are out of line, so that their stack frames do not add up.
#[inline(never)]
pub(crate) fn encode(
    rgba: &[[u8; 4]],
    width: usize,
    height: usize,
    has_alpha: bool,
    quality: u8,
    threads: Threads,
) -> Result<Vec<u8>> {
    let picture = Picture::new(rgba, width, height, has_alpha, threads)?;
    let mut segments = Segments::new(analysis::analyze(&picture, threads)?, quality);
    let mut costs = Costs::new()?;
    // https://github.com/webmproject/libwebp/blob/4fa21912338357f89e4fd51cf2368325b59e9bd9/src/enc/webp_enc.c#L108
    let mut max_subblock_modes_cost = 256 * 16 * 16;
    loop {
        segments.start_pass();
        let codings = segments.codings(max_subblock_modes_cost)?;
        let mut pass = Pass {
            tokens: Tokens::new()?,
            modes: vec::with_room(segments.map.len())?,
            modes_cost: segments.map_cost,
            max_edges: [0; SEGMENTS],
        };
        pass.run(&picture, &segments.map, &codings, &mut costs, threads)?;
        let can_cut_down = max_subblock_modes_cost > 0;
        if !can_cut_down || pass.modes_cost <= MAX_MODES_COST {
            let probabilities = pass.tokens.probabilities();
            match pass.write_modes(&mut segments, &probabilities, width, height) {
                Err(Error::TooLarge) if can_cut_down && pass.has_subblock_modes() => {}
                out => {
                    drop(picture);
                    return pass.tokens.append_to(out?, &probabilities);
                }
            }
        }
        max_subblock_modes_cost /= 2;
    }
}

/// The outcome of going through all macroblocks.
struct Pass {
    tokens: Tokens,
    modes: Vec<Modes>,
    modes_cost: u64,
    max_edges: [u16; SEGMENTS],
}

impl Pass {
    #[inline(never)]
    fn run(
        &mut self,
        picture: &Picture,
        map: &[u8],
        codings: &[Coding; SEGMENTS],
        costs: &mut Costs,
        threads: Threads,
    ) -> Result<()> {
        let bottoms = Bottoms::new(map.len())?;
        let mut left = Neighbors::default();
        let refresh_interval = (map.len() / 8).max(96);
        let mut range = 0..refresh_interval.min(map.len());
        while !range.is_empty() {
            let end = range.end;
            let stretch = Stretch {
                picture,
                map,
                codings,
                costs: &costs.levels,
                bottoms: &bottoms,
                range,
                left,
            };
            for row in stretch.run(threads)? {
                self.tokens.append(row.tokens)?;
                self.modes.extend(row.modes);
                self.modes_cost += row.modes_cost;
                for (max, edge) in self.max_edges.iter_mut().zip(row.max_edges) {
                    *max = edge.max(*max);
                }
                left = row.right;
            }
            // The one for which the costs are refreshed does not count.
            range = end..(end + refresh_interval + 1).min(map.len());
            if !range.is_empty() {
                costs.update(&self.tokens.probabilities());
            }
        }
        Ok(())
    }

    fn has_subblock_modes(&self) -> bool {
        let mut modes = self.modes.iter();
        modes.any(|it| matches!(it.luma, luma::Mode::Subblocks(_)))
    }

    /// The frame up to the end of the first partition.
    #[inline(never)]
    fn write_modes(
        &self,
        segments: &mut Segments,
        probabilities: &CoefficientProbabilities,
        width: usize,
        height: usize,
    ) -> Result<Vec<u8>> {
        let filter_level = segments.adjust_filter_levels(self.max_edges);
        let mut writer = BoolWriter::new(vec::filled(0, FRAME_HEADER_LEN)?);
        header::write_parameters(&mut writer, segments, filter_level, probabilities);
        header::write_modes(&mut writer, segments, &self.modes, width.div_ceil(16));
        let mut out = writer.finish()?;
        let frame_header = header::uncompressed(width, height, out.len() - FRAME_HEADER_LEN)?;
        out.set_chunk(0, frame_header);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lossy::{MacroblockMode, SubblockMode};
    use crate::slice;

    #[test]
    fn one_macroblock_is_enough_to_have_subblock_modes() -> Result<()> {
        let chroma = MacroblockMode::Dc;
        let whole = luma::Mode::Whole(chroma);
        let subblocks = luma::Mode::Subblocks([[SubblockMode::Dc; 4]; 4]);
        for (lumas, expected) in [
            ([whole; 2], false),
            ([whole, subblocks], true),
            ([subblocks, whole], true),
            ([subblocks; 2], true),
        ] {
            let pass = Pass {
                tokens: Tokens::new()?,
                modes: lumas.map(|luma| Modes { luma, chroma }).into(),
                modes_cost: 0,
                max_edges: [0; SEGMENTS],
            };
            assert_eq!(pass.has_subblock_modes(), expected);
        }
        Ok(())
    }

    #[test]
    fn the_number_of_threads_does_not_change_the_output() -> Result<()> {
        let (width, height) = (400, 290);
        let rgba: Vec<[u8; 4]> = (0..width * height)
            .map(|i| {
                [
                    i as u8 ^ (i >> 9) as u8,
                    (i >> 3) as u8,
                    (i >> 7) as u8,
                    255,
                ]
            })
            .collect();
        let one = encode(&rgba, width, height, false, 80, Threads(1))?;
        for threads in [2, 5, 32].map(Threads) {
            assert!(one == encode(&rgba, width, height, false, 80, threads)?);
        }
        Ok(())
    }

    /// Nothing may wait forever for a row that ended early.
    #[test]
    fn a_missing_macroblock_is_an_error_on_any_number_of_threads() -> Result<()> {
        let (width, height) = (160, 160);
        let rgba: Vec<[u8; 4]> = (0..width * height)
            .map(|i| [i as u8, (i >> 3) as u8, (i >> 7) as u8, 255])
            .collect();
        for threads in [1, 2, 8].map(Threads) {
            for missing in [0, 4, 9] {
                let mut picture = Picture::new(&rgba, width, height, false, threads)?;
                let segments = Segments::new(analysis::analyze(&picture, threads)?, 80);
                for row in picture.rows.iter_mut().skip(missing).take(1) {
                    row.truncate(5);
                }
                let result = slice::checked(|| {
                    let mut pass = Pass {
                        tokens: Tokens::new()?,
                        modes: Vec::new(),
                        modes_cost: 0,
                        max_edges: [0; SEGMENTS],
                    };
                    let codings = segments.codings(0)?;
                    pass.run(
                        &picture,
                        &segments.map,
                        &codings,
                        &mut Costs::new()?,
                        threads,
                    )
                });
                assert_eq!(result, Err(Error::Internal));
            }
        }
        Ok(())
    }
}
