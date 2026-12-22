use rayon::prelude::*;

/// Whether the work on one image may be spread over several threads.
///
/// This only changes how fast an image is done, never its bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Parallelism {
    /// Other images already keep the threads busy.
    #[default]
    AcrossImages,
    /// There are threads to spare for this image.
    WithinImage,
}

impl Parallelism {
    /// Calls `work` with each of `0..count` and returns the results in that order.
    pub fn map<T: Send>(self, count: usize, work: impl Fn(usize) -> T + Sync) -> Vec<T> {
        match self {
            Self::WithinImage if count > 1 => (0..count).into_par_iter().map(&work).collect(),
            _ => (0..count).map(work).collect(),
        }
    }
}
