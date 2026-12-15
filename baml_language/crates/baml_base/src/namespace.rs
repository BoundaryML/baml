//! Which namespace a file belongs to.

use std::path::{Component, Path};

use crate::Name;

/// Whether a folder of this name only organizes files: its files belong to
/// the namespace around it.
pub fn is_transparent_folder(name: &str) -> bool {
    name.starts_with('_')
}

/// The namespace of the file at `relative` to its package's source folder: the
/// names of the folders it is in, outermost first, without those that start
/// with `_`. The file's own name never counts.
pub fn namespace_path(relative: &Path) -> Vec<Name> {
    folder_names(relative)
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
