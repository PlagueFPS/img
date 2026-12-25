#![forbid(unsafe_code)]

mod display;
mod upgrade;

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use display::PathDisplay;
use img_core::{
    CliErrorEnvelope, CoreError, FitMode, ImageProcessor, InspectResult, JobOutcome, JobResult,
    OptimizeConfig, OutputFormat, Position, RelocationStatus, ReportEnvelope, SizeMetrics,
    SkipReason, dedupe_sizes, execute, find_images, inspect_all, plan, summarize,
    system_default_concurrency,
};
use img_pipeline::PipelineProcessor;
use upgrade::{UpgradeOptions, UpgradeReport, UpgradeStatus};

#[derive(Debug, Parser)]
#[command(
    name = "img",
    version,
    about = "Resize and convert images safely. Use `img optimize --help` for controls and `--dry-run` to preview without writes."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Resize and convert image files or directories.
    Optimize(OptimizeArgs),
    /// Inspect image metadata and format properties.
    Inspect(InspectArgs),
    /// Generate shell completion scripts.
    Completions(CompletionsArgs),
    /// Download and install the latest release binary.
    Upgrade(UpgradeArgs),
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FormatArg {
    Webp,
    Avif,
    Jpeg,
    Png,
    Gif,
    Tiff,
}

impl From<FormatArg> for OutputFormat {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Webp => Self::Webp,
            FormatArg::Avif => Self::Avif,
            FormatArg::Jpeg => Self::Jpeg,
            FormatArg::Png => Self::Png,
            FormatArg::Gif => Self::Gif,
            FormatArg::Tiff => Self::Tiff,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FitArg {
    Inside,
    Contain,
    Cover,
    Fill,
    Outside,
}

impl From<FitArg> for FitMode {
    fn from(value: FitArg) -> Self {
        match value {
            FitArg::Inside => Self::Inside,
            FitArg::Contain => Self::Contain,
            FitArg::Cover => Self::Cover,
            FitArg::Fill => Self::Fill,
            FitArg::Outside => Self::Outside,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PositionArg {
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

impl From<PositionArg> for Position {
    fn from(value: PositionArg) -> Self {
        match value {
            PositionArg::Centre => Self::Centre,
            PositionArg::North => Self::North,
            PositionArg::South => Self::South,
            PositionArg::East => Self::East,
            PositionArg::West => Self::West,
            PositionArg::Northeast => Self::Northeast,
            PositionArg::Northwest => Self::Northwest,
            PositionArg::Southeast => Self::Southeast,
            PositionArg::Southwest => Self::Southwest,
            PositionArg::Entropy => Self::Entropy,
            PositionArg::Attention => Self::Attention,
        }
    }
}

#[derive(Debug, Args)]
struct OptimizeArgs {
    /// Input image files or directories. Defaults to the current directory if none are given.
    #[arg(value_name = "INPUTS")]
    inputs: Vec<PathBuf>,

    /// Source image file or directory (repeatable; alias for positional INPUTS).
    #[arg(short = 's', long = "source", value_name = "PATH")]
    sources: Vec<PathBuf>,

    /// Output directory (created automatically if missing).
    #[arg(
        short = 'o',
        long = "output",
        value_name = "DIR",
        required_unless_present = "json_schema"
    )]
    output: Option<PathBuf>,

    /// Archive original files in this directory after all outputs succeed, then remove sources.
    #[arg(long = "move", value_name = "DIR")]
    move_dir: Option<PathBuf>,

    /// Output format. Defaults to the format of each input (PNG for SVG inputs).
    #[arg(short = 'f', long = "format", value_enum)]
    format: Option<FormatArg>,

    /// WebP/AVIF/JPEG/TIFF quality, 1 to 100.
    #[arg(
        short = 'q',
        long = "quality",
        default_value_t = 80,
        value_parser = clap::value_parser!(u8).range(1..=100)
    )]
    quality: u8,

