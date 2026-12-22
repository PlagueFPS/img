use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("{0}")]
    InvalidConfig(String),

    #[error("{0}")]
    Planning(String),

    #[error("not implemented: {0}")]
    NotImplemented(String),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to initialize worker pool: {0}")]
    ThreadPool(String),
}

impl CoreError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

#[derive(Debug, Clone, Error)]
pub enum JobError {
    #[error("{0}")]
    OversizedVariant(String),

    #[error("{0}")]
    Failed(String),
}
