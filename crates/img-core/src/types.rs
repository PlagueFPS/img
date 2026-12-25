use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::error::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Webp,
    Avif,
    Jpeg,
    Png,
    Gif,
    Tiff,
}

impl OutputFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Gif => "gif",
            Self::Tiff => "tiff",
        }
    }

    pub const fn supports_lossless(self) -> bool {
        !matches!(self, Self::Jpeg | Self::Gif)
    }

    pub(crate) fn check_lossless(self) -> Result<(), CoreError> {
        if self.supports_lossless() {
            return Ok(());
        }
        Err(CoreError::InvalidConfig(format!(
            "{} does not support lossless encoding of arbitrary source pixels. Use --format png, webp, avif, or tiff.",
            self.as_str().to_uppercase()
        )))
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for OutputFormat {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "webp" => Ok(Self::Webp),
            "avif" => Ok(Self::Avif),
            "jpeg" => Ok(Self::Jpeg),
            "png" => Ok(Self::Png),
            "gif" => Ok(Self::Gif),
            "tiff" => Ok(Self::Tiff),
            _ => Err(CoreError::InvalidConfig(format!(
                "Unsupported output format: {s}. Expected one of: webp, avif, jpeg, png, gif, tiff."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum FitMode {
    #[default]
    Inside,
    Contain,
    Cover,
    Fill,
    Outside,
}

impl FitMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inside => "inside",
            Self::Contain => "contain",
            Self::Cover => "cover",
            Self::Fill => "fill",
            Self::Outside => "outside",
        }
    }
}

impl fmt::Display for FitMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for FitMode {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "inside" => Ok(Self::Inside),
            "contain" => Ok(Self::Contain),
            "cover" => Ok(Self::Cover),
            "fill" => Ok(Self::Fill),
            "outside" => Ok(Self::Outside),
            _ => Err(CoreError::InvalidConfig(format!(
                "Unsupported fit mode: {s}. Expected one of: inside, contain, cover, fill, outside."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    #[default]
    Centre,
    North,
    South,
    East,
    West,
    Northeast,
    Northwest,
    Southeast,
    Southwest,
    Entropy,
    Attention,
}

impl Position {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Centre => "centre",
            Self::North => "north",
            Self::South => "south",
            Self::East => "east",
            Self::West => "west",
            Self::Northeast => "northeast",
            Self::Northwest => "northwest",
            Self::Southeast => "southeast",
            Self::Southwest => "southwest",
            Self::Entropy => "entropy",
            Self::Attention => "attention",
        }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Position {
    type Err = CoreError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "centre" => Ok(Self::Centre),
            "north" => Ok(Self::North),
            "south" => Ok(Self::South),
            "east" => Ok(Self::East),
            "west" => Ok(Self::West),
            "northeast" => Ok(Self::Northeast),
            "northwest" => Ok(Self::Northwest),
            "southeast" => Ok(Self::Southeast),
            "southwest" => Ok(Self::Southwest),
            "entropy" => Ok(Self::Entropy),
            "attention" => Ok(Self::Attention),
            _ => Err(CoreError::InvalidConfig(format!(
                "Unsupported position: {s}."
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ResizeSpec {
    Configured,
    Width { width: u32 },
}

pub fn default_concurrency(available_cpus: usize) -> usize {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let scaled = ((available_cpus as f64) * 0.75).floor() as usize;
    scaled.max(1)
}

pub fn system_default_concurrency() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    default_concurrency(cpus)
}

pub fn dedupe_sizes(sizes: impl IntoIterator<Item = u32>) -> Vec<u32> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for width in sizes {
        if seen.insert(width) {
            out.push(width);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct OptimizeConfig {
    pub inputs: Vec<PathBuf>,
    pub output: PathBuf,
    pub move_dir: Option<PathBuf>,
    /// `None` keeps the format of each input.
    pub format: Option<OutputFormat>,
    pub quality: u8,
    pub effort: u8,
    pub compression: u8,
    pub width: u32,
    pub height: u32,
    pub sizes: Vec<u32>,
    pub fit: FitMode,
    pub position: Position,
    pub background: String,
    pub flatten: bool,
    pub upscale: bool,
    pub lossless: bool,
    pub metadata: bool,
    pub recursive: bool,
    pub exclude: Vec<String>,
    pub concurrency: usize,
    pub overwrite: bool,
    pub dry_run: bool,
    pub only_smaller: bool,
    pub palette: bool,
    pub progressive: bool,
    pub density: f32,
}

impl OptimizeConfig {
    pub fn new(inputs: Vec<PathBuf>, output: PathBuf) -> Self {
        let inputs = if inputs.is_empty() {
            vec![PathBuf::from(".")]
        } else {
            inputs
        };
        Self {
            inputs,
            output,
            move_dir: None,
            format: None,
            quality: 80,
            effort: 4,
            compression: 9,
            width: 0,
            height: 0,
            sizes: Vec::new(),
            fit: FitMode::Inside,
            position: Position::Centre,
            background: "#ffffff".to_owned(),
            flatten: false,
            upscale: false,
            lossless: false,
            metadata: false,
            recursive: false,
            exclude: Vec::new(),
            concurrency: system_default_concurrency(),
            overwrite: false,
            dry_run: false,
            only_smaller: false,
            palette: false,
            progressive: false,
            density: 72.0,
        }
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        if !(1..=100).contains(&self.quality) {
            return Err(CoreError::InvalidConfig(format!(
                "Quality must be between 1 and 100, got {}.",
                self.quality
            )));
        }
        if self.effort > 6 {
            return Err(CoreError::InvalidConfig(format!(
                "Effort must be between 0 and 6, got {}.",
                self.effort
            )));
        }
        if self.compression > 9 {
            return Err(CoreError::InvalidConfig(format!(
                "Compression must be between 0 and 9, got {}.",
                self.compression
            )));
        }
        if self.concurrency < 1 {
            return Err(CoreError::InvalidConfig(
                "Concurrency must be at least 1.".to_owned(),
            ));
        }
        if !self.density.is_finite() || self.density <= 0.0 {
            return Err(CoreError::InvalidConfig(format!(
                "Density must be a positive finite number, got {}.",
                self.density
            )));
        }
        if self.sizes.contains(&0) {
            return Err(CoreError::InvalidConfig(
                "All --sizes widths must be positive integers.".to_owned(),
            ));
        }
        if self.lossless
            && let Some(format) = self.format
        {
            format.check_lossless()?;
        }
        Ok(())
    }

    pub fn normalized_inputs(&self) -> Vec<PathBuf> {
        if self.inputs.is_empty() {
            vec![PathBuf::from(".")]
        } else {
            self.inputs.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub source: PathBuf,
    pub output: PathBuf,
    pub archive: Option<PathBuf>,
    pub format: OutputFormat,
    pub resize: ResizeSpec,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputInfo {
    pub width: u32,
    pub height: u32,
    pub animated: bool,
    pub frame_delays_ms: Vec<u32>,
    pub loop_count: u32,
    /// Something the user should know about the output, such as a requested size not reached.
    pub notice: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum RelocationStatus {
    Moved { destination: PathBuf },
    Failed { destination: PathBuf, error: String },
}

impl RelocationStatus {
    pub const fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SizeMetrics {
    pub input_bytes: u64,
    pub output_bytes: u64,
    pub saved_bytes: i64,
    pub reduction_percent: f64,
}

impl SizeMetrics {
    pub fn new(input_bytes: u64, output_bytes: u64) -> Self {
        let diff = i128::from(input_bytes) - i128::from(output_bytes);
        let saved_bytes = i64::try_from(diff).unwrap_or(if diff < 0 { i64::MIN } else { i64::MAX });
        #[allow(clippy::cast_precision_loss)]
        let reduction_percent = if input_bytes == 0 {
            0.0
        } else {
            (diff as f64 / input_bytes as f64) * 100.0
        };
        Self {
            input_bytes,
            output_bytes,
            saved_bytes,
            reduction_percent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    /// The output file already exists and `--overwrite` is not set.
    OutputExists,
    /// The encoded output is not smaller than the source and `--only-smaller` is set.
    NotSmaller,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum JobOutcome {
    Optimized {
        bytes: u64,
        #[serde(flatten)]
        metrics: SizeMetrics,
    },
    Skipped {
        reason: SkipReason,
    },
    Planned,
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct JobResult {
    pub source: PathBuf,
    pub output: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<PathBuf>,
    pub resize: ResizeSpec,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relocation: Option<RelocationStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[serde(flatten)]
    pub outcome: JobOutcome,
}

impl JobResult {
    pub const fn has_failure(&self) -> bool {
        matches!(self.outcome, JobOutcome::Failed { .. })
            || matches!(self.relocation, Some(RelocationStatus::Failed { .. }))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OptimizationSummary {
    pub optimized: usize,
    pub skipped: usize,
    pub planned: usize,
    pub failed: usize,
    /// Totals for completed writes. Each source counts once, however many outputs it has.
    #[serde(flatten)]
    pub metrics: SizeMetrics,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReportEnvelope {
    pub results: Vec<JobResult>,
    pub summary: OptimizationSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CliErrorEnvelope {
    pub error: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InspectResult {
    pub path: PathBuf,
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
    pub has_alpha: bool,
    pub orientation: u16,
    pub animated: bool,
    pub frame_count: u32,
    pub has_exif: bool,
    pub has_icc: bool,
    pub has_xmp: bool,
}
