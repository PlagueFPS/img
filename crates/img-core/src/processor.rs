use std::path::Path;

use crate::error::{CoreError, JobError};
use crate::parallel::Parallelism;
use crate::types::{InputInfo, InspectResult, Job, OptimizeConfig};

pub trait ImageProcessor: Send + Sync {
    fn validate_encoder(&self, config: &OptimizeConfig) -> Result<(), CoreError>;
    fn validate_input(&self, job: &Job, config: &OptimizeConfig) -> Result<InputInfo, JobError>;
    fn encode(
        &self,
        job: &Job,
        config: &OptimizeConfig,
        input: &InputInfo,
    ) -> Result<Vec<u8>, JobError>;

    /// Encodes `jobs`, which all have the same source, and passes each result to `done` with the
    /// position of its job as soon as it is there. Implement this to read the source only once.
    fn encode_all(
        &self,
        jobs: &[(&Job, &InputInfo)],
        config: &OptimizeConfig,
        parallelism: Parallelism,
        done: &(dyn Fn(usize, Result<Vec<u8>, JobError>) + Sync),
    ) {
        let _ = parallelism;
        for (index, (job, input)) in jobs.iter().enumerate() {
            done(index, self.encode(job, config, input));
        }
    }

    fn inspect(&self, path: &Path) -> Result<InspectResult, CoreError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoopProcessor;

impl ImageProcessor for NoopProcessor {
    fn validate_encoder(&self, config: &OptimizeConfig) -> Result<(), CoreError> {
        config.validate()
    }

    fn validate_input(&self, _job: &Job, _config: &OptimizeConfig) -> Result<InputInfo, JobError> {
        Ok(InputInfo::default())
    }

    fn encode(
        &self,
        _job: &Job,
        _config: &OptimizeConfig,
        _input: &InputInfo,
    ) -> Result<Vec<u8>, JobError> {
        Err(JobError::Failed(
            CoreError::NotImplemented("image encoding is not yet implemented".to_owned())
                .to_string(),
        ))
    }

    fn inspect(&self, _path: &Path) -> Result<InspectResult, CoreError> {
        Err(CoreError::NotImplemented(
            "image inspection is not yet implemented".to_owned(),
        ))
    }
}
