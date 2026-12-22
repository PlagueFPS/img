#![forbid(unsafe_code)]

pub mod error;
pub mod executor;
mod inspect;
mod parallel;
pub mod planner;
pub mod processor;
pub mod types;

pub use error::{CoreError, JobError};
pub use executor::{execute, summarize};
pub use inspect::inspect_all;
pub use parallel::Parallelism;
pub use planner::{find_images, is_supported_extension, plan};
pub use processor::{ImageProcessor, NoopProcessor};
pub use types::{
    CliErrorEnvelope, FitMode, InputInfo, InspectResult, Job, JobOutcome, JobResult,
    OptimizationSummary, OptimizeConfig, OutputFormat, Position, RelocationStatus, ReportEnvelope,
    ResizeSpec, SizeMetrics, SkipReason, dedupe_sizes, default_concurrency,
    system_default_concurrency,
};
