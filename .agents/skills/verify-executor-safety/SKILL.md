---
name: verify-executor-safety
description: Formally verify file-safety and original-preservation invariants of the Image Optimizer executor (`crates/img-core/src/executor.rs`) with TLA+. Use when changing `execute`, `run_single_job`, `write_atomic`, `relocate_source`, `--move` archival rules, `--dry-run`, `--overwrite`, `--only-smaller`, or `--sizes` job orchestration.
---

# Verify Executor File Safety

This skill model-checks the parallel job execution, atomic output staging, and `--move` archival state machine in `crates/img-core/src/executor.rs` using TLA+ (`spec/ExecutorSafety.tla`, `spec/ExecutorSafety.cfg`, and `spec/ExecutorSafety.view.mjs`).

## Coverage Record

- **Sync commit:** `9705538c21995892a7281d068e201367ab1ea7b2`
- **Covered file:** `crates/img-core/src/executor.rs`
  - `execute` (lines 22–112): Rayon worker pool phase, barrier, and `--move` eligibility (`primary_optimized`, `all_ok_or_oversized`)
  - `run_single_job` (lines 134–247): early existing-output skip, `validate_input`, `dry_run` short-circuit, `encode`, `--only-smaller` skip, and `write_atomic`
  - `write_atomic` (lines 274–294): staging via `staging_file` (lines 252–272) and `persist` vs `persist_noclobber`
  - `relocate_source` (lines 296–380): archive staging, `persist_noclobber(archive)`, and post-archive `fs::remove_file(source)`

Check whether a change touches covered code before deciding if a re-check or model update is needed:

```sh
git diff 9705538c21995892a7281d068e201367ab1ea7b2..HEAD -- crates/img-core/src/executor.rs
```

Move the sync commit above forward **only** after confirming the TLA+ spec accurately describes `crates/img-core/src/executor.rs` at the new commit and the check passes.

## Verified Properties

Every property is checked across all combinations of `dry_run`, `move_dir`, `overwrite`, and `only_smaller`, pre-existing or concurrently appearing output/archive files, arbitrary interleaving of a primary (`ResizeSpec::Configured`) and variant (`ResizeSpec::Width`) worker, all validation/encode/write/relocation failure modes, and a process crash at any step:

1. **`OriginalNeverLost`** — The original image bytes always exist at `job.source` or in `archive` (or both).
   - *Harm prevented:* Permanent loss of a user's source image during `--move` or a mid-run crash.
2. **`DryRunNeverMutates`** — When `dry_run` is enabled, no output, archive, or source file is ever created, overwritten, or deleted.
   - *Harm prevented:* Destructive or unexpected filesystem writes during a preview run.
3. **`NoClobberWithoutOverwrite`** — When `overwrite` is disabled, neither a pre-existing output file nor one created concurrently after the early `exists()` check is ever overwritten.
   - *Harm prevented:* Silently destroying an existing file in the output directory.
4. **`ArchiveNeverClobbered`** — Neither a pre-existing archive file nor one created concurrently after `plan()` is ever overwritten, even when `overwrite` is enabled.
   - *Harm prevented:* Overwriting a previously archived original image.
5. **`RelocationRequiresSafeCompletion`** — The source image is never archived or deleted unless `dry_run` is false, `move_dir` is set, the primary job (`ResizeSpec::Configured`) succeeded (`Optimized`), and every sibling job either succeeded (`Optimized`) or failed solely as `OversizedVariant`.
   - *Harm prevented:* Archiving/removing an original when optimization failed or was skipped (e.g., by `--only-smaller` or `!overwrite`).
6. **`NoRelocationBeforeBarrier`** — `relocate_source` never begins while any job for that source is still running.
   - *Harm prevented:* Deleting `source` while a concurrent `--sizes` worker is still reading it.

## How to Run the Check

Use the pstack `/statechart` skill to run TLC on:
- Spec: `.agents/skills/verify-executor-safety/spec/ExecutorSafety.tla`
- Config: `.agents/skills/verify-executor-safety/spec/ExecutorSafety.cfg`
- View: `.agents/skills/verify-executor-safety/spec/ExecutorSafety.view.mjs`

Always direct `/statechart` output to a fresh scratch directory outside the repository so generated reports and traces stay out of git.

When `/statechart` finishes, read its report:
- **Pass:** Exit 0 with all invariants (`TypeOK`, `OriginalNeverLost`, `DryRunNeverMutates`, `NoClobberWithoutOverwrite`, `ArchiveNeverClobbered`, `RelocationRequiresSafeCompletion`, `NoRelocationBeforeBarrier`, `NoDeadlock`) holding.
- **Fail:** `/statechart` prints the shortest counterexample path in plain words for each violated invariant.

## When Your Change Touches `executor.rs`

1. Read the diff in `crates/img-core/src/executor.rs` alongside `spec/ExecutorSafety.tla`.
2. Update `spec/ExecutorSafety.tla` so every step, guard, and state transition matches the new Rust code 1-to-1 (do not weaken any invariant to make a failing check pass).
3. Run the check via `/statechart`.
4. **Distinguish a real bug from a modeling error:**
   - Replay the reported counterexample step by step against `crates/img-core/src/executor.rs` (or write a targeted test in `crates/img-core/tests/planner_and_executor.rs`).
   - If the Rust code can take that sequence of steps, it is a **real bug**—fix the Rust code, not the invariant.
   - If the Rust code already forbids a step that the spec allowed, it is a **modeling error**—tighten the spec's action guard to match the code and re-run.
5. If you intentionally changed behavior and updated the spec, verify that each affected invariant still fails on a temporary broken variant before committing, then update the **Sync commit** in this file.

## Scope & Limitations

- **Verified:** Step ordering, worker interleaving, barrier semantics, flag interactions, TOCTOU file arrivals before `persist_noclobber`, failure paths, and process crashes for 1 source with 2 jobs (`primary` + `variant`).
- **Not verified here:**
  - Planning-phase path overlap, case-insensitive collision, and symlink validation in `crates/img-core/src/planner.rs`.
  - Filesystem symlink-swap TOCTOU between `canonical_path(&parent)` and `fs::create_dir_all` / `NamedTempFile::new_in`.
  - Power-loss durability guarantees (e.g., parent directory `fsync` after `rename`).
  - Codec correctness, memory safety, or FFI bounds in `img-codecs`, `img-webp`, or `img-highway`.