    /// WebP/AVIF encoder effort, 0 to 6.
    #[arg(
        short = 'e',
        long = "effort",
        default_value_t = 4,
        value_parser = clap::value_parser!(u8).range(0..=6)
    )]
    effort: u8,

    /// PNG lossless compression level, 0 to 9.
    #[arg(
        long = "compression",
        default_value_t = 9,
        value_parser = clap::value_parser!(u8).range(0..=9)
    )]
    compression: u8,

    /// Target width in pixels (0 leaves width unconstrained).
    #[arg(short = 'w', long = "width", default_value_t = 0)]
    width: u32,

    /// Target height in pixels (0 leaves height unconstrained).
    #[arg(long = "height", default_value_t = 0)]
    height: u32,

    /// Additional widths in pixels, comma-separated (e.g. 384,868,1200).
    #[arg(long = "sizes", value_name = "WIDTHS", allow_hyphen_values = true)]
    sizes: Option<String>,

    /// Resize fit mode.
    #[arg(long = "fit", value_enum, default_value_t = FitArg::Inside)]
    fit: FitArg,

    /// Crop anchor for cover or padding alignment for contain.
    #[arg(long = "position", value_enum, default_value_t = PositionArg::Centre)]
    position: PositionArg,

    /// Background color for contain padding or --flatten.
    #[arg(long = "background", default_value = "#ffffff")]
    background: String,

    /// Remove alpha transparency using --background.
    #[arg(long = "flatten")]
    flatten: bool,

    /// Allow enlarging images smaller than target dimensions.
    #[arg(long = "upscale")]
    upscale: bool,

    /// Lossless WebP/AVIF/TIFF encoding. Rejected by JPEG and GIF.
    #[arg(long = "lossless")]
    lossless: bool,

    /// Keep source metadata instead of stripping it.
    #[arg(long = "metadata")]
    metadata: bool,

    /// Process subdirectories recursively.
    #[arg(long = "recursive")]
    recursive: bool,

    /// Exclude a source-relative path prefix (repeatable).
    #[arg(long = "exclude", value_name = "PREFIX")]
    exclude: Vec<String>,

    /// Maximum concurrent file workflows (minimum 1).
    #[arg(long = "concurrency", value_name = "N")]
    concurrency: Option<usize>,

    /// Replace existing output files instead of skipping them.
    #[arg(long = "overwrite")]
    overwrite: bool,

    /// Preview planned destinations without writing files.
    #[arg(long = "dry-run")]
    dry_run: bool,

    /// Skip writing outputs that are not smaller than the source file.
    #[arg(long = "only-smaller")]
    only_smaller: bool,

    /// Enable palette quantization where supported.
    #[arg(long = "palette")]
    palette: bool,

    /// Enable progressive encoding where supported.
    #[arg(long = "progressive")]
    progressive: bool,

    /// Rasterization density (DPI) for vector inputs such as SVG.
    #[arg(long = "density", default_value_t = 72.0)]
    density: f32,

    /// Deprecated no-op kept for backward compatibility; missing output dirs are auto-created.
    #[arg(short = 'y', long = "yes")]
    yes: bool,

    /// Print absolute paths instead of paths relative to the current directory. JSON paths are always absolute.
    #[arg(long = "verbose")]
    verbose: bool,

    /// Emit per-file JSON array on stdout.
    #[arg(long = "json")]
    json: bool,

    /// Emit a JSON object with results and summary on stdout. Overrides --json.
    #[arg(long = "summary-json")]
    summary_json: bool,

    /// Print the JSON Schema for --summary-json output and exit.
    #[arg(long = "json-schema")]
    json_schema: bool,
}

#[derive(Debug, Args)]
struct InspectArgs {
    /// Input image files or directories to inspect.
    #[arg(value_name = "INPUTS")]
    inputs: Vec<PathBuf>,

    /// Inspect subdirectories of input directories recursively.
    #[arg(long = "recursive")]
    recursive: bool,

