//! Work for the threads of the current rayon pool.

use rayon::prelude::*;

use crate::error::Result;
use crate::slice;
use crate::vec;

/// How many threads may work on an image.
#[derive(Clone, Copy)]
pub(crate) struct Threads(pub(crate) usize);

impl Threads {
    /// As many of `available` as are of use for that many macroblocks. More would mostly wait for
    /// each other, which takes processor time and can even make the image take longer.
    pub(crate) fn worthwhile(available: usize, macroblocks: usize) -> Self {
        const MAX: usize = 6;
        const MACROBLOCKS_PER_THREAD: usize = 800;
        let useful = (1 + macroblocks / MACROBLOCKS_PER_THREAD).min(MAX);
        Self(available.min(useful).max(1))
    }

    /// Calls `work` with each of `0..count`. The results, or else the first error, are in that order.
    pub(crate) fn map<T: Send>(
        self,
        count: usize,
        work: impl Fn(usize) -> Result<T> + Sync,
    ) -> Result<Vec<T>> {
        let mut out = vec::with_room(count)?;
        if self.0 > 1 && count > 1 {
            let results: Vec<_> = (0..count)
                .into_par_iter()
                // Otherwise the whole pool would take part.
                .with_min_len(count.div_ceil(self.0))
                .map(|index| slice::checked(|| work(index)))
                .collect();
            for result in results {
                out.push(result?);
            }
        } else {
            for index in 0..count {
                out.push(work(index)?);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;
    use crate::slice::InBounds;

    #[test]
    fn small_images_get_few_threads() {
        for (available, macroblocks, expected) in [
            (16, 1, 1),
            (16, 800, 2),
            (16, 100_000, 6),
            (4, 100_000, 4),
            (0, 1, 1),
        ] {
            assert_eq!(Threads::worthwhile(available, macroblocks).0, expected);
        }
    }

    #[test]
    fn what_goes_wrong_on_another_thread_is_an_error() {
        for threads in [Threads(1), Threads(4)] {
            let doubled = slice::checked(|| threads.map(9, |index| Ok(2 * index)));
            assert_eq!(doubled, Ok((0..9).map(|index| 2 * index).collect()));
            let wrong = slice::checked(|| threads.map(9, |index| Ok([0; 8].value(index))));
            assert_eq!(wrong, Err(Error::Internal));
        }
    }
}
