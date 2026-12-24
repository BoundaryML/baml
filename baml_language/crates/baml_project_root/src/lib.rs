//! BAML project root discovery.

use std::{
    io,
    path::{Path, PathBuf},
};

pub const BAML_TOML: &str = "baml.toml";
/// Marks the top of a workspace.
pub const BAML_WORKSPACE_TOML: &str = "baml.workspace.toml";
/// The folder of a project that its BAML files are in. It is part of no name.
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

/// Walk `start` and its ancestors looking for a BAML project marker, stopping at
/// the filesystem root. Prefer any `baml.toml` owner over manifest-less
/// `baml_src/` markers; if no manifest is found, use the nearest directory that
/// owns a `baml_src/` child.
pub fn find_baml_project_root(start: &Path) -> Option<PathBuf> {
    let start = project_search_dir(start);
    find_baml_project_root_from_ancestors(
        start.ancestors().map(Path::to_path_buf),
        |dir| dir.join(BAML_TOML).is_file(),
        |dir| dir.join(BAML_SRC_DIR).is_dir(),
    )
}

/// The folder where baml keeps what it writes for the project at `start`, such
/// as `.baml/`: the top of the workspace it is in, or else the project's own
/// folder.
pub fn find_baml_home(start: &Path) -> Option<PathBuf> {
    project_search_dir(start)
        .ancestors()
        .find(|dir| dir.join(BAML_WORKSPACE_TOML).is_file())
        .map(Path::to_path_buf)
        .or_else(|| find_baml_project_root(start))
}

/// The directory the BAML files of the project at `project_root` are in. No
/// `.baml` file outside it belongs to the project.
pub fn project_source_root(project_root: &Path) -> PathBuf {
    project_root.join(BAML_SRC_DIR)
}

/// Shared project-root selection rule for callers that use non-`std::path`
/// filesystems, such as LSP VFS paths.
pub fn find_baml_project_root_from_ancestors<P, I, HasToml, HasBamlSrc>(
    ancestors: I,
    mut has_baml_toml: HasToml,
    mut has_baml_src_dir: HasBamlSrc,
) -> Option<P>
where
    P: Clone,
    I: IntoIterator<Item = P>,
    HasToml: FnMut(&P) -> bool,
    HasBamlSrc: FnMut(&P) -> bool,
{
    let mut nearest_baml_src_owner = None;
    for dir in ancestors {
        if has_baml_toml(&dir) {
            return Some(dir);
        }
        if nearest_baml_src_owner.is_none() && has_baml_src_dir(&dir) {
            nearest_baml_src_owner = Some(dir.clone());
        }
    }
    nearest_baml_src_owner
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

    fn valid_manifest() -> &'static str {
        "[package]\nname = \"test-project\"\n"
    }

    #[test]
    fn walks_up_from_baml_src_dir() {
        let tmp = temp_dir("walks_up_from_baml_src_dir");
        fs::write(tmp.join(BAML_TOML), valid_manifest()).unwrap();
        let src = tmp.join(BAML_SRC_DIR);
        fs::create_dir(&src).unwrap();

        assert_eq!(find_baml_project_root(&src), Some(tmp.clone()));

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn walks_up_from_nested_baml_src_dir() {
        let tmp = temp_dir("walks_up_from_nested_baml_src_dir");
        let nested = tmp.join(BAML_SRC_DIR).join("nested").join("deeper");
        fs::create_dir_all(&nested).unwrap();

        assert_eq!(find_baml_project_root(&nested), Some(tmp.clone()));

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn prefers_baml_toml_over_nearer_baml_src_marker() {
        let tmp = temp_dir("prefers_baml_toml");
        fs::write(tmp.join(BAML_TOML), valid_manifest()).unwrap();
        let nested = tmp.join("child").join(BAML_SRC_DIR).join("nested");
        fs::create_dir_all(&nested).unwrap();

        assert_eq!(find_baml_project_root(&nested), Some(tmp.clone()));

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn generic_resolver_prefers_manifest_over_nearer_baml_src() {
        let ancestors = ["child/nested", "child", ""];
        let root = find_baml_project_root_from_ancestors(
            ancestors,
            |dir| dir.is_empty(),
            |dir| *dir == "child",
        );

        assert_eq!(root, Some(""));
    }
}
