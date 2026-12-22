use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use img_core::{
    CoreError, ImageProcessor, InputInfo, InspectResult, Job, JobError, JobOutcome, JobResult,
    OptimizeConfig, OutputFormat, RelocationStatus, ReportEnvelope, ResizeSpec, SizeMetrics,
    SkipReason, default_concurrency, execute, plan, summarize,
};
use tempfile::TempDir;

struct MockProcessor {
    output_bytes: Vec<u8>,
    oversized_width_limit: Option<u32>,
    fail_for_width: Option<u32>,
}

impl Default for MockProcessor {
    fn default() -> Self {
        Self {
            output_bytes: b"optimized".to_vec(),
            oversized_width_limit: None,
            fail_for_width: None,
        }
    }
}

impl ImageProcessor for MockProcessor {
    fn validate_encoder(&self, config: &OptimizeConfig) -> Result<(), CoreError> {
        config.validate()
    }

    fn validate_input(&self, job: &Job, config: &OptimizeConfig) -> Result<InputInfo, JobError> {
        if let ResizeSpec::Width { width } = job.resize {
            if let Some(limit) = self.oversized_width_limit
                && !config.upscale
                && width > limit
            {
                return Err(JobError::OversizedVariant(format!(
                    "Requested width {width} exceeds source width {limit}"
                )));
            }
            if self.fail_for_width == Some(width) {
                return Err(JobError::Failed(format!(
                    "forced failure for width {width}"
                )));
            }
        }
        Ok(InputInfo {
            width: self.oversized_width_limit.unwrap_or(1000),
            height: 800,
            ..InputInfo::default()
        })
    }

    fn encode(
        &self,
        _job: &Job,
        _config: &OptimizeConfig,
        _input: &InputInfo,
    ) -> Result<Vec<u8>, JobError> {
        Ok(self.output_bytes.clone())
    }

    fn inspect(&self, _path: &Path) -> Result<InspectResult, CoreError> {
        Err(CoreError::NotImplemented("mock".to_owned()))
    }
}

fn write_bytes(path: &Path, data: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, data).unwrap();
}

#[test]
fn planner_rejects_overlapping_source_and_output() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    let nested_out = src.join("out");
    write_bytes(&src.join("a.jpg"), b"1234567890");

    // Identical source and output
    let cfg_same = OptimizeConfig::new(vec![src.clone()], src.clone());
    assert!(plan(&cfg_same).is_err());

    // Output inside source
    let cfg_nested = OptimizeConfig::new(vec![src.clone()], nested_out);
    assert!(plan(&cfg_nested).is_err());

    // Source inside output
    let cfg_parent = OptimizeConfig::new(vec![src], dir.path().to_path_buf());
    assert!(plan(&cfg_parent).is_err());
}

#[test]
fn planner_rejects_overlapping_archive_trees() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    write_bytes(&src.join("a.jpg"), b"1234567890");

    let mut cfg_src_overlap = OptimizeConfig::new(vec![src.clone()], out.clone());
    cfg_src_overlap.move_dir = Some(src.join("archive"));
    assert!(plan(&cfg_src_overlap).is_err());

    let mut cfg_out_overlap = OptimizeConfig::new(vec![src], out.clone());
    cfg_out_overlap.move_dir = Some(out.join("archive"));
    assert!(plan(&cfg_out_overlap).is_err());
}

#[test]
fn planner_rejects_symlink_source_and_ignores_symlinks_in_dir() {
    let dir = TempDir::new().unwrap();
    let real_file = dir.path().join("real.jpg");
    let link_file = dir.path().join("link.jpg");
    write_bytes(&real_file, b"image-data");
    symlink(&real_file, &link_file).unwrap();

    let out = dir.path().join("out");
    let cfg = OptimizeConfig::new(vec![link_file], out.clone());
    let err = plan(&cfg).unwrap_err();
    assert!(err.to_string().contains("Symlinks are not followed"));

    // Inside directory walk, symlinks are silently ignored while regular files are planned
    let src_dir = dir.path().join("src");
    write_bytes(&src_dir.join("ok.png"), b"png-data");
    symlink(&real_file, src_dir.join("linked.jpg")).unwrap();
    let cfg_dir = OptimizeConfig::new(vec![src_dir], out);
    let jobs = plan(&cfg_dir).unwrap();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].source.ends_with("ok.png"));
}

