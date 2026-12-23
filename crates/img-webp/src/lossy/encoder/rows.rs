//! Goes through macroblocks on several threads, with the same outcome as one after the other.
//!
//! A macroblock depends on the one to its left and on those above it, up to the one above and to
//! the right. So a row can follow the row above it at a distance of two macroblocks. Each thread
//! takes one row after the other, always the topmost that is left. That way whatever a row waits
//! for is already being worked on.

use core::ops::Range;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use img_highway::webp::{Macroblock, Scratch};

use super::cost::LevelCosts;
use super::header::Modes;
use super::memo::Memo;
use super::picture::Picture;
use super::segments::Coding;
use super::tokens::Pages;
use super::{chroma, luma};
use crate::array::At;
use crate::error::{Error, Result};
use crate::lossy::{BlockType, SEGMENTS};
use crate::slice::{InBounds, known};
use crate::threads::Threads;
use crate::vec;

/// How often to look for something without giving up the processor.
const SPINS: u32 = 128;

/// What a macroblock leaves to the one below it, or to the one on its right.
#[derive(Clone, Copy, Default)]
pub(super) struct Neighbors {
    luma: luma::Neighbor,
    chroma: chroma::Neighbor,
}

type Memos<'a> = [(
    Memo<'a, [[[u8; 4]; 4]; 16], luma::Around, luma::Choice>,
    Memo<'a, [[[u8; 4]; 4]; 8], chroma::Around, chroma::Choice>,
); SEGMENTS];

/// The outcome for some macroblocks in a row.
pub(super) struct Row {
    pub(super) tokens: Pages,
    pub(super) modes: Vec<Modes>,
    pub(super) modes_cost: u64,
    pub(super) max_edges: [u16; SEGMENTS],
    /// Of the last macroblock.
    pub(super) right: Neighbors,
}

impl Row {
    fn new(macroblocks: usize) -> Result<Self> {
        Ok(Self {
            tokens: Pages::new(macroblocks),
            modes: vec::with_room(macroblocks)?,
            modes_cost: 0,
            max_edges: [0; SEGMENTS],
            right: Neighbors::default(),
        })
    }

    fn record(&mut self, luma: &luma::Choice, chroma: &chroma::Choice, segment: u8) -> Result<()> {
        self.modes.push(Modes {
            luma: luma.mode,
            chroma: chroma.mode,
        });
        self.modes_cost += (luma.mode_cost + chroma.mode_cost) as u64;
        let max_edge = self.max_edges.at_mut(segment.into());
        *max_edge = luma.edge.max(*max_edge);
        match luma.mode {
            luma::Mode::Whole(_) => {
                let y2 = core::slice::from_ref(&luma.y2);
                self.tokens.record(BlockType::Y2, y2)?;
                self.tokens
                    .record(BlockType::LumaWithoutDc, &luma.residuals)?;
            }
            luma::Mode::Subblocks(_) => {
                self.tokens.record(BlockType::LumaWithDc, &luma.residuals)?;
            }
        }
        self.tokens.record(BlockType::Chroma, &chroma.residuals)
    }
}

/// For each macroblock, what it leaves to the row below, as soon as that is known.
pub(super) struct Bottoms(Vec<OnceLock<Neighbors>>);

impl Bottoms {
    pub(super) fn new(macroblocks: usize) -> Result<Self> {
        let mut bottoms = vec::with_room(macroblocks)?;
        bottoms.resize_with(macroblocks, OnceLock::new);
        Ok(Self(bottoms))
    }
}

/// Macroblocks that go by the same costs.
pub(super) struct Stretch<'a> {
    pub(super) picture: &'a Picture,
    /// The segment of each macroblock.
    pub(super) map: &'a [u8],
    pub(super) codings: &'a [Coding; SEGMENTS],
    pub(super) costs: &'a [LevelCosts; 4],
    pub(super) bottoms: &'a Bottoms,
    /// Those before are done.
    pub(super) range: Range<usize>,
    /// Of the macroblock before `range`.
    pub(super) left: Neighbors,
}

