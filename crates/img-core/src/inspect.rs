use std::path::PathBuf;

use rayon::prelude::*;

use crate::error::CoreError;
use crate::processor::ImageProcessor;
use crate::types::InspectResult;

/// Inspects `paths` on up to `concurrency` threads.
///
/// The results are in the order of `paths`. If any fail, the error is that of the first one.
pub fn inspect_all(
    paths: &[PathBuf],
    concurrency: usize,
    processor: &dyn ImageProcessor,
) -> Result<Vec<InspectResult>, CoreError> {
    let threads = concurrency.min(paths.len());
    if threads > 1
        && let Ok(pool) = rayon::ThreadPoolBuilder::new().num_threads(threads).build()
    {
        let results: Vec<_> = pool.install(|| {
            paths
                .par_iter()
                .map(|path| processor.inspect(path))
                .collect()
        });
        return results.into_iter().collect();
    }
    paths.iter().map(|path| processor.inspect(path)).collect()
}