#[test]
fn planner_rejects_symlink_output_parent() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    let target_sub = dir.path().join("elsewhere");
    write_bytes(&src.join("sub/photo.jpg"), b"jpg");
    fs::create_dir_all(&out).unwrap();
    fs::create_dir_all(&target_sub).unwrap();
    symlink(&target_sub, out.join("sub")).unwrap();

    let mut cfg = OptimizeConfig::new(vec![src], out);
    cfg.recursive = true;
    let err = plan(&cfg).unwrap_err();
    assert!(err.to_string().contains("symbolic link"));
}

#[test]
fn planner_rejects_case_insensitive_output_collision() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    write_bytes(&src.join("Photo.jpg"), b"jpg");
    write_bytes(&src.join("photo.png"), b"png");

    let cfg = OptimizeConfig::new(vec![src], out);
    let err = plan(&cfg).unwrap_err();
    assert!(err.to_string().contains("same output"));
}

#[test]
fn planner_rejects_output_replacing_source() {
    let dir = TempDir::new().unwrap();
    let photo = dir.path().join("photo.webp");
    write_bytes(&photo, b"webp");

    let cfg = OptimizeConfig::new(vec![photo], dir.path().to_path_buf());
    let err = plan(&cfg).unwrap_err();
    assert!(err.to_string().contains("replace an original"));
}

#[test]
fn planner_rejects_archive_collision_and_existing_archive() {
    let dir = TempDir::new().unwrap();
    let dir_a = dir.path().join("a");
    let dir_b = dir.path().join("b");
    let out = dir.path().join("out");
    let arch = dir.path().join("archive");
    write_bytes(&dir_a.join("img.jpg"), b"a");
    write_bytes(&dir_b.join("IMG.jpg"), b"b");

    // Case-insensitive archive collision across multi-input
    let mut cfg_collision = OptimizeConfig::new(vec![dir_a.clone(), dir_b], out.clone());
    cfg_collision.move_dir = Some(arch.clone());
    let err = plan(&cfg_collision).unwrap_err();
    assert!(err.to_string().contains("same archive"));

    // Existing archive rejected even with overwrite = true
    write_bytes(&arch.join("img.jpg"), b"existing");
    let mut cfg_existing = OptimizeConfig::new(vec![dir_a], out);
    cfg_existing.move_dir = Some(arch);
    cfg_existing.overwrite = true;
    let err = plan(&cfg_existing).unwrap_err();
    assert!(err.to_string().contains("Archive already exists"));
}

#[test]
fn planner_handles_recursive_exclude_sizes_dedupe_and_multi_input() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("src");
    let extra_file = dir.path().join("solo.png");
    let out = dir.path().join("out");

    write_bytes(&src.join("b.jpg"), b"b");
    write_bytes(&src.join("a.JPG"), b"a");
    write_bytes(&src.join("notes.txt"), b"txt");
    write_bytes(&src.join("sub/c.png"), b"c");
    write_bytes(&src.join("skip/d.png"), b"d");
    write_bytes(&src.join("skip_not/e.png"), b"e");
    write_bytes(&extra_file, b"solo");

    // Non-recursive skips subdirs
    let cfg_flat = OptimizeConfig::new(vec![src.clone()], out.clone());
    let flat_jobs = plan(&cfg_flat).unwrap();
    assert_eq!(flat_jobs.len(), 2);
    assert!(flat_jobs[0].source.ends_with("a.JPG"));
    assert!(flat_jobs[1].source.ends_with("b.jpg"));

    // Recursive + exclude + deduped sizes + multi-input
    let mut cfg = OptimizeConfig::new(vec![src, extra_file], out);
    cfg.recursive = true;
    cfg.exclude = vec!["skip".to_owned(), "b.jpg".to_owned()];
    cfg.sizes = vec![800, 400, 800];
    let jobs = plan(&cfg).unwrap();

    // Expected sources: a.JPG, skip_not/e.png, sub/c.png, solo.png -> 4 sources * 3 jobs each = 12
    assert_eq!(jobs.len(), 12);
    assert_eq!(jobs[0].resize, ResizeSpec::Configured);
    assert_eq!(jobs[1].resize, ResizeSpec::Width { width: 800 });
    assert_eq!(jobs[2].resize, ResizeSpec::Width { width: 400 });
    assert!(jobs[1].output.ends_with("a-800.webp"));
    assert!(jobs[2].output.ends_with("a-400.webp"));
    assert!(jobs.iter().all(|j| !j.source.ends_with("b.jpg")));
    assert!(jobs.iter().all(|j| !j.source.ends_with("d.png")));
    assert!(jobs.iter().any(|j| j.source.ends_with("e.png")));
    assert!(jobs.iter().any(|j| j.source.ends_with("solo.png")));
}