impl Stretch<'_> {
    /// From top to bottom. The first and the last one may be parts of a row.
    pub(super) fn run(&self, threads: Threads) -> Result<Vec<Row>> {
        let width = self.picture.width.max(1);
        let rows = self.range.start / width..self.range.end.div_ceil(width);
        // Further threads would only wait.
        let lanes = threads.0.min(rows.len()).min(width.div_ceil(2)).max(1);
        let (next_row, is_stopped) = (AtomicUsize::new(rows.start), AtomicBool::new(false));
        let done = threads.map(lanes, |_| self.run_lane(&next_row, rows.end, &is_stopped))?;
        if is_stopped.into_inner() {
            // The next stretch would wait for what is missing.
            return Err(Error::Internal);
        }
        let mut done: Vec<_> = done.into_iter().flatten().collect();
        done.sort_unstable_by_key(|&(y, _)| y);
        Ok(done.into_iter().map(|(_, row)| row).collect())
    }

    fn run_lane(
        &self,
        next_row: &AtomicUsize,
        end: usize,
        is_stopped: &AtomicBool,
    ) -> Result<Vec<(usize, Row)>> {
        let mut stop = StopOthers {
            is_stopped,
            is_needed: true,
        };
        let [scratch] = &mut *vec::default_array::<Scratch, 1>()?;
        let mut memos = vec::default_array()?;
        let mut done = Vec::new();
        loop {
            let y = next_row.fetch_add(1, Ordering::Relaxed);
            if y >= end {
                break;
            }
            let Some(row) = self.run_row(y, is_stopped, scratch, &mut memos)? else {
                return Ok(done);
            };
            done.try_reserve(1)?;
            done.push((y, row));
        }
        stop.is_needed = false;
        Ok(done)
    }

    /// Returns `None` if this or another thread cannot go on.
    fn run_row<'a>(
        &'a self,
        y: usize,
        is_stopped: &AtomicBool,
        scratch: &mut Scratch,
        memos: &mut Memos<'a>,
    ) -> Result<Option<Row>> {
        let width = self.picture.width;
        let first = y * width;
        let columns = self.range.start.saturating_sub(first)..width.min(self.range.end - first);
        let macroblocks: &[Macroblock] = self.picture.rows.get(y).map_or(&[], Vec::as_slice);

        // Outside of the picture there is nothing.
        let bottom_above = |x: usize| match first.checked_sub(width) {
            Some(first_above) if x < width => self.bottom(first_above + x, is_stopped),
            _ => Some(Neighbors::default()),
        };

        let mut row = Row::new(columns.len())?;
        let mut above_left = Neighbors::default();
        if let Some(x) = columns.start.checked_sub(1) {
            row.right = self.left;
            let Some(bottom) = bottom_above(x) else {
                return Ok(None);
            };
            above_left = bottom;
        }
        let Some(mut above) = bottom_above(columns.start) else {
            return Ok(None);
        };
        for x in columns {
            let Some(above_right) = bottom_above(x + 1) else {
                return Ok(None);
            };
            let Some(samples) = known(macroblocks.get(x)) else {
                return Ok(None);
            };
            let segment = self.map.value(first + x);
            let coding = self.codings.at(segment.into());
            let (luma, chroma) = memos.at_mut(segment.into());
            let around = luma::Around {
                above: above.luma,
                left: row.right.luma,
                above_left: above_left.luma.samples,
                above_right: above_right.luma.samples,
            };
            let luma = luma.get(&samples.luma, &around, |out| {
                luma::choose(samples, &around, coding, self.costs, scratch, out);
            });
            let around = chroma::Around {
                above: above.chroma,
                left: row.right.chroma,
                above_left: above_left.chroma.samples,
            };
            let chroma = chroma.get(&samples.chroma, &around, |out| {
                let candidates = &mut scratch.chroma;
                chroma::choose(samples, &around, coding, self.costs, candidates, out);
            });
            (above_left, above) = (above, above_right);
            row.right = Neighbors {
                luma: luma.right,
                chroma: chroma.right,
            };
            if let Some(bottom) = known(self.bottoms.0.get(first + x)) {
                let _ = bottom.set(Neighbors {
                    luma: luma.bottom,
                    chroma: chroma.bottom,
                });
            }
            row.record(luma, chroma, segment)?;
        }
        Ok(Some(row))
    }

    /// Waits until the macroblock is done. Returns `None` if that may never be.
    #[inline(always)]
    fn bottom(&self, index: usize, is_stopped: &AtomicBool) -> Option<Neighbors> {
        let bottom = known(self.bottoms.0.get(index))?;
        let mut spins = 0;
        loop {
            if let Some(bottom) = bottom.get() {
                return Some(*bottom);
            }
            if is_stopped.load(Ordering::Relaxed) {
                return None;
            }
            if spins < SPINS {
                spins += 1;
                core::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }
}

/// Keeps others from waiting for a thread that ends early, be it with an error or a panic.
struct StopOthers<'a> {
    is_stopped: &'a AtomicBool,
    is_needed: bool,
}

impl Drop for StopOthers<'_> {
    fn drop(&mut self) {
        if self.is_needed {
            self.is_stopped.store(true, Ordering::Relaxed);
        }
    }
}
