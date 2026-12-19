---------------------------- MODULE ExecutorSafety ----------------------------
(*
 * Formal model of file-safety and original-preservation invariants in
 * crates/img-core/src/executor.rs (`execute`, `run_single_job`, `write_atomic`,
 * and `relocate_source`).
 *
 * Scope:
 * - One source image with two concurrent jobs: "primary" (ResizeSpec::Configured)
 *   and "variant" (ResizeSpec::Width).
 * - All combinations of OptimizeConfig flags: dry_run, move_enabled, overwrite,
 *   and only_smaller.
 * - Pre-existing or concurrently appearing output and archive files (TOCTOU).
 * - Arbitrary interleaving of parallel Rayon workers in Phase 1, barrier before
 *   Phase 2 relocation, I/O or validation failures, and process crashes at any step.
 *)

EXTENDS FiniteSets

Jobs == {"primary", "variant"}

VARIABLES
    \* Immutable OptimizeConfig flags
    dry_run,
    move_enabled,
    overwrite,
    only_smaller,
    \* Filesystem state
    source_present,
    output_state,
    output_clobbered,
    output_mutated,
    archive_state,
    archive_clobbered,
    \* Executor state machine
    phase,
    job_pc,
    job_outcome,
    job_oversized,
    reloc_pc,
    reloc_status

config_vars == <<dry_run, move_enabled, overwrite, only_smaller>>
fs_vars     == <<source_present, output_state, output_clobbered, output_mutated, archive_state, archive_clobbered>>
exec_vars   == <<phase, job_pc, job_outcome, job_oversized, reloc_pc, reloc_status>>
vars        == <<dry_run, move_enabled, overwrite, only_smaller,
                 source_present, output_state, output_clobbered, output_mutated, archive_state, archive_clobbered,
                 phase, job_pc, job_outcome, job_oversized, reloc_pc, reloc_status>>

TypeOK ==
    /\ dry_run \in BOOLEAN
    /\ move_enabled \in BOOLEAN
    /\ overwrite \in BOOLEAN
    /\ only_smaller \in BOOLEAN
    /\ source_present \in BOOLEAN
    /\ output_state \in [Jobs -> {"absent", "preexisting", "written"}]
    /\ output_clobbered \in [Jobs -> BOOLEAN]
    /\ output_mutated \in [Jobs -> BOOLEAN]
    /\ archive_state \in {"absent", "preexisting", "archived"}
    /\ archive_clobbered \in BOOLEAN
    /\ phase \in {"jobs", "relocate", "done", "crashed"}
    /\ job_pc \in [Jobs -> {"start", "validated", "encoded", "done"}]
    /\ job_outcome \in [Jobs -> {"none", "optimized", "skipped", "planned", "failed"}]
    /\ job_oversized \in [Jobs -> BOOLEAN]
    /\ reloc_pc \in {"idle", "staged", "archived", "done"}
    /\ reloc_status \in {"none", "moved", "failed"}

Init ==
    /\ dry_run \in BOOLEAN
    /\ move_enabled \in BOOLEAN
    /\ overwrite \in BOOLEAN
    /\ only_smaller \in BOOLEAN
    /\ source_present = TRUE
    /\ output_state \in [Jobs -> {"absent", "preexisting"}]
    /\ output_clobbered = [j \in Jobs |-> FALSE]
    /\ output_mutated = [j \in Jobs |-> FALSE]
    /\ archive_state \in {"absent", "preexisting"}
    /\ archive_clobbered = FALSE
    /\ phase = "jobs"
    /\ job_pc = [j \in Jobs |-> "start"]
    /\ job_outcome = [j \in Jobs |-> "none"]
    /\ job_oversized = [j \in Jobs |-> FALSE]
    /\ reloc_pc = "idle"
    /\ reloc_status = "none"

\* Eligibility predicate in execute() (crates/img-core/src/executor.rs:57-95)
Eligible ==
    /\ ~dry_run
    /\ move_enabled
    /\ job_outcome["primary"] = "optimized"
    /\ \A j \in Jobs : job_outcome[j] = "optimized" \/ job_oversized[j]

\* ---------------------------------------------------------------------------
\* Concurrent external filesystem arrivals (TOCTOU after initial checks)
\* ---------------------------------------------------------------------------

\* An external process creates an output file after run_single_job passed its
\* initial exists() check (line 131), before write_atomic() runs (line 227).
ExternalOutputAppears(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] \in {"validated", "encoded"}
    /\ output_state[j] = "absent"
    /\ output_state' = [output_state EXCEPT ![j] = "preexisting"]
    /\ UNCHANGED <<config_vars, source_present, output_clobbered, output_mutated, archive_state, archive_clobbered, exec_vars>>

\* An external process creates the archive file after plan() checked it.
ExternalArchiveAppears ==
    /\ phase = "relocate"
    /\ reloc_pc \in {"idle", "staged"}
    /\ archive_state = "absent"
    /\ archive_state' = "preexisting"
    /\ UNCHANGED <<config_vars, source_present, output_state, output_clobbered, output_mutated, archive_clobbered, exec_vars>>