#[test]
fn executor_atomic_write_overwrite_and_skip() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("photo.jpg");
    let out = dir.path().join("out");
    write_bytes(&src, b"01234567890123456789");

    let processor = MockProcessor {
        output_bytes: b"small".to_vec(),
        ..MockProcessor::default()
    };

    // First run writes output
    let cfg = OptimizeConfig::new(vec![src.clone()], out.clone());
    let jobs = plan(&cfg).unwrap();
    let results = execute(&cfg, jobs, &processor);
    assert_eq!(results.len(), 1);
    assert!(matches!(
        results[0].outcome,
        JobOutcome::Optimized { bytes: 5, .. }
    ));
    assert_eq!(fs::read(out.join("photo.webp")).unwrap(), b"small");

    // Second run without overwrite skips
    let jobs = plan(&cfg).unwrap();
    let results = execute(&cfg, jobs, &processor);
    assert!(matches!(
        results[0].outcome,
        JobOutcome::Skipped {
            reason: SkipReason::OutputExists
        }
    ));

    // Third run with overwrite replaces
    let mut cfg_overwrite = cfg;
    cfg_overwrite.overwrite = true;
    let processor2 = MockProcessor {
        output_bytes: b"updated".to_vec(),
        ..MockProcessor::default()
    };
    let jobs = plan(&cfg_overwrite).unwrap();
    let results = execute(&cfg_overwrite, jobs, &processor2);
    assert!(matches!(
        results[0].outcome,
        JobOutcome::Optimized { bytes: 7, .. }
    ));
    assert_eq!(fs::read(out.join("photo.webp")).unwrap(), b"updated");
}

#[test]
fn executor_only_smaller_skips_larger_or_equal_outputs() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("tiny.jpg");
    let out = dir.path().join("out");
    write_bytes(&src, b"12345");

    let processor_bigger = MockProcessor {
        output_bytes: b"1234567890".to_vec(),
        ..MockProcessor::default()
    };

    let mut cfg = OptimizeConfig::new(vec![src], out.clone());
    cfg.only_smaller = true;
    let jobs = plan(&cfg).unwrap();
    let results = execute(&cfg, jobs, &processor_bigger);
    assert!(matches!(
        results[0].outcome,
        JobOutcome::Skipped {
            reason: SkipReason::NotSmaller
        }
    ));
    assert!(!out.join("tiny.webp").exists());
}

#[test]
fn executor_dry_run_creates_nothing_and_does_not_move() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("photo.jpg");
    let out = dir.path().join("missing-out");
    let arch = dir.path().join("missing-arch");
    write_bytes(&src, b"original-bytes");

    let mut cfg = OptimizeConfig::new(vec![src.clone()], out.clone());
    cfg.move_dir = Some(arch.clone());
    cfg.dry_run = true;

    let jobs = plan(&cfg).unwrap();
    let results = execute(&cfg, jobs, &MockProcessor::default());
    assert_eq!(results.len(), 1);
    assert!(matches!(results[0].outcome, JobOutcome::Planned));
    assert!(results[0].relocation.is_none());
    assert!(!out.exists());
    assert!(!arch.exists());
    assert!(src.exists());
}

#[test]
fn executor_move_archival_and_oversized_variant_semantics() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("photo.jpg");
    let out = dir.path().join("out");
    let arch = dir.path().join("archive");
    write_bytes(&src, b"original-payload-bytes");

    let mut cfg = OptimizeConfig::new(vec![src.clone()], out.clone());
    cfg.move_dir = Some(arch.clone());
    cfg.sizes = vec![400, 2000];

    let processor = MockProcessor {
        output_bytes: b"small".to_vec(),
        oversized_width_limit: Some(1000),
        fail_for_width: None,
    };

    let jobs = plan(&cfg).unwrap();
    let results = execute(&cfg, jobs, &processor);
    assert_eq!(results.len(), 3);

    // Primary and 400w succeeded; 2000w failed as OversizedVariant
    assert!(matches!(results[0].outcome, JobOutcome::Optimized { .. }));
    assert!(matches!(results[1].outcome, JobOutcome::Optimized { .. }));
    assert!(matches!(results[2].outcome, JobOutcome::Failed { .. }));

    // Source MUST still have been moved, and ALL 3 results carry RelocationStatus::Moved
    assert!(!src.exists());
    assert_eq!(
        fs::read(arch.join("photo.jpg")).unwrap(),
        b"original-payload-bytes"
    );
    for r in &results {
        assert!(matches!(r.relocation, Some(RelocationStatus::Moved { .. })));
    }
}

