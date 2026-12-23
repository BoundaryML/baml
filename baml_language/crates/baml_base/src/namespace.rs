//! Which namespace a file belongs to.

use std::path::{Component, Path};

pub use baml_project_root::BAML_SRC_DIR;

use crate::Name;

/// Whether a folder of this name only organizes files: its files belong to
/// the namespace around it.
pub fn is_transparent_folder(name: &str) -> bool {
    name.starts_with('_')
}

/// The namespace of the file at `relative` to its package's folder: the names
/// of the folders it is in, outermost first, without those that start with
/// `_`. The file's own name never counts, and neither does the `baml_src/` a
/// project keeps its files in. Files that are not on disk may leave it out.
pub fn namespace_path(relative: &Path) -> Vec<Name> {
    folder_names(relative.strip_prefix(BAML_SRC_DIR).unwrap_or(relative))
        .into_iter()
        .filter(|name| !is_transparent_folder(name))
        .map(Name::new)
        .collect()
}

/// The folders `relative` is in, outermost first. A name that is not UTF-8
/// keeps its replacement characters, so it is never mistaken for a valid one.
pub fn folder_names(relative: &Path) -> Vec<String> {
    relative
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|component| match component {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn namespace(path: &str) -> String {
        let names = namespace_path(Path::new(path));
        names.iter().map(Name::as_str).collect::<Vec<_>>().join(".")
    }

    #[test]
    fn every_folder_is_a_namespace() {
        assert_eq!(namespace("user.baml"), "");
        assert_eq!(namespace("oauth/provider.baml"), "oauth");
        assert_eq!(namespace("oauth/github/client.baml"), "oauth.github");
    }

    #[test]
    fn the_source_folder_is_in_no_name() {
        assert_eq!(namespace("baml_src/user.baml"), "");
        assert_eq!(namespace("baml_src/oauth/_x/github/a.baml"), "oauth.github");
        assert_eq!(namespace("baml_src/baml_src/a.baml"), "baml_src");
        assert_eq!(namespace("oauth/baml_src/a.baml"), "oauth.baml_src");
    }

    #[test]
    fn underscore_folders_belong_to_the_namespace_around_them() {
        assert_eq!(namespace("_models/account.baml"), "");
        assert_eq!(namespace("oauth/_helpers/scopes.baml"), "oauth");
        assert_eq!(namespace("_a/_b/file.baml"), "");
        assert_eq!(namespace("_a/oauth/_b/github/file.baml"), "oauth.github");
    }

    #[test]
    fn a_file_name_never_counts() {
        assert_eq!(namespace("_file.baml"), "");
        assert_eq!(namespace("oauth/_file.baml"), "oauth");
    }
}
