use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use crate::error::CoreError;
use crate::types::{Job, OptimizeConfig, OutputFormat, ResizeSpec, dedupe_sizes};

/// The output for an input when no format is requested.
#[derive(Clone, Copy)]
enum DefaultOutput {
    /// The input's own format, under its own extension.
    Same(OutputFormat),
    /// The input's format cannot be written, so it becomes this one.
    Converted(OutputFormat),
}

/// Goes by the extension. Returns `None` for unsupported inputs.
fn default_output(path: &Path) -> Option<DefaultOutput> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "jpg" | "jpeg" => DefaultOutput::Same(OutputFormat::Jpeg),
        "png" => DefaultOutput::Same(OutputFormat::Png),
        "webp" => DefaultOutput::Same(OutputFormat::Webp),
        "avif" => DefaultOutput::Same(OutputFormat::Avif),
        "tif" | "tiff" => DefaultOutput::Same(OutputFormat::Tiff),
        "gif" => DefaultOutput::Same(OutputFormat::Gif),
        // Lossless, and keeps transparency.
        "svg" => DefaultOutput::Converted(OutputFormat::Png),
        _ => return None,
    })
}

pub fn is_supported_extension(path: &Path) -> bool {
    default_output(path).is_some()
}

pub(crate) fn resolve_abs(path: &Path) -> Result<PathBuf, CoreError> {
    if path.is_absolute() {
        Ok(strip_cur_dir(path))
    } else {
        let cwd = std::env::current_dir().map_err(|e| CoreError::io(path, e))?;
        Ok(strip_cur_dir(&cwd.join(path)))
    }
}

fn strip_cur_dir(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        if comp != Component::CurDir {
            out.push(comp.as_os_str());
        }
    }
    out
}

#[derive(Debug, Default)]
pub(crate) struct CanonicalCache {
    cache: HashMap<PathBuf, PathBuf>,
}

impl CanonicalCache {
    pub(crate) fn canonical(&mut self, location: &Path) -> Result<PathBuf, CoreError> {
        if let Some(cached) = self.cache.get(location) {
            return Ok(cached.clone());
        }

        let resolved = match fs::canonicalize(location) {
            Ok(real) => real,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                // Distinguish a broken symlink from a genuinely missing path.
                if let Ok(meta) = fs::symlink_metadata(location)
                    && meta.file_type().is_symlink()
                {
                    let target = fs::read_link(location).map_err(|e| CoreError::io(location, e))?;
                    let resolved_target = if target.is_absolute() {
                        target
                    } else if let Some(parent) = location.parent() {
                        parent.join(target)
                    } else {
                        target
                    };
                    let real = self.canonical(&resolved_target)?;
                    self.cache.insert(location.to_path_buf(), real.clone());
                    return Ok(real);
                }

                let Some(parent) = location.parent() else {
                    return Err(CoreError::io(location, err));
                };
                if parent == location {
                    return Err(CoreError::io(location, err));
                }
                let real_parent = self.canonical(parent)?;
                let mut combined = real_parent;
                if let Some(name) = location.file_name() {
                    combined.push(name);
                }
                combined
            }
            Err(err) => return Err(CoreError::io(location, err)),
        };

        self.cache.insert(location.to_path_buf(), resolved.clone());
        Ok(resolved)
    }
}

pub(crate) fn canonical_path(location: &Path) -> Result<PathBuf, CoreError> {
    let mut cache = CanonicalCache::default();
    cache.canonical(location)
}

pub(crate) fn paths_overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