#[test]
fn executor_move_blocked_by_regular_variant_failure() {
    let dir = TempDir::new().unwrap();
    let src = dir.path().join("photo.jpg");
    let out = dir.path().join("out");
    let arch = dir.path().join("archive");
    write_bytes(&src, b"original-payload-bytes");

    let mut cfg = OptimizeConfig::new(vec![src.clone()], out);
    cfg.move_dir = Some(arch.clone());
    cfg.sizes = vec![400];

    let processor = MockProcessor {
        output_bytes: b"small".to_vec(),
        oversized_width_limit: None,
        fail_for_width: Some(400),
    };

    let jobs = plan(&cfg).unwrap();
    let results = execute(&cfg, jobs, &processor);
    assert!(src.exists());
    assert!(!arch.join("photo.jpg").exists());
    assert!(results.iter().all(|r| r.relocation.is_none()));
}

#[test]
fn summarize_handles_negative_savings_and_zero_byte_inputs() {
    let results = vec![
        JobResult {
            source: PathBuf::from("a.jpg"),
            output: PathBuf::from("a.webp"),
            archive: None,
            resize: ResizeSpec::Configured,
            relocation: None,
            notice: None,
            outcome: JobOutcome::Optimized {
                bytes: 150,
                metrics: SizeMetrics::new(100, 150),
            },
        },
        JobResult {
            source: PathBuf::from("a.jpg"),
            output: PathBuf::from("a-16.webp"),
            archive: None,
            resize: ResizeSpec::Width { width: 16 },
            relocation: None,
            notice: None,
            outcome: JobOutcome::Optimized {
                bytes: 10,
                metrics: SizeMetrics::new(100, 10),
            },
        },
        JobResult {
            source: PathBuf::from("b.jpg"),
            output: PathBuf::from("b.webp"),
            archive: None,
            resize: ResizeSpec::Configured,
            relocation: None,
            notice: None,
            outcome: JobOutcome::Skipped {
                reason: SkipReason::OutputExists,
            },
        },
        JobResult {
            source: PathBuf::from("c.jpg"),
            output: PathBuf::from("c.webp"),
            archive: None,
            resize: ResizeSpec::Configured,
            relocation: None,
            notice: None,
            outcome: JobOutcome::Planned,
        },
        JobResult {
            source: PathBuf::from("d.jpg"),
            output: PathBuf::from("d.webp"),
            archive: None,
            resize: ResizeSpec::Configured,
            relocation: None,
            notice: None,
            outcome: JobOutcome::Failed {
                error: "boom".to_owned(),
            },
        },
    ];

    let summary = summarize(&results);
    assert_eq!(summary.optimized, 2);
    assert_eq!(summary.skipped, 1);
    assert_eq!(summary.planned, 1);
    assert_eq!(summary.failed, 1);
    assert_eq!(summary.metrics.input_bytes, 100); // a.jpg counts once
    assert_eq!(summary.metrics.output_bytes, 160);
    assert_eq!(summary.metrics.saved_bytes, -60);
    assert!((summary.metrics.reduction_percent - (-60.0)).abs() < 1e-9);

    // Zero-byte input yields 0.0% reduction, not NaN
    let zero_metrics = SizeMetrics::new(0, 0);
    assert_eq!(zero_metrics.saved_bytes, 0);
    assert!((zero_metrics.reduction_percent - 0.0).abs() < 1e-9);

    // Verify JSON shape for ReportEnvelope
    let envelope = ReportEnvelope { results, summary };
    let val = serde_json::to_value(&envelope).unwrap();
    assert_eq!(val["results"][0]["status"], "optimized");
    assert_eq!(val["results"][0]["bytes"], 150);
    assert_eq!(val["results"][0]["inputBytes"], 100);
    assert_eq!(val["results"][0]["outputBytes"], 150);
    assert_eq!(val["results"][0]["savedBytes"], -50);
    assert_eq!(val["results"][0]["resize"]["kind"], "configured");
    assert_eq!(val["summary"]["optimized"], 2);
    assert_eq!(val["summary"]["savedBytes"], -60);
    assert_eq!(val["results"][2]["status"], "skipped");
    assert_eq!(val["results"][2]["reason"], "output-exists");
}

#[test]
fn config_validation_and_default_concurrency() {
    assert_eq!(default_concurrency(1), 1);
    assert_eq!(default_concurrency(4), 3);
    assert_eq!(default_concurrency(8), 6);

    let mut cfg = OptimizeConfig::new(vec![PathBuf::from(".")], PathBuf::from("out"));
    cfg.format = OutputFormat::Jpeg;
    cfg.lossless = true;
    assert!(cfg.validate().is_err());

    cfg.format = OutputFormat::Gif;
    assert!(cfg.validate().is_err());

    cfg.format = OutputFormat::Webp;
    assert!(cfg.validate().is_ok());
}