\* ---------------------------------------------------------------------------
\* Phase 1: run_single_job() workers (crates/img-core/src/executor.rs:126-239)
\* ---------------------------------------------------------------------------

\* Line 131-133: early skip if not dry_run, not overwrite, and output exists.
JobSkipExisting(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "start"
    /\ ~dry_run
    /\ ~overwrite
    /\ output_state[j] /= "absent"
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "skipped"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_oversized, reloc_pc, reloc_status>>

\* Line 135-136: processor.validate_input() succeeds.
JobValidateOk(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "start"
    /\ ~(~dry_run /\ ~overwrite /\ output_state[j] /= "absent")
    /\ job_pc' = [job_pc EXCEPT ![j] = "validated"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_outcome, job_oversized, reloc_pc, reloc_status>>

\* Line 137-139: processor.validate_input() returns JobError::OversizedVariant.
JobValidateOversized(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "start"
    /\ ~(~dry_run /\ ~overwrite /\ output_state[j] /= "absent")
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "failed"]
    /\ job_oversized' = [job_oversized EXCEPT ![j] = TRUE]
    /\ UNCHANGED <<config_vars, fs_vars, phase, reloc_pc, reloc_status>>

\* Line 140-142: processor.validate_input() returns JobError::Failed.
JobValidateFailed(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "start"
    /\ ~(~dry_run /\ ~overwrite /\ output_state[j] /= "absent")
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "failed"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_oversized, reloc_pc, reloc_status>>

\* Line 146-148: dry_run returns JobOutcome::Planned without writing.
JobDryRunPlan(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "validated"
    /\ dry_run
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "planned"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_oversized, reloc_pc, reloc_status>>

\* Line 150-192: symlink check, stat source, and processor.encode() succeed.
JobEncodeOk(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "validated"
    /\ ~dry_run
    /\ job_pc' = [job_pc EXCEPT ![j] = "encoded"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_outcome, job_oversized, reloc_pc, reloc_status>>

\* Line 185-187: processor.encode() returns JobError::OversizedVariant.
JobEncodeOversized(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "validated"
    /\ ~dry_run
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "failed"]
    /\ job_oversized' = [job_oversized EXCEPT ![j] = TRUE]
    /\ UNCHANGED <<config_vars, fs_vars, phase, reloc_pc, reloc_status>>

\* Line 150-191: symlink check, stat source, or processor.encode() fails.
JobEncodeFailed(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "validated"
    /\ ~dry_run
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "failed"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_oversized, reloc_pc, reloc_status>>

\* Line 195-197: --only-smaller skips when encoded bytes >= source bytes.
JobSkipNotSmaller(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "encoded"
    /\ only_smaller
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "skipped"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_oversized, reloc_pc, reloc_status>>

\* Line 199-257: post-encode symlink check + write_atomic() persists output.
\* When overwrite = FALSE, persist_noclobber only succeeds if output is absent.
JobWriteAtomicOk(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "encoded"
    /\ (overwrite \/ output_state[j] = "absent")
    /\ output_clobbered' = [output_clobbered EXCEPT ![j] = @ \/ (output_state[j] = "preexisting")]
    /\ output_mutated' = [output_mutated EXCEPT ![j] = TRUE]
    /\ output_state' = [output_state EXCEPT ![j] = "written"]
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "optimized"]
    /\ UNCHANGED <<config_vars, source_present, archive_state, archive_clobbered, phase, job_oversized, reloc_pc, reloc_status>>

\* Line 199-257: post-encode symlink check, mkdir, or write_atomic() fails (no file mutation).
JobWriteAtomicFailed(j) ==
    /\ phase = "jobs"
    /\ job_pc[j] = "encoded"
    /\ job_pc' = [job_pc EXCEPT ![j] = "done"]
    /\ job_outcome' = [job_outcome EXCEPT ![j] = "failed"]
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_oversized, reloc_pc, reloc_status>>

\* ---------------------------------------------------------------------------
\* Barrier between Phase 1 and Phase 2 (crates/img-core/src/executor.rs:57-97)
\* ---------------------------------------------------------------------------

EnterRelocation ==
    /\ phase = "jobs"
    /\ \A j \in Jobs : job_pc[j] = "done"
    /\ Eligible
    /\ phase' = "relocate"
    /\ UNCHANGED <<config_vars, fs_vars, job_pc, job_outcome, job_oversized, reloc_pc, reloc_status>>

FinishWithoutRelocation ==
    /\ phase = "jobs"
    /\ \A j \in Jobs : job_pc[j] = "done"
    /\ ~Eligible
    /\ phase' = "done"
    /\ UNCHANGED <<config_vars, fs_vars, job_pc, job_outcome, job_oversized, reloc_pc, reloc_status>>

\* ---------------------------------------------------------------------------
\* Phase 2: relocate_source() (crates/img-core/src/executor.rs:269-347)
\* ---------------------------------------------------------------------------

\* Line 279-324: symlink check, mkdir, NamedTempFile, copy source bytes, flush.
RelocStageOk ==
    /\ phase = "relocate"
    /\ reloc_pc = "idle"
    /\ reloc_pc' = "staged"
    /\ UNCHANGED <<config_vars, fs_vars, phase, job_pc, job_outcome, job_oversized, reloc_status>>

RelocStageFailed ==
    /\ phase = "relocate"
    /\ reloc_pc = "idle"
    /\ reloc_pc' = "done"
    /\ reloc_status' = "failed"
    /\ phase' = "done"
    /\ UNCHANGED <<config_vars, fs_vars, job_pc, job_outcome, job_oversized>>

\* Line 326: tmp.persist_noclobber(archive) publishes archive only if absent.
RelocPersistArchiveOk ==
    /\ phase = "relocate"
    /\ reloc_pc = "staged"
    /\ archive_state = "absent"
    /\ archive_clobbered' = (archive_clobbered \/ (archive_state = "preexisting"))
    /\ archive_state' = "archived"
    /\ reloc_pc' = "archived"
    /\ UNCHANGED <<config_vars, source_present, output_state, output_clobbered, output_mutated, phase, job_pc, job_outcome, job_oversized, reloc_status>>

\* Line 326-333: persist_noclobber fails (archive exists or I/O error).
RelocPersistArchiveFailed ==
    /\ phase = "relocate"
    /\ reloc_pc = "staged"
    /\ reloc_pc' = "done"
    /\ reloc_status' = "failed"
    /\ phase' = "done"
    /\ UNCHANGED <<config_vars, fs_vars, job_pc, job_outcome, job_oversized>>

\* Line 335-346: fs::remove_file(source) after archive is published.
RelocRemoveSourceOk ==
    /\ phase = "relocate"
    /\ reloc_pc = "archived"
    /\ source_present' = FALSE
    /\ reloc_pc' = "done"
    /\ reloc_status' = "moved"
    /\ phase' = "done"
    /\ UNCHANGED <<config_vars, output_state, output_clobbered, output_mutated, archive_state, archive_clobbered, job_pc, job_outcome, job_oversized>>

\* Line 335-341: fs::remove_file(source) fails; both source and archive remain intact.
RelocRemoveSourceFailed ==
    /\ phase = "relocate"
    /\ reloc_pc = "archived"
    /\ reloc_pc' = "done"
    /\ reloc_status' = "failed"
    /\ phase' = "done"
    /\ UNCHANGED <<config_vars, fs_vars, job_pc, job_outcome, job_oversized>>

\* ---------------------------------------------------------------------------
\* Process crash / termination
\* ---------------------------------------------------------------------------

ProcessCrash ==
    /\ phase \in {"jobs", "relocate"}
    /\ phase' = "crashed"
    /\ UNCHANGED <<config_vars, fs_vars, job_pc, job_outcome, job_oversized, reloc_pc, reloc_status>>

Done ==
    /\ phase \in {"done", "crashed"}
    /\ UNCHANGED vars

Next ==
    \/ \E j \in Jobs :
        \/ ExternalOutputAppears(j)
        \/ JobSkipExisting(j)
        \/ JobValidateOk(j)
        \/ JobValidateOversized(j)
        \/ JobValidateFailed(j)
        \/ JobDryRunPlan(j)
        \/ JobEncodeOk(j)
        \/ JobEncodeOversized(j)
        \/ JobEncodeFailed(j)
        \/ JobSkipNotSmaller(j)
        \/ JobWriteAtomicOk(j)
        \/ JobWriteAtomicFailed(j)
    \/ ExternalArchiveAppears
    \/ EnterRelocation
    \/ FinishWithoutRelocation
    \/ RelocStageOk
    \/ RelocStageFailed
    \/ RelocPersistArchiveOk
    \/ RelocPersistArchiveFailed
    \/ RelocRemoveSourceOk
    \/ RelocRemoveSourceFailed
    \/ ProcessCrash
    \/ Done

Spec == Init /\ [][Next]_vars

\* ---------------------------------------------------------------------------
\* Safety invariants
\* ---------------------------------------------------------------------------

\* Original image bytes are never lost: they exist at source or in archive (or both).
OriginalNeverLost ==
    source_present \/ archive_state = "archived"

\* A dry run never creates, overwrites, or removes any file.
DryRunNeverMutates ==
    dry_run =>
        /\ source_present
        /\ archive_state /= "archived"
        /\ \A j \in Jobs : ~output_mutated[j]

\* Without --overwrite, a pre-existing or concurrently created output file is never overwritten.
NoClobberWithoutOverwrite ==
    ~overwrite => \A j \in Jobs : ~output_clobbered[j]

\* A pre-existing or concurrently created archive file is never overwritten, even with --overwrite.
ArchiveNeverClobbered ==
    ~archive_clobbered

\* Source is never archived or deleted unless primary optimized and all siblings
\* optimized or failed solely as oversized variants (and not dry_run, move enabled).
RelocationRequiresSafeCompletion ==
    (archive_state = "archived" \/ ~source_present) => Eligible

\* Relocation never starts while any job for that source is still running.
NoRelocationBeforeBarrier ==
    (phase = "relocate" \/ reloc_pc /= "idle") => \A j \in Jobs : job_pc[j] = "done"

=============================================================================
