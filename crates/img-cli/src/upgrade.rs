use std::env;
use std::fs;
use std::io::{self, Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use schemars::JsonSchema;
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;
use tempfile::NamedTempFile;
use thiserror::Error;
use zip::ZipArchive;

const DEFAULT_REPO: &str = "plagueoss/img";
const DEFAULT_API_BASE: &str = "https://api.github.com";
const CHECKSUM_ASSET_NAME: &str = "SHA256SUMS.txt";
const MAX_METADATA_BYTES: u64 = 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 100 * 1024 * 1024;
const API_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    TarGz,
    Zip,
}

impl ArchiveFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::TarGz => "tar.gz",
            Self::Zip => "zip",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TargetSpec {
    pub triple: &'static str,
    pub bin_name: &'static str,
    pub archive_format: ArchiveFormat,
}

impl TargetSpec {
    pub fn archive_stem(self, version: &str) -> String {
        format!("img-v{version}-{}", self.triple)
    }

    pub fn archive_name(self, version: &str) -> String {
        format!(
            "{}.{}",
            self.archive_stem(version),
            self.archive_format.extension()
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum UpgradeStatus {
    UpToDate,
    UpdateAvailable,
    Upgraded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UpgradeReport {
    pub status: UpgradeStatus,
    pub current_version: String,
    pub target_version: String,
    pub target: String,
    pub binary_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub download_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone)]
pub struct UpgradeOptions {
    pub requested_version: Option<String>,
    pub check_only: bool,
    pub force: bool,
}

#[derive(Debug, Error)]
pub enum UpgradeError {
    #[error(
        "Prebuilt binaries are not available for {os}/{arch} ({env}). Download or build from source at https://github.com/{DEFAULT_REPO}/releases."
    )]
    UnsupportedPlatform {
        os: &'static str,
        arch: &'static str,
        env: &'static str,
    },

    #[error("Invalid version '{0}': {1}")]
    InvalidVersion(String, String),

    #[error("Failed to determine current executable path: {0}")]
    CurrentExe(io::Error),

    #[error("{0}")]
    Http(String),

    #[error("Release v{version} does not include an asset for {target} (expected '{asset}').")]
    MissingAsset {
        version: String,
        target: String,
        asset: String,
    },

    #[error("Release v{version} is missing '{CHECKSUM_ASSET_NAME}' for integrity verification.")]
    MissingChecksumAsset { version: String },

    #[error("'{CHECKSUM_ASSET_NAME}' does not contain a SHA-256 entry for '{filename}'.")]
    MissingChecksumEntry { filename: String },

    #[error("Invalid SHA-256 digest for '{filename}' in '{CHECKSUM_ASSET_NAME}'.")]
    InvalidChecksumEntry { filename: String },

    #[error(
        "SHA-256 checksum mismatch for '{filename}': expected {expected}, got {actual}. Aborting upgrade."
    )]
    ChecksumMismatch {
        filename: String,
        expected: String,
        actual: String,
    },

    #[error("Failed to extract '{bin_name}' from '{archive}': {reason}")]
    ArchiveExtract {
        archive: String,
        bin_name: String,
        reason: String,
    },

    #[error("Failed to replace binary at '{path}': {reason}")]
    ReplaceBinary { path: PathBuf, reason: String },
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

pub fn target_for(
    os: &'static str,
    arch: &'static str,
    target_env: &'static str,
) -> Result<TargetSpec, UpgradeError> {
    match (os, arch, target_env) {
        ("linux", "x86_64", "gnu") => Ok(TargetSpec {
            triple: "x86_64-unknown-linux-gnu",
            bin_name: "img",
            archive_format: ArchiveFormat::TarGz,
        }),
        ("linux", "aarch64", "gnu") => Ok(TargetSpec {
            triple: "aarch64-unknown-linux-gnu",
            bin_name: "img",
            archive_format: ArchiveFormat::TarGz,
        }),
        ("macos", "aarch64", _) => Ok(TargetSpec {
            triple: "aarch64-apple-darwin",
            bin_name: "img",
            archive_format: ArchiveFormat::TarGz,
        }),
        ("macos", "x86_64", _) => Ok(TargetSpec {
            triple: "x86_64-apple-darwin",
            bin_name: "img",
            archive_format: ArchiveFormat::TarGz,
        }),
        ("windows", "x86_64", _) => Ok(TargetSpec {
            triple: "x86_64-pc-windows-msvc",
            bin_name: "img.exe",
            archive_format: ArchiveFormat::Zip,
        }),
        _ => Err(UpgradeError::UnsupportedPlatform {
            os,
            arch,
            env: target_env,
        }),
    }
}

