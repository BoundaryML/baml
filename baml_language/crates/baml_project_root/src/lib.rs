//! BAML project root discovery.

use std::{
    io,
    path::{Path, PathBuf},
};

pub const BAML_TOML: &str = "baml.toml";
pub const BAML_WORKSPACE_TOML: &str = "baml.workspace.toml";
pub const BAML_SRC_DIR: &str = "baml_src";

/// Resolve the path that project discovery should start from.
///
/// When `from` is omitted, discovery starts at the current directory.
pub fn resolve_project_search_start(from: Option<&Path>) -> io::Result<PathBuf> {
    match from {
        Some(from) => std::fs::canonicalize(from),
        None => std::env::current_dir(),
    }
}

/// Convert a search start path into the directory whose ancestors should be
/// inspected.
pub fn project_search_dir(path: &Path) -> PathBuf {
    if path.is_file() {
        path.parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    } else {
        path.to_path_buf()
    }
}

/// The folder of the package that `start` is in: the nearest with a
/// `baml.toml`.
pub fn find_baml_project_root(start: &Path) -> Option<PathBuf> {
    project_search_dir(start)
        .ancestors()
        .find(|dir| dir.join(BAML_TOML).is_file())
        .map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "baml_project_root_{name}_{}_{}",
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_nearest_manifest_marks_the_project() {
        let tmp = temp_dir("nearest");
        let inner = tmp.join("packages/inner");
        let nested = inner.join("baml_src/nested");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(find_baml_project_root(&nested), None);

        fs::write(tmp.join(BAML_TOML), "").unwrap();
        assert_eq!(find_baml_project_root(&nested), Some(tmp.clone()));
        fs::write(inner.join(BAML_TOML), "").unwrap();
        assert_eq!(find_baml_project_root(&nested), Some(inner));

        let _ = fs::remove_dir_all(tmp);
    }
}
