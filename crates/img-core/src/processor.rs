use std::path::Path;

use crate::error::{CoreError, JobError};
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