pub fn current_target() -> Result<TargetSpec, UpgradeError> {
    let target_env = if cfg!(target_env = "gnu") {
        "gnu"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(target_env = "msvc") {
        "msvc"
    } else {
        ""
    };
    target_for(env::consts::OS, env::consts::ARCH, target_env)
}

pub fn parse_version(raw: &str) -> Result<Version, UpgradeError> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(stripped)
        .map_err(|err| UpgradeError::InvalidVersion(raw.to_owned(), err.to_string()))
}

fn api_base_url() -> String {
    env::var("IMG_UPGRADE_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_API_BASE.to_owned())
}

fn repo_slug() -> String {
    env::var("IMG_UPGRADE_REPO")
        .ok()
        .map(|s| s.trim().trim_matches('/').to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_owned())
}

fn github_token() -> Option<String> {
    env::var("GITHUB_TOKEN")
        .ok()
        .or_else(|| env::var("GH_TOKEN").ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn user_agent() -> String {
    format!("img/{}", env!("CARGO_PKG_VERSION"))
}

fn build_agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .build()
        .into()
}

fn format_http_error(context: &str, err: ureq::Error) -> UpgradeError {
    match err {
        ureq::Error::StatusCode(404) => {
            UpgradeError::Http(format!("{context}: not found (HTTP 404)."))
        }
        ureq::Error::StatusCode(403 | 429) => UpgradeError::Http(format!(
            "{context}: rate-limited or forbidden. Set GITHUB_TOKEN to authenticate GitHub API requests."
        )),
        ureq::Error::StatusCode(code) => {
            UpgradeError::Http(format!("{context}: server returned HTTP {code}."))
        }
        other => UpgradeError::Http(format!("{context}: {other}")),
    }
}

fn fetch_release(requested_version: Option<&Version>) -> Result<GitHubRelease, UpgradeError> {
    let base = api_base_url();
    let repo = repo_slug();
    let url = match requested_version {
        Some(version) => format!("{base}/repos/{repo}/releases/tags/v{version}"),
        None => format!("{base}/repos/{repo}/releases/latest"),
    };

    let agent = build_agent(API_TIMEOUT);
    let mut req = agent
        .get(&url)
        .header("User-Agent", &user_agent())
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");

    if url.starts_with("https://api.github.com/")
        && let Some(token) = github_token()
    {
        req = req.header("Authorization", &format!("Bearer {token}"));
    }

    let context = match requested_version {
        Some(version) => format!("Failed to fetch release v{version}"),
        None => "Failed to fetch latest release metadata".to_owned(),
    };

    let response = req.call().map_err(|err| format_http_error(&context, err))?;
    let body = response
        .into_body()
        .with_config()
        .limit(MAX_METADATA_BYTES)
        .read_to_string()
        .map_err(|err| format_http_error("Failed to read release metadata", err))?;

    serde_json::from_str(&body)
        .map_err(|err| UpgradeError::Http(format!("Failed to parse release metadata JSON: {err}")))
}

fn download_bytes(
    url: &str,
    max_bytes: u64,
    timeout: Duration,
    context: &str,
) -> Result<Vec<u8>, UpgradeError> {
    let agent = build_agent(timeout);
    let response = agent
        .get(url)
        .header("User-Agent", &user_agent())
        .call()
        .map_err(|err| format_http_error(context, err))?;

    response
        .into_body()
        .with_config()
        .limit(max_bytes)
        .read_to_vec()
        .map_err(|err| format_http_error(context, err))
}

pub fn parse_sha256sums(contents: &str, expected_filename: &str) -> Result<String, UpgradeError> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else {
            continue;
        };
        let raw_name = rest.trim();
        let without_star = raw_name.strip_prefix('*').unwrap_or(raw_name);
        let normalized_name = without_star.strip_prefix("./").unwrap_or(without_star);

        if normalized_name == expected_filename {
            if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(UpgradeError::InvalidChecksumEntry {
                    filename: expected_filename.to_owned(),
                });
            }
            return Ok(hash.to_ascii_lowercase());
        }
    }

    Err(UpgradeError::MissingChecksumEntry {
        filename: expected_filename.to_owned(),
    })
}

