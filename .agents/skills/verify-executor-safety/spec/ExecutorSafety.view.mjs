export const title = "Image Optimizer Executor File-Safety State Machine";

export const colors = {
  jobs: "blue",
  relocate: "orange",
  done: "teal",
  crashed: "pink",
};

export const group = (v) => v.phase;

export const state = (v) => {
  if (v.phase === "crashed") {
    return v.archive_state === "archived"
      ? "Crashed (source & archive both kept)"
      : "Crashed (source intact)";
  }
  if (v.phase === "done") {
    if (!v.source_present && v.archive_state === "archived") {
      return "Done (moved to archive)";
    }
    if (v.archive_state === "archived") {
      return "Done (archived, source removal failed)";
    }
    if (v.reloc_status === "failed") {
      return "Done (relocation failed, source kept)";
    }
    return "Done (source kept)";
  }
  if (v.phase === "relocate") {
    if (v.reloc_pc === "idle") return "Relocating (linking or staging archive)";
    if (v.reloc_pc === "staged") return "Relocating (publishing archive)";
    if (v.reloc_pc === "archived") return "Relocating (removing source)";
    return "Relocating";
  }
  return v.dry_run ? "Running jobs (dry run)" : "Running jobs";
};

export const step = (action, from, to) => {
  if (action === "Done") return null;
  if (action === "ProcessCrash") return "process crashes";
  if (action === "ExternalOutputAppears") return "external process creates output file";
  if (action === "ExternalArchiveAppears") return "external process creates archive file";
  if (action === "JobSkipExisting") return "job skipped because output exists";
  if (action === "JobValidateOk") return "job input validated";
  if (action === "JobValidateOversized") return "job fails as oversized variant";
  if (action === "JobValidateFailed") return "job input validation fails";
  if (action === "JobDryRunPlan") return "job planned (dry run)";
  if (action === "JobEncodeOk") return "job encoded in memory";
  if (action === "JobEncodeOversized") return "job encode fails as oversized variant";
  if (action === "JobEncodeFailed") return "job encode fails";
  if (action === "JobSkipNotSmaller") return "job skipped by --only-smaller";
  if (action === "JobWriteAtomicOk") return "job writes output atomically";
  if (action === "JobWriteAtomicFailed") return "job atomic write fails";
  if (action === "EnterRelocation") return "all jobs done [eligible for --move]";
  if (action === "FinishWithoutRelocation") return "all jobs done [not eligible for --move]";
  if (action === "RelocLinkOk") return "original linked into archive";
  if (action === "RelocStageOk") return "original copied to archive staging";
  if (action === "RelocStageFailed") return "archive staging fails";
  if (action === "RelocPersistArchiveOk") return "archive published atomically";
  if (action === "RelocPersistArchiveFailed") return "archive publish fails";
  if (action === "RelocRemoveSourceOk") return "original removed after archive";
  if (action === "RelocRemoveSourceFailed") return "original removal fails";
  return action;
};