    /// Emit JSON output on stdout.
    #[arg(long = "json")]
    json: bool,

    /// Print the JSON Schema for inspect output and exit.
    #[arg(long = "json-schema")]
    json_schema: bool,
}

#[derive(Debug, Args)]
struct CompletionsArgs {
    /// Target shell.
    #[arg(value_enum)]
    shell: Shell,
}

#[derive(Debug, Args)]
struct UpgradeArgs {
    /// Install a specific release version (e.g. 0.4.0 or v0.4.0) instead of latest.
    #[arg(long = "version", value_name = "VERSION")]
    version: Option<String>,

    /// Check if an update is available without downloading or replacing the binary.
    #[arg(long = "check")]
    check: bool,

    /// Reinstall even if already on the target version.
    #[arg(long = "force")]
    force: bool,

    /// Emit JSON output on stdout.
    #[arg(long = "json")]
    json: bool,

    /// Print the JSON Schema for upgrade output and exit.
    #[arg(long = "json-schema")]
    json_schema: bool,
}

fn parse_sizes(raw: Option<&str>) -> Result<Vec<u32>, CoreError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut parsed = Vec::new();
    for part in raw.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidConfig(format!(
                "Invalid --sizes value: {raw}. Expected comma-separated positive integers."
            )));
        }
        let width = trimmed.parse::<u32>().map_err(|_| {
            CoreError::InvalidConfig(format!(
                "Invalid --sizes width '{trimmed}'. Expected positive integers."
            ))
        })?;
        if width == 0 {
            return Err(CoreError::InvalidConfig(
                "All --sizes widths must be positive integers.".to_owned(),
            ));
        }
        parsed.push(width);
    }
    Ok(dedupe_sizes(parsed))
}

fn emit_error(message: &str, json_mode: bool) -> ExitCode {
    if json_mode {
        let envelope = CliErrorEnvelope {
            error: message.to_owned(),
        };
        if let Ok(serialized) = serde_json::to_string(&envelope) {
            println!("{serialized}");
        } else {
            eprintln!("{message}");
        }
    } else {
        eprintln!("{message}");
    }
    ExitCode::FAILURE
}

fn format_metrics(metrics: &SizeMetrics) -> String {
    format!(
        "{} input bytes -> {} output bytes, {} saved bytes ({:.2}% reduction)",
        metrics.input_bytes, metrics.output_bytes, metrics.saved_bytes, metrics.reduction_percent
    )
}

fn print_human_result(result: &JobResult, paths: &PathDisplay) {
    // Error messages name these files by absolute path.
    let shorten = |error: &str| {
        [
            Some(&result.source),
            Some(&result.output),
            result.archive.as_ref(),
        ]
        .into_iter()
        .flatten()
        .fold(error.to_owned(), |text, path| {
            text.replace(&path.display().to_string(), &paths.show(path))
        })
    };

    let status = match &result.outcome {
        JobOutcome::Optimized { .. } => "optimized",
        JobOutcome::Skipped { .. } => "skipped",
        JobOutcome::Planned => "planned",
        JobOutcome::Failed { .. } => "failed",
    };

    let outcome_suffix = match &result.outcome {
        JobOutcome::Optimized { metrics, .. } => format!(" ({})", format_metrics(metrics)),
        JobOutcome::Skipped {
            reason: SkipReason::OutputExists,
        } => " (output exists; use --overwrite to replace it)".to_owned(),
        JobOutcome::Skipped {
            reason: SkipReason::NotSmaller,
        } => " (output would not be smaller than the source)".to_owned(),
        _ => String::new(),
    };

    let notice_suffix = result
        .notice
        .as_ref()
        .map_or_else(String::new, |notice| format!(" ({notice})"));

    let archive_suffix = match (&result.archive, &result.relocation) {
        (None, _) => String::new(),
        (Some(archive), None) => format!(" (archive not moved: {})", paths.show(archive)),
        (Some(archive), Some(RelocationStatus::Moved { .. })) => {
            format!(" (archive moved: {})", paths.show(archive))
        }
        (Some(archive), Some(RelocationStatus::Failed { error, .. })) => {
            format!(
                " (archive failed: {}, {})",
                paths.show(archive),
                shorten(error)
            )
        }
    };

    let error_suffix = match &result.outcome {
        JobOutcome::Failed { error } => format!(" ({})", shorten(error)),
        _ => String::new(),
    };

    println!(
        "{status}: {} -> {}{outcome_suffix}{notice_suffix}{archive_suffix}{error_suffix}",
        paths.show(&result.source),
        paths.show(&result.output)
    );
}