pub fn compute_sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn normalized_relative_path(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => normalized.push(part),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(normalized)
}

fn matches_expected_binary(entry_path: &Path, expected_stem: &str, bin_name: &str) -> bool {
    let Some(normalized) = normalized_relative_path(entry_path) else {
        return false;
    };
    let nested = Path::new(expected_stem).join(bin_name);
    normalized == nested || normalized == Path::new(bin_name)
}

pub fn extract_binary_from_tar_gz(
    archive_bytes: &[u8],
    archive_name: &str,
    expected_stem: &str,
    bin_name: &str,
    dest: &mut NamedTempFile,
) -> Result<(), UpgradeError> {
    let decoder = GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = Archive::new(decoder);

    let entries = archive
        .entries()
        .map_err(|err| UpgradeError::ArchiveExtract {
            archive: archive_name.to_owned(),
            bin_name: bin_name.to_owned(),
            reason: err.to_string(),
        })?;

    for entry_result in entries {
        let mut entry = entry_result.map_err(|err| UpgradeError::ArchiveExtract {
            archive: archive_name.to_owned(),
            bin_name: bin_name.to_owned(),
            reason: err.to_string(),
        })?;

        if !entry.header().entry_type().is_file() {
            continue;
        }

        let path = entry.path().map_err(|err| UpgradeError::ArchiveExtract {
            archive: archive_name.to_owned(),
            bin_name: bin_name.to_owned(),
            reason: err.to_string(),
        })?;

        if matches_expected_binary(&path, expected_stem, bin_name) {
            let mut limited = (&mut entry).take(MAX_ARCHIVE_BYTES + 1);
            let copied = io::copy(&mut limited, dest.as_file_mut()).map_err(|err| {
                UpgradeError::ArchiveExtract {
                    archive: archive_name.to_owned(),
                    bin_name: bin_name.to_owned(),
                    reason: err.to_string(),
                }
            })?;
            if copied > MAX_ARCHIVE_BYTES {
                return Err(UpgradeError::ArchiveExtract {
                    archive: archive_name.to_owned(),
                    bin_name: bin_name.to_owned(),
                    reason: format!(
                        "binary exceeds maximum allowed size ({MAX_ARCHIVE_BYTES} bytes)"
                    ),
                });
            }
            dest.as_file_mut()
                .flush()
                .map_err(|err| UpgradeError::ArchiveExtract {
                    archive: archive_name.to_owned(),
                    bin_name: bin_name.to_owned(),
                    reason: err.to_string(),
                })?;
            return Ok(());
        }
    }

    Err(UpgradeError::ArchiveExtract {
        archive: archive_name.to_owned(),
        bin_name: bin_name.to_owned(),
        reason: format!("expected binary '{expected_stem}/{bin_name}' not found in archive"),
    })
}

pub fn extract_binary_from_zip(
    archive_bytes: &[u8],
    archive_name: &str,
    expected_stem: &str,
    bin_name: &str,
    dest: &mut NamedTempFile,
) -> Result<(), UpgradeError> {
    let mut archive = ZipArchive::new(Cursor::new(archive_bytes)).map_err(|err| {
        UpgradeError::ArchiveExtract {
            archive: archive_name.to_owned(),
            bin_name: bin_name.to_owned(),
            reason: err.to_string(),
        }
    })?;

    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|err| UpgradeError::ArchiveExtract {
                archive: archive_name.to_owned(),
                bin_name: bin_name.to_owned(),
                reason: err.to_string(),
            })?;

        if entry.is_dir() {
            continue;
        }

        let Some(enclosed) = entry.enclosed_name() else {
            continue;
        };

        if matches_expected_binary(&enclosed, expected_stem, bin_name) {
            let mut limited = (&mut entry).take(MAX_ARCHIVE_BYTES + 1);
            let copied = io::copy(&mut limited, dest.as_file_mut()).map_err(|err| {
                UpgradeError::ArchiveExtract {
                    archive: archive_name.to_owned(),
                    bin_name: bin_name.to_owned(),
                    reason: err.to_string(),
                }
            })?;
            if copied > MAX_ARCHIVE_BYTES {
                return Err(UpgradeError::ArchiveExtract {
                    archive: archive_name.to_owned(),
                    bin_name: bin_name.to_owned(),
                    reason: format!(
                        "binary exceeds maximum allowed size ({MAX_ARCHIVE_BYTES} bytes)"
                    ),
                });
            }
            dest.as_file_mut()
                .flush()
                .map_err(|err| UpgradeError::ArchiveExtract {
                    archive: archive_name.to_owned(),
                    bin_name: bin_name.to_owned(),
                    reason: err.to_string(),
                })?;
            return Ok(());
        }
    }

    Err(UpgradeError::ArchiveExtract {
        archive: archive_name.to_owned(),
        bin_name: bin_name.to_owned(),
        reason: format!("expected binary '{expected_stem}/{bin_name}' not found in archive"),
    })
}

