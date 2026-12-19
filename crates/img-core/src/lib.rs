#![forbid(unsafe_code)]

pub mod error;
pub mod executor;
pub mod planner;
pub mod processor;
pub mod types;

pub use error::{CoreError, JobError};
pub use executor::{execute, summarize};
pub use planner::{is_supported_extension, plan};
pub use processor::{ImageProcessor, NoopProcessor};
pub use types::{
    CliErrorEnvelope, FitMode, InputInfo, InspectResult, Job, JobOutcome, JobResult,
    OptimizationSummary, OptimizeConfig, OutputFormat, Position, RelocationStatus, ReportEnvelope,
    ResizeSpec, SizeMetrics, dedupe_sizes, default_concurrency, system_default_concurrency,
};
