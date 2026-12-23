use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;
use tempfile::NamedTempFile;

use crate::error::JobError;
use crate::parallel::Parallelism;
use crate::planner::canonical_path;
use crate::processor::ImageProcessor;
use crate::types::{
    InputInfo, Job, JobOutcome, JobResult, OptimizationSummary, OptimizeConfig, RelocationStatus,
    ResizeSpec, SizeMetrics, SkipReason,
};

struct InternalOutcome {
    result: JobResult,
    is_oversized_variant: bool,
}

pub fn execute(
    config: &OptimizeConfig,
    jobs: Vec<Job>,
    processor: &(dyn ImageProcessor + Sync),
) -> Vec<JobResult> {
    if jobs.is_empty() {
        return Vec::new();
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(config.concurrency.max(1))
        .build();

    let Ok(pool) = pool else {
        return jobs
            .into_iter()
            .map(|job| JobResult {
                source: job.source,
                output: job.output,
                archive: job.archive,
                resize: job.resize,
                relocation: None,
                notice: None,
                outcome: JobOutcome::Failed {
                    error: "failed to initialize worker pool".to_owned(),
                },
            })
            .collect();
    };

    let groups = group_by_source(jobs);
    // Only a hint: whether an output exists is checked again when its job runs.
    let to_encode = groups
        .iter()
        .filter(|(_, jobs)| config.overwrite || jobs.iter().any(|job| !job.output.exists()))
        .count();
    let has_spare_threads = to_encode < pool.current_num_threads();
    let waiting = AtomicUsize::new(groups.len());
    let mut numbered: Vec<(usize, InternalOutcome)> = pool.install(|| {
        groups
            .into_par_iter()
            .flat_map_iter(|(positions, jobs)| {
                // A thread that waits for others may start another image, so images only get
                // several threads when that cannot pile up more of them than there are threads.
                let is_last = waiting.fetch_sub(1, Ordering::Relaxed) == 1;
                let parallelism = if has_spare_threads || is_last {
                    Parallelism::WithinImage
                } else {
                    Parallelism::AcrossImages
                };
                positions
                    .into_iter()
                    .zip(run_source_jobs(config, jobs, processor, parallelism))
            })
            .collect()
    });
    numbered.sort_unstable_by_key(|&(position, _)| position);
    let mut outcomes: Vec<InternalOutcome> = numbered.into_iter().map(|(_, item)| item).collect();

    if !config.dry_run && config.move_dir.is_some() {
        let mut by_source: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
        for (idx, item) in outcomes.iter().enumerate() {
            by_source
                .entry(item.result.source.clone())
                .or_default()
                .push(idx);
        }

        let eligible: Vec<(PathBuf, PathBuf)> = by_source
            .iter()
            .filter_map(|(source, indices)| {
                let first = &outcomes[indices[0]].result;
                let archive = first.archive.as_ref()?;

                let primary_optimized = indices.iter().any(|&i| {
                    let r = &outcomes[i].result;
                    r.resize == ResizeSpec::Configured
                        && matches!(r.outcome, JobOutcome::Optimized { .. })
                });
                if !primary_optimized {
                    return None;
                }

                let all_ok_or_oversized = indices.iter().all(|&i| {
                    matches!(outcomes[i].result.outcome, JobOutcome::Optimized { .. })
                        || outcomes[i].is_oversized_variant
                });
                if !all_ok_or_oversized {
                    return None;
                }

                Some((source.clone(), archive.clone()))
            })
            .collect();

        let relocations: HashMap<PathBuf, RelocationStatus> = pool.install(|| {
            eligible
                .into_par_iter()
                .map(|(source, archive)| {
                    let status = relocate_source(&source, &archive);
                    (source, status)
                })
                .collect()
        });

        for item in &mut outcomes {
            if let Some(status) = relocations.get(&item.result.source) {
                item.result.relocation = Some(status.clone());
            }
        }
    }

    outcomes.into_iter().map(|item| item.result).collect()
}

fn into_outcome(job: Job, outcome: JobOutcome, is_oversized_variant: bool) -> InternalOutcome {
    InternalOutcome {
        result: JobResult {
            source: job.source,
            output: job.output,
            archive: job.archive,
            resize: job.resize,
            relocation: None,
            notice: None,
            outcome,
        },
        is_oversized_variant,
    }
}

fn with_notice(mut item: InternalOutcome, notice: Option<String>) -> InternalOutcome {
    item.result.notice = notice;
    item
}

/// Puts the jobs of each source together, with their positions in `jobs`.
fn group_by_source(jobs: Vec<Job>) -> Vec<(Vec<usize>, Vec<Job>)> {
    let mut groups: Vec<(Vec<usize>, Vec<Job>)> = Vec::new();
    let mut group_of: HashMap<PathBuf, usize> = HashMap::new();
    for (position, job) in jobs.into_iter().enumerate() {
        let group = *group_of.entry(job.source.clone()).or_insert_with(|| {
            groups.push((Vec::new(), Vec::new()));
            groups.len() - 1
        });
        groups[group].0.push(position);
        groups[group].1.push(job);
    }
    groups
}

/// A job that passed all checks before encoding.
struct ReadyJob {
    job: Job,
    input_info: InputInfo,
    parent: PathBuf,
    input_bytes: u64,
}

enum Prepared {
    Ready(ReadyJob),
    /// The job is over without having to encode anything.
    Ended(InternalOutcome),
}

/// Runs the jobs of one source, and returns their outcomes in the same order.
fn run_source_jobs(
    config: &OptimizeConfig,
    jobs: Vec<Job>,
    processor: &(dyn ImageProcessor + Sync),
    parallelism: Parallelism,
) -> Vec<InternalOutcome> {
    let prepared: Vec<Prepared> = jobs
        .into_iter()
        .map(|job| prepare_job(config, job, processor))
        .collect();

    let ready: Vec<&ReadyJob> = prepared
        .iter()
        .filter_map(|item| match item {
            Prepared::Ready(ready) => Some(ready),
            Prepared::Ended(_) => None,
        })
        .collect();
    let written: Vec<OnceLock<InternalOutcome>> = ready.iter().map(|_| OnceLock::new()).collect();
    if !ready.is_empty() {
        let inputs: Vec<(&Job, &InputInfo)> =
            ready.iter().map(|it| (&it.job, &it.input_info)).collect();
        processor.encode_all(&inputs, config, parallelism, &|index, encoded| {
            written[index].get_or_init(|| write_job(config, ready[index], encoded));
        });
    }

    let mut written = written.into_iter();
    prepared
        .into_iter()
        .map(|item| match item {
            Prepared::Ended(outcome) => outcome,
            Prepared::Ready(ready) => written
                .next()
                .and_then(OnceLock::into_inner)
                .unwrap_or_else(|| {
                    let error = "Encoding ended without a result.".to_owned();
                    into_outcome(ready.job, JobOutcome::Failed { error }, false)
                }),
        })
        .collect()
}

/// Does everything that comes before encoding.
fn prepare_job(
    config: &OptimizeConfig,
    job: Job,
    processor: &(dyn ImageProcessor + Sync),
) -> Prepared {
    if !config.overwrite && job.output.exists() {
        let reason = SkipReason::OutputExists;
        return Prepared::Ended(into_outcome(job, JobOutcome::Skipped { reason }, false));
    }

    let input_info = match processor.validate_input(&job, config) {
        Ok(info) => info,
        Err(JobError::OversizedVariant(msg)) => {
            return Prepared::Ended(into_outcome(job, JobOutcome::Failed { error: msg }, true));
        }
        Err(JobError::Failed(msg)) => {
            return Prepared::Ended(into_outcome(job, JobOutcome::Failed { error: msg }, false));
        }
    };

    if config.dry_run {
        return Prepared::Ended(with_notice(
            into_outcome(job, JobOutcome::Planned, false),
            input_info.notice,
        ));
    }

    let Some(parent) = job.output.parent().map(Path::to_path_buf) else {
        let error = format!("Output path has no parent: {}", job.output.display());
        return Prepared::Ended(into_outcome(job, JobOutcome::Failed { error }, false));
    };

    match canonical_path(&parent) {
        Ok(real_parent) if real_parent == parent => {}
        Ok(_) => {
            let error = format!(
                "Output parent contains a symbolic link: {}",
                parent.display()
            );
            return Prepared::Ended(into_outcome(job, JobOutcome::Failed { error }, false));
        }
        Err(err) => {
            let error = err.to_string();
            return Prepared::Ended(into_outcome(job, JobOutcome::Failed { error }, false));
        }
    }

    let input_bytes = match fs::metadata(&job.source) {
        Ok(meta) => meta.len(),
        Err(err) => {
            let error = format!("Failed to stat source {}: {err}", job.source.display());
            return Prepared::Ended(into_outcome(job, JobOutcome::Failed { error }, false));
        }
    };

    Prepared::Ready(ReadyJob {
        job,
        input_info,
        parent,
        input_bytes,
    })
}

/// Writes the encoded bytes to the output of the job.
fn write_job(
    config: &OptimizeConfig,
    ready: &ReadyJob,
    encoded: Result<Vec<u8>, JobError>,
) -> InternalOutcome {
    let ReadyJob {
        job,
        input_info,
        parent,
        input_bytes,
    } = ready;
    let (job, input_bytes) = (job.clone(), *input_bytes);

    let output_bytes = match encoded {
        Ok(bytes) => bytes,
        Err(JobError::OversizedVariant(msg)) => {
            return into_outcome(job, JobOutcome::Failed { error: msg }, true);
        }
        Err(JobError::Failed(msg)) => {
            return into_outcome(job, JobOutcome::Failed { error: msg }, false);
        }
    };

    let out_len = output_bytes.len() as u64;
    if config.only_smaller && out_len >= input_bytes {
        let reason = SkipReason::NotSmaller;
        return into_outcome(job, JobOutcome::Skipped { reason }, false);
    }

    match canonical_path(parent) {
        Ok(real_parent) if real_parent == *parent => {}
        Ok(_) => {
            let error = format!(
                "Output parent contains a symbolic link: {}",
                parent.display()
            );
            return into_outcome(job, JobOutcome::Failed { error }, false);
        }
        Err(err) => {
            return into_outcome(
                job,
                JobOutcome::Failed {
                    error: err.to_string(),
                },
                false,
            );
        }
    }

    if let Err(err) = fs::create_dir_all(parent) {
        let error = format!(
            "Failed to create output directory {}: {err}",
            parent.display()
        );
        return into_outcome(job, JobOutcome::Failed { error }, false);
    }

    if let Err(err) = write_atomic(parent, &job.output, &output_bytes, config.overwrite) {
        return into_outcome(job, JobOutcome::Failed { error: err }, false);
    }

    let outcome = JobOutcome::Optimized {
        bytes: out_len,
        metrics: SizeMetrics::new(input_bytes, out_len),
    };
    with_notice(into_outcome(job, outcome, false), input_info.notice.clone())
}

/// Creates the file that is later renamed into place. Temporary files are private by
/// default, so this gives it the permissions of `like`, or those of any new file.
#[cfg(unix)]
fn staging_file(parent: &Path, like: Option<&fs::Metadata>) -> std::io::Result<NamedTempFile> {
    use std::os::unix::fs::PermissionsExt;

    let mode = like.map_or(0o666, |metadata| metadata.permissions().mode() & 0o777);
    let permissions = fs::Permissions::from_mode(mode);
    // The umask applies here, so the file never starts out more open than `mode`.
    let tmp = tempfile::Builder::new()
        .permissions(permissions.clone())
        .tempfile_in(parent)?;
    if like.is_some() {
        // Restore what the umask removed. Some filesystems have no modes to set, which
        // is no reason to fail: the file is then at most too private.
        let _ = tmp.as_file().set_permissions(permissions);
    }
    Ok(tmp)
}

#[cfg(not(unix))]
fn staging_file(parent: &Path, _like: Option<&fs::Metadata>) -> std::io::Result<NamedTempFile> {
    NamedTempFile::new_in(parent)
}

fn write_atomic(parent: &Path, dest: &Path, bytes: &[u8], overwrite: bool) -> Result<(), String> {
    let replaced = fs::symlink_metadata(dest)
        .ok()
        .filter(|metadata| overwrite && metadata.is_file());
    let mut tmp = staging_file(parent, replaced.as_ref())
        .map_err(|e| format!("Failed to create staging file in {}: {e}", parent.display()))?;
    tmp.write_all(bytes)
        .map_err(|e| format!("Failed to write staging file for {}: {e}", dest.display()))?;
    tmp.flush()
        .map_err(|e| format!("Failed to flush staging file for {}: {e}", dest.display()))?;

    if overwrite {
        tmp.persist(dest)
            .map_err(|e| format!("Failed to persist {}: {}", dest.display(), e.error))?;
    } else {
        tmp.persist_noclobber(dest)
            .map_err(|e| format!("Failed to persist {}: {}", dest.display(), e.error))?;
    }

    Ok(())
}

fn relocate_source(source: &Path, archive: &Path) -> RelocationStatus {
    let fail = |error: String| RelocationStatus::Failed {
        destination: archive.to_path_buf(),
        error,
    };

    let Some(parent) = archive.parent() else {
        return fail(format!("Archive path has no parent: {}", archive.display()));
    };

    match canonical_path(parent) {
        Ok(real_parent) if real_parent == parent => {}
        Ok(_) => {
            return fail(format!(
                "Archive parent contains a symbolic link: {}",
                parent.display()
            ));
        }
        Err(err) => return fail(err.to_string()),
    }

    if let Err(err) = fs::create_dir_all(parent) {
        return fail(format!(
            "Failed to create archive directory {}: {err}",
            parent.display()
        ));
    }

    if let Err(error) = publish_archive(source, archive, parent) {
        return fail(error);
    }

    if let Err(err) = fs::remove_file(source) {
        return fail(format!(
            "Archived to {} but failed to remove source {}: {err}",
            archive.display(),
            source.display()
        ));
    }

    RelocationStatus::Moved {
        destination: archive.to_path_buf(),
    }
}

/// Makes the source available at `archive` too, all at once and never in place of another file.
fn publish_archive(source: &Path, archive: &Path, parent: &Path) -> Result<(), String> {
    // A second name for the same file needs no copy, but would do the wrong thing for a symlink.
    let is_file = fs::symlink_metadata(source).is_ok_and(|metadata| metadata.is_file());
    if is_file && fs::hard_link(source, archive).is_ok() {
        return Ok(());
    }
    // Another filesystem, or one without links. An archive that already exists fails here again.
    copy_to_archive(source, archive, parent)
}

/// Copies the source next to `archive`, then renames the copy into place.
fn copy_to_archive(source: &Path, archive: &Path, parent: &Path) -> Result<(), String> {
    let mut src_file = match fs::File::open(source) {
        Ok(file) => file,
        Err(err) => {
            return Err(format!(
                "Failed to open source {} for archival: {err}",
                source.display()
            ));
        }
    };

    let staging = src_file
        .metadata()
        .and_then(|metadata| staging_file(parent, Some(&metadata)));
    let mut tmp = match staging {
        Ok(tmp) => tmp,
        Err(err) => {
            return Err(format!(
                "Failed to create archive staging file in {}: {err}",
                parent.display()
            ));
        }
    };

    if let Err(err) = std::io::copy(&mut src_file, tmp.as_file_mut()) {
        return Err(format!(
            "Failed to copy {} to archive staging: {err}",
            source.display()
        ));
    }

    if let Err(err) = tmp.as_file_mut().flush() {
        return Err(format!(
            "Failed to flush archive staging for {}: {err}",
            archive.display()
        ));
    }

    if let Err(err) = tmp.persist_noclobber(archive) {
        return Err(format!(
            "Failed to publish archive {}: {}",
            archive.display(),
            err.error
        ));
    }

    Ok(())
}

/// Totals the results. A source's bytes count once, no matter how many outputs came from it.
pub fn summarize(results: &[JobResult]) -> OptimizationSummary {
    let mut optimized = 0usize;
    let mut skipped = 0usize;
    let mut planned = 0usize;
    let mut failed = 0usize;
    let mut input_bytes = 0u64;
    let mut output_bytes = 0u64;
    let mut counted_sources = HashSet::new();

    for result in results {
        match &result.outcome {
            JobOutcome::Optimized { metrics, .. } => {
                optimized += 1;
                if counted_sources.insert(&result.source) {
                    input_bytes = input_bytes.saturating_add(metrics.input_bytes);
                }
                output_bytes = output_bytes.saturating_add(metrics.output_bytes);
            }
            JobOutcome::Skipped { .. } => skipped += 1,
            JobOutcome::Planned => planned += 1,
            JobOutcome::Failed { .. } => failed += 1,
        }
    }

    OptimizationSummary {
        optimized,
        skipped,
        planned,
        failed,
        metrics: SizeMetrics::new(input_bytes, output_bytes),
    }
}