fn run_optimize(args: OptimizeArgs, processor: &(dyn ImageProcessor + Sync)) -> ExitCode {
    if args.json_schema {
        let schema = schemars::schema_for!(ReportEnvelope);
        match serde_json::to_string_pretty(&schema) {
            Ok(json) => {
                println!("{json}");
                return ExitCode::SUCCESS;
            }
            Err(err) => return emit_error(&err.to_string(), false),
        }
    }

    let json_mode = args.json || args.summary_json;
    let sizes = match parse_sizes(args.sizes.as_deref()) {
        Ok(sizes) => sizes,
        Err(err) => return emit_error(&err.to_string(), json_mode),
    };

    let mut inputs = args.sources;
    inputs.extend(args.inputs);
    if inputs.is_empty() {
        inputs.push(PathBuf::from("."));
    }

    let Some(output) = args.output else {
        return emit_error("Missing required --output directory.", json_mode);
    };

    let _ = args.yes;

    let config = OptimizeConfig {
        inputs,
        output,
        move_dir: args.move_dir,
        format: args.format.map(Into::into),
        quality: args.quality,
        effort: args.effort,
        compression: args.compression,
        width: args.width,
        height: args.height,
        sizes,
        fit: args.fit.into(),
        position: args.position.into(),
        background: args.background,
        flatten: args.flatten,
        upscale: args.upscale,
        lossless: args.lossless,
        metadata: args.metadata,
        recursive: args.recursive,
        exclude: args.exclude,
        concurrency: args.concurrency.unwrap_or_else(system_default_concurrency),
        overwrite: args.overwrite,
        dry_run: args.dry_run,
        only_smaller: args.only_smaller,
        palette: args.palette,
        progressive: args.progressive,
        density: args.density,
    };

    if let Err(err) = processor.validate_encoder(&config) {
        return emit_error(&err.to_string(), json_mode);
    }

    let jobs = match plan(&config) {
        Ok(jobs) => jobs,
        Err(err) => return emit_error(&err.to_string(), json_mode),
    };

    let results = execute(&config, jobs, processor);
    let summary = summarize(&results);
    let any_failure = results.iter().any(JobResult::has_failure);

    if args.summary_json {
        let envelope = ReportEnvelope { results, summary };
        match serde_json::to_string(&envelope) {
            Ok(json) => println!("{json}"),
            Err(err) => return emit_error(&err.to_string(), true),
        }
    } else if args.json {
        match serde_json::to_string(&results) {
            Ok(json) => println!("{json}"),
            Err(err) => return emit_error(&err.to_string(), true),
        }
    } else {
        let paths = PathDisplay::new(args.verbose);
        for result in &results {
            print_human_result(result, &paths);
        }
        println!(
            "Summary: {} optimized, {} skipped, {} planned, {} failed; {}. Completed writes only; each source counted once.",
            summary.optimized,
            summary.skipped,
            summary.planned,
            summary.failed,
            format_metrics(&summary.metrics)
        );
        if any_failure {
            eprintln!("One or more images failed. See the report for details.");
        }
    }

    if any_failure {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// Replaces each directory with the images inside it, keeping the order of the inputs.
fn expand_inspect_inputs(inputs: &[PathBuf], recursive: bool) -> Result<Vec<PathBuf>, CoreError> {
    let mut files = Vec::with_capacity(inputs.len());
    for path in inputs {
        if !path.is_dir() {
            files.push(path.clone());
            continue;
        }
        let images = find_images(path, recursive, &[])?;
        if images.is_empty() {
            let hint = if recursive {
                ""
            } else {
                " Use --recursive to include subdirectories."
            };
            eprintln!("No supported images in {}.{hint}", path.display());
        }
        files.extend(images);
    }
    Ok(files)
}

fn run_inspect(args: &InspectArgs, processor: &dyn ImageProcessor) -> ExitCode {
    if args.json_schema {
        let schema = schemars::schema_for!(InspectResult);
        match serde_json::to_string_pretty(&schema) {
            Ok(json) => {
                println!("{json}");
                return ExitCode::SUCCESS;
            }
            Err(err) => return emit_error(&err.to_string(), false),
        }
    }

    if args.inputs.is_empty() {
        return emit_error("No input files provided for inspect.", args.json);
    }

    let inputs = match expand_inspect_inputs(&args.inputs, args.recursive) {
        Ok(inputs) => inputs,
        Err(err) => return emit_error(&err.to_string(), args.json),
    };

    let inspected = match inspect_all(&inputs, system_default_concurrency(), processor) {
        Ok(inspected) => inspected,
        Err(err) => return emit_error(&err.to_string(), args.json),
    };

    if args.json {
        match serde_json::to_string(&inspected) {
            Ok(json) => println!("{json}"),
            Err(err) => return emit_error(&err.to_string(), true),
        }
    } else {
        for item in &inspected {
            println!(
                "{}: {} {}x{} ({} bytes, alpha={}, animated={}, frames={})",
                item.path.display(),
                item.format,
                item.width,
                item.height,
                item.bytes,
                item.has_alpha,
                item.animated,
                item.frame_count
            );
        }
    }

    ExitCode::SUCCESS
}

fn run_completions(args: &CompletionsArgs) -> ExitCode {
    let mut cmd = Cli::command();
    let name = cmd.get_name().to_owned();
    clap_complete::generate(args.shell, &mut cmd, name, &mut io::stdout());
    ExitCode::SUCCESS
}

fn run_upgrade_command(args: &UpgradeArgs) -> ExitCode {
    if args.json_schema {
        let schema = schemars::schema_for!(UpgradeReport);
        match serde_json::to_string_pretty(&schema) {
            Ok(json) => {
                println!("{json}");
                return ExitCode::SUCCESS;
            }
            Err(err) => return emit_error(&err.to_string(), false),
        }
    }

    let options = UpgradeOptions {
        requested_version: args.version.clone(),
        check_only: args.check,
        force: args.force,
    };

    let report = match upgrade::run_upgrade(&options) {
        Ok(report) => report,
        Err(err) => return emit_error(&err.to_string(), args.json),
    };

    if args.json {
        match serde_json::to_string(&report) {
            Ok(json) => println!("{json}"),
            Err(err) => return emit_error(&err.to_string(), true),
        }
    } else {
        match report.status {
            UpgradeStatus::UpToDate => {
                println!("Already up to date (img {}).", report.current_version);
            }
            UpgradeStatus::UpdateAvailable => {
                println!(
                    "Update available: {} -> {} (target: {}). Run `img upgrade` to install.",
                    report.current_version, report.target_version, report.target
                );
            }
            UpgradeStatus::Upgraded => {
                println!(
                    "Upgraded img {} -> {} ({})",
                    report.current_version,
                    report.target_version,
                    report.binary_path.display()
                );
            }
        }
    }

    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        Commands::Optimize(args) => {
            let processor = PipelineProcessor::new();
            run_optimize(args, &processor)
        }
        Commands::Inspect(args) => {
            let processor = PipelineProcessor::new();
            run_inspect(&args, &processor)
        }
        Commands::Completions(args) => run_completions(&args),
        Commands::Upgrade(args) => run_upgrade_command(&args),
    }
}