fn path_key_case_insensitive(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn format_output_path(
    output_root: &Path,
    relative: &Path,
    suffix: Option<u32>,
    extension: &OsStr,
) -> PathBuf {
    let parent = relative.parent().unwrap_or_else(|| Path::new(""));
    let stem = relative.file_stem().unwrap_or_default();
    let mut file_name = OsString::from(stem);
    if let Some(width) = suffix {
        file_name.push(format!("-{width}"));
    }
    file_name.push(".");
    file_name.push(extension);
    output_root.join(parent).join(file_name)
}

fn normalized_relative_slash(base: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(base).unwrap_or(file);
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    parts.join("/")
}

fn is_excluded(relative_slash: &str, excludes: &[String]) -> bool {
    excludes.iter().any(|prefix| {
        let trimmed = prefix.trim_end_matches('/');
        relative_slash == trimmed
            || relative_slash
                .strip_prefix(trimmed)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

pub fn plan(config: &OptimizeConfig) -> Result<Vec<Job>, CoreError> {
    config.validate()?;

    let mut cache = CanonicalCache::default();
    let output_abs = resolve_abs(&config.output)?;
    let output = cache.canonical(&output_abs)?;

    if let Ok(meta) = fs::metadata(&output)
        && !meta.is_dir()
    {
        return Err(CoreError::Planning(
            "Output must be a directory.".to_owned(),
        ));
    }

    let archive = match &config.move_dir {
        None => None,
        Some(dir) => {
            let abs = resolve_abs(dir)?;
            let canonical_dir = cache.canonical(&abs)?;
            if let Ok(meta) = fs::metadata(&canonical_dir)
                && !meta.is_dir()
            {
                return Err(CoreError::Planning(
                    "--move must be a directory.".to_owned(),
                ));
            }
            if paths_overlap(&canonical_dir, &output) {
                return Err(CoreError::Planning(
                    "Source, output, and archive paths must not overlap.".to_owned(),
                ));
            }
            Some(canonical_dir)
        }
    };

    let sizes = dedupe_sizes(config.sizes.iter().copied());
    let mut jobs = Vec::new();

    for raw_input in config.normalized_inputs() {
        let input_abs = resolve_abs(&raw_input)?;
        let input_meta =
            fs::symlink_metadata(&input_abs).map_err(|e| CoreError::io(&input_abs, e))?;

        let file_type = input_meta.file_type();
        if file_type.is_symlink() || (!file_type.is_file() && !file_type.is_dir()) {
            return Err(CoreError::Planning(
                "Source must be a regular file or directory. Symlinks are not followed.".to_owned(),
            ));
        }

        let source = fs::canonicalize(&input_abs).map_err(|e| CoreError::io(&input_abs, e))?;

        if file_type.is_dir() && paths_overlap(&source, &output) {
            return Err(CoreError::Planning(
                "Source and output directories must not overlap.".to_owned(),
            ));
        }

        if let Some(arch) = &archive
            && paths_overlap(arch, &source)
        {
            return Err(CoreError::Planning(
                "Source, output, and archive paths must not overlap.".to_owned(),
            ));
        }

        let base = if file_type.is_file() {
            source.parent().map(Path::to_path_buf).ok_or_else(|| {
                CoreError::Planning("Source file has no parent directory.".to_owned())
            })?
        } else {
            source.clone()
        };

        if file_type.is_file() {
            add_jobs_for_file(
                &source,
                &base,
                &output,
                archive.as_deref(),
                config,
                &sizes,
                &mut jobs,
            )?;
        } else {
            for file in find_images(&source, config.recursive, &config.exclude)? {
                add_jobs_for_file(
                    &file,
                    &base,
                    &output,
                    archive.as_deref(),
                    config,
                    &sizes,
                    &mut jobs,
                )?;
            }
        }
    }

    validate_planned_jobs(&jobs, &mut cache)?;

    Ok(jobs)
}

fn add_jobs_for_file(
    file: &Path,
    base: &Path,
    output_root: &Path,
    archive_root: Option<&Path>,
    config: &OptimizeConfig,
    sizes: &[u32],
    jobs: &mut Vec<Job>,
) -> Result<(), CoreError> {
    let source_ext = file.extension().unwrap_or_default();
    let Some(default) = default_output(file) else {
        let ext = file
            .extension()
            .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy()));
        return Err(CoreError::Planning(format!(
            "Unsupported input extension: {ext}"
        )));
    };
    let (format, extension) = match (config.format, default) {
        (Some(format), _) | (None, DefaultOutput::Converted(format)) => {
            (format, OsStr::new(format.as_str()))
        }
        (None, DefaultOutput::Same(format)) => (format, source_ext),
    };
    if config.lossless {
        format.check_lossless().map_err(|err| {
            CoreError::Planning(format!("Cannot convert {}: {err}", file.display()))
        })?;
    }

    let relative = file.strip_prefix(base).unwrap_or(file);
    let archive_path = archive_root.map(|root| root.join(relative));

    jobs.push(Job {
        source: file.to_path_buf(),
        output: format_output_path(output_root, relative, None, extension),
        archive: archive_path.clone(),
        format,
        resize: ResizeSpec::Configured,
    });

    for &width in sizes {
        jobs.push(Job {
            source: file.to_path_buf(),
            output: format_output_path(output_root, relative, Some(width), extension),
            archive: archive_path.clone(),
            format,
            resize: ResizeSpec::Width { width },
        });
    }

    Ok(())
}

/// Lists the supported images in `directory`, in name order. Symlinks are ignored, and
/// `exclude` holds path prefixes relative to `directory`.
pub fn find_images(
    directory: &Path,
    recursive: bool,
    exclude: &[String],
) -> Result<Vec<PathBuf>, CoreError> {
    let mut files = Vec::new();
    walk_dir(directory, directory, recursive, exclude, &mut files)?;
    Ok(files)
}

fn walk_dir(
    directory: &Path,
    base: &Path,
    recursive: bool,
    exclude: &[String],
    files: &mut Vec<PathBuf>,
) -> Result<(), CoreError> {
    let mut names: Vec<OsString> = Vec::new();
    for entry in fs::read_dir(directory).map_err(|e| CoreError::io(directory, e))? {
        let entry = entry.map_err(|e| CoreError::io(directory, e))?;
        names.push(entry.file_name());
    }
    names.sort_by(|a, b| a.to_string_lossy().cmp(&b.to_string_lossy()));

    for name in names {
        let file = directory.join(&name);
        let rel_slash = normalized_relative_slash(base, &file);
        if is_excluded(&rel_slash, exclude) {
            continue;
        }

        let meta = fs::symlink_metadata(&file).map_err(|e| CoreError::io(&file, e))?;
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() && recursive {
            walk_dir(&file, base, recursive, exclude, files)?;
        } else if ft.is_file() && is_supported_extension(&file) {
            files.push(file);
        }
    }

    Ok(())
}

fn validate_planned_jobs(jobs: &[Job], cache: &mut CanonicalCache) -> Result<(), CoreError> {
    let mut archives = HashSet::new();

    for job in jobs {
        if job.resize != ResizeSpec::Configured {
            continue;
        }
        let Some(archive) = &job.archive else {
            continue;
        };

        let key = path_key_case_insensitive(archive);
        if !archives.insert(key) {
            return Err(CoreError::Planning(
                "Multiple inputs map to the same archive.".to_owned(),
            ));
        }

        if let Some(parent) = archive.parent()
            && cache.canonical(parent)? != parent
        {
            return Err(CoreError::Planning(format!(
                "Archive parent contains a symbolic link: {}",
                parent.display()
            )));
        }

        match fs::symlink_metadata(archive) {
            Ok(_) => {
                return Err(CoreError::Planning(format!(
                    "Archive already exists: {}",
                    archive.display()
                )));
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => return Err(CoreError::io(archive, err)),
        }
    }

    let mut destinations = HashSet::with_capacity(jobs.len());

    for job in jobs {
        if let Some(parent) = job.output.parent()
            && cache.canonical(parent)? != parent
        {
            return Err(CoreError::Planning(format!(
                "Output parent contains a symbolic link: {}",
                parent.display()
            )));
        }

        let dest_canonical = cache.canonical(&job.output)?;
        if path_key_case_insensitive(&dest_canonical) == path_key_case_insensitive(&job.source) {
            return Err(CoreError::Planning(
                "Output would replace an original image. Choose another output directory or format."
                    .to_owned(),
            ));
        }

        let dest_key = path_key_case_insensitive(&job.output);
        if !destinations.insert(dest_key) {
            return Err(CoreError::Planning(
                "Multiple inputs map to the same output. Rename conflicting source files."
                    .to_owned(),
            ));
        }
    }

    Ok(())
}