fn create_staging_file(binary_path: &Path) -> Result<NamedTempFile, UpgradeError> {
    if let Some(parent) = binary_path.parent()
        && let Ok(file) = NamedTempFile::new_in(parent)
    {
        return Ok(file);
    }

    NamedTempFile::new().map_err(|err| UpgradeError::ReplaceBinary {
        path: binary_path.to_path_buf(),
        reason: format!("could not create temporary file: {err}"),
    })
}

#[cfg(unix)]
fn mark_executable(path: &Path) -> Result<(), UpgradeError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).map_err(|err| {
        UpgradeError::ReplaceBinary {
            path: path.to_path_buf(),
            reason: format!("could not set executable permissions: {err}"),
        }
    })
}

#[cfg(not(unix))]
fn mark_executable(_path: &Path) -> Result<(), UpgradeError> {
    Ok(())
}

fn should_install(
    current: &Version,
    target: &Version,
    explicit_version: bool,
    force: bool,
) -> bool {
    if force {
        return true;
    }
    if explicit_version {
        target != current
    } else {
        target > current
    }
}

pub fn run_upgrade(options: &UpgradeOptions) -> Result<UpgradeReport, UpgradeError> {
    let target = current_target()?;
    let current_version = parse_version(env!("CARGO_PKG_VERSION"))?;
    let binary_path = env::current_exe().map_err(UpgradeError::CurrentExe)?;
    let binary_path = fs::canonicalize(&binary_path).unwrap_or(binary_path);

    let requested_version = options
        .requested_version
        .as_deref()
        .map(parse_version)
        .transpose()?;

    let release = fetch_release(requested_version.as_ref())?;
    let target_version = parse_version(&release.tag_name)?;
    let target_version_str = target_version.to_string();

    let archive_name = target.archive_name(&target_version_str);
    let archive_stem = target.archive_stem(&target_version_str);

    let needs_install = should_install(
        &current_version,
        &target_version,
        requested_version.is_some(),
        options.force,
    );

    if !needs_install {
        return Ok(UpgradeReport {
            status: UpgradeStatus::UpToDate,
            current_version: current_version.to_string(),
            target_version: target_version_str,
            target: target.triple.to_owned(),
            binary_path,
            download_url: None,
            sha256: None,
        });
    }

    let archive_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == archive_name)
        .ok_or_else(|| UpgradeError::MissingAsset {
            version: target_version_str.clone(),
            target: target.triple.to_owned(),
            asset: archive_name.clone(),
        })?;

    if options.check_only {
        return Ok(UpgradeReport {
            status: UpgradeStatus::UpdateAvailable,
            current_version: current_version.to_string(),
            target_version: target_version_str,
            target: target.triple.to_owned(),
            binary_path,
            download_url: Some(archive_asset.browser_download_url.clone()),
            sha256: None,
        });
    }

    let checksum_asset = release
        .assets
        .iter()
        .find(|asset| asset.name == CHECKSUM_ASSET_NAME)
        .ok_or_else(|| UpgradeError::MissingChecksumAsset {
            version: target_version_str.clone(),
        })?;

    let checksum_bytes = download_bytes(
        &checksum_asset.browser_download_url,
        MAX_METADATA_BYTES,
        API_TIMEOUT,
        "Failed to download SHA256SUMS.txt",
    )?;
    let checksum_text = String::from_utf8(checksum_bytes)
        .map_err(|err| UpgradeError::Http(format!("SHA256SUMS.txt is not valid UTF-8: {err}")))?;
    let expected_sha256 = parse_sha256sums(&checksum_text, &archive_name)?;

    let archive_bytes = download_bytes(
        &archive_asset.browser_download_url,
        MAX_ARCHIVE_BYTES,
        DOWNLOAD_TIMEOUT,
        &format!("Failed to download {archive_name}"),
    )?;

    let actual_sha256 = compute_sha256_hex(&archive_bytes);
    if actual_sha256 != expected_sha256 {
        return Err(UpgradeError::ChecksumMismatch {
            filename: archive_name,
            expected: expected_sha256,
            actual: actual_sha256,
        });
    }

    let mut staged = create_staging_file(&binary_path)?;
    match target.archive_format {
        ArchiveFormat::TarGz => extract_binary_from_tar_gz(
            &archive_bytes,
            &archive_name,
            &archive_stem,
            target.bin_name,
            &mut staged,
        )?,
        ArchiveFormat::Zip => extract_binary_from_zip(
            &archive_bytes,
            &archive_name,
            &archive_stem,
            target.bin_name,
            &mut staged,
        )?,
    }

    let staged_path = staged.into_temp_path();
    mark_executable(&staged_path)?;

    self_replace::self_replace(&staged_path).map_err(|err| {
        let reason = if err.kind() == io::ErrorKind::PermissionDenied {
            format!(
                "{err}. Try running with elevated permissions or updating via your package manager."
            )
        } else {
            err.to_string()
        };
        UpgradeError::ReplaceBinary {
            path: binary_path.clone(),
            reason,
        }
    })?;

    Ok(UpgradeReport {
        status: UpgradeStatus::Upgraded,
        current_version: current_version.to_string(),
        target_version: target_version_str,
        target: target.triple.to_owned(),
        binary_path,
        download_url: Some(archive_asset.browser_download_url.clone()),
        sha256: Some(actual_sha256),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::Builder;
    use zip::write::SimpleFileOptions;

    #[test]
    fn resolves_supported_targets_and_rejects_unsupported() {
        assert_eq!(
            target_for("linux", "x86_64", "gnu")
                .unwrap()
                .archive_name("0.4.0"),
            "img-v0.4.0-x86_64-unknown-linux-gnu.tar.gz"
        );
        assert_eq!(
            target_for("linux", "aarch64", "gnu")
                .unwrap()
                .archive_name("0.4.0"),
            "img-v0.4.0-aarch64-unknown-linux-gnu.tar.gz"
        );
        assert_eq!(
            target_for("macos", "aarch64", "")
                .unwrap()
                .archive_name("0.4.0"),
            "img-v0.4.0-aarch64-apple-darwin.tar.gz"
        );
        assert_eq!(
            target_for("macos", "x86_64", "")
                .unwrap()
                .archive_name("0.4.0"),
            "img-v0.4.0-x86_64-apple-darwin.tar.gz"
        );
        let win = target_for("windows", "x86_64", "msvc").unwrap();
        assert_eq!(
            win.archive_name("0.4.0"),
            "img-v0.4.0-x86_64-pc-windows-msvc.zip"
        );
        assert_eq!(win.bin_name, "img.exe");

        assert!(target_for("linux", "x86_64", "musl").is_err());
        assert!(target_for("freebsd", "x86_64", "").is_err());
    }

    #[test]
    fn parses_versions_with_or_without_v_prefix() {
        assert_eq!(parse_version("0.4.0").unwrap(), Version::new(0, 4, 0));
        assert_eq!(parse_version("v0.4.0").unwrap(), Version::new(0, 4, 0));
        assert_eq!(
            parse_version("V1.2.3-rc.1").unwrap(),
            Version::parse("1.2.3-rc.1").unwrap()
        );
        assert!(parse_version("not-a-version").is_err());
    }

    #[test]
    fn parses_sha256sums_entries() {
        let hash = "a".repeat(64);
        let other = "b".repeat(64);
        let sums = format!(
            "# comment\n{other}  img-v0.4.0-aarch64-apple-darwin.tar.gz\n{hash}  img-v0.4.0-x86_64-unknown-linux-gnu.tar.gz\n"
        );
        assert_eq!(
            parse_sha256sums(&sums, "img-v0.4.0-x86_64-unknown-linux-gnu.tar.gz").unwrap(),
            hash
        );

        let binary_mode = format!("{hash} *./img-v0.4.0-x86_64-pc-windows-msvc.zip\n");
        assert_eq!(
            parse_sha256sums(&binary_mode, "img-v0.4.0-x86_64-pc-windows-msvc.zip").unwrap(),
            hash
        );

        assert!(parse_sha256sums(&sums, "missing.tar.gz").is_err());
        assert!(parse_sha256sums("short  img.tar.gz\n", "img.tar.gz").is_err());
    }

    #[test]
    fn should_install_rules_handle_latest_pin_and_force() {
        let v03 = Version::new(0, 3, 0);
        let v04 = Version::new(0, 4, 0);
        let v02 = Version::new(0, 2, 0);

        assert!(should_install(&v03, &v04, false, false));
        assert!(!should_install(&v03, &v03, false, false));
        assert!(!should_install(&v03, &v02, false, false));
        assert!(should_install(&v03, &v03, false, true));

        // Explicit --version allows downgrading or upgrading, skips identical unless --force
        assert!(should_install(&v03, &v02, true, false));
        assert!(!should_install(&v03, &v03, true, false));
        assert!(should_install(&v03, &v03, true, true));
    }

    #[test]
    fn extracts_binary_from_tar_gz() {
        let mut tar_buf = Vec::new();
        {
            let encoder = GzEncoder::new(&mut tar_buf, Compression::default());
            let mut builder = Builder::new(encoder);

            let license = b"MIT";
            let mut license_header = tar::Header::new_gnu();
            license_header.set_size(license.len() as u64);
            license_header.set_mode(0o644);
            license_header.set_cksum();
            builder
                .append_data(
                    &mut license_header,
                    "img-v0.4.0-x86_64-unknown-linux-gnu/LICENSE",
                    &license[..],
                )
                .unwrap();

            let bin_bytes = b"#!/bin/sh\necho fake-img\n";
            let mut bin_header = tar::Header::new_gnu();
            bin_header.set_size(bin_bytes.len() as u64);
            bin_header.set_mode(0o755);
            bin_header.set_cksum();
            builder
                .append_data(
                    &mut bin_header,
                    "img-v0.4.0-x86_64-unknown-linux-gnu/img",
                    &bin_bytes[..],
                )
                .unwrap();

            builder.into_inner().unwrap().finish().unwrap();
        }

        let mut dest = NamedTempFile::new().unwrap();
        extract_binary_from_tar_gz(
            &tar_buf,
            "img-v0.4.0-x86_64-unknown-linux-gnu.tar.gz",
            "img-v0.4.0-x86_64-unknown-linux-gnu",
            "img",
            &mut dest,
        )
        .unwrap();

        let extracted = fs::read(dest.path()).unwrap();
        assert_eq!(extracted, b"#!/bin/sh\necho fake-img\n");
    }

    #[test]
    fn extracts_binary_from_zip() {
        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut zip_buf);
            let options = SimpleFileOptions::default();
            writer
                .start_file("img-v0.4.0-x86_64-pc-windows-msvc/LICENSE", options)
                .unwrap();
            writer.write_all(b"MIT").unwrap();

            writer
                .start_file("img-v0.4.0-x86_64-pc-windows-msvc/img.exe", options)
                .unwrap();
            writer.write_all(b"MZ-fake-windows-binary").unwrap();
            writer.finish().unwrap();
        }

        let mut dest = NamedTempFile::new().unwrap();
        extract_binary_from_zip(
            zip_buf.get_ref(),
            "img-v0.4.0-x86_64-pc-windows-msvc.zip",
            "img-v0.4.0-x86_64-pc-windows-msvc",
            "img.exe",
            &mut dest,
        )
        .unwrap();

        let extracted = fs::read(dest.path()).unwrap();
        assert_eq!(extracted, b"MZ-fake-windows-binary");
    }

    #[test]
    fn rejects_path_traversal_entries() {
        assert!(!matches_expected_binary(
            Path::new("../img"),
            "img-v0.4.0-x86_64-unknown-linux-gnu",
            "img"
        ));
        assert!(!matches_expected_binary(
            Path::new("/usr/bin/img"),
            "img-v0.4.0-x86_64-unknown-linux-gnu",
            "img"
        ));
        assert!(matches_expected_binary(
            Path::new("./img-v0.4.0-x86_64-unknown-linux-gnu/img"),
            "img-v0.4.0-x86_64-unknown-linux-gnu",
            "img"
        ));
    }
}
