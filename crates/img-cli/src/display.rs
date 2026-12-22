use std::path::{Component, Path, PathBuf};

/// Formats paths for people: relative to the current directory unless absolute paths were
/// asked for.
pub struct PathDisplay {
    base: Option<PathBuf>,
}

impl PathDisplay {
    pub fn new(absolute: bool) -> Self {
        // Reported paths are canonical, so the base must be too.
        let base = (!absolute)
            .then(|| std::env::current_dir().and_then(std::fs::canonicalize).ok())
            .flatten();
        Self { base }
    }

    pub fn show(&self, path: &Path) -> String {
        let absolute = path.display().to_string();
        self.base
            .as_deref()
            .and_then(|base| relative_to(base, path))
            .map(|relative| relative.display().to_string())
            // Climbing far out of the current directory can be longer than the full path.
            .filter(|relative| relative.len() < absolute.len())
            .unwrap_or(absolute)
    }
}

/// The path from `base` to `path`, or `None` when they share nothing but the root.
fn relative_to(base: &Path, path: &Path) -> Option<PathBuf> {
    let shared = base
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    let shares_directory = path
        .components()
        .take(shared)
        .any(|part| matches!(part, Component::Normal(_)));
    if !shares_directory && base.parent().is_some() {
        return None;
    }

    let climbs = base.components().skip(shared).map(|_| Component::ParentDir);
    let relative: PathBuf = climbs.chain(path.components().skip(shared)).collect();
    (!relative.as_os_str().is_empty()).then_some(relative)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn show(base: &str, path: &str) -> String {
        let display = PathDisplay {
            base: Some(PathBuf::from(base)),
        };
        display.show(Path::new(path))
    }

    #[test]
    fn shows_the_shorter_of_relative_and_absolute() {
        assert_eq!(show("/home/me/app", "/home/me/app/img/a.png"), "img/a.png");
        assert_eq!(show("/home/me/app", "/home/me/out/a.webp"), "../out/a.webp");
        assert_eq!(
            show("/home/me/app", "/home/me/app2/a.webp"),
            "../app2/a.webp"
        );
        assert_eq!(show("/home/me/app", "/tmp/a.webp"), "/tmp/a.webp");
        assert_eq!(show("/home/a/b/c/d/e", "/home/x.png"), "/home/x.png");
        assert_eq!(show("/", "/tmp/a.webp"), "tmp/a.webp");
    }

    #[test]
    fn shows_absolute_paths_when_asked() {
        let display = PathDisplay::new(true);
        let path = std::env::current_dir().unwrap().join("a.png");
        assert_eq!(display.show(&path), path.display().to_string());
    }
}
