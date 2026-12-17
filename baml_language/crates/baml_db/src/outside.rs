//! Tells the packages of a project from those outside it.

use std::path::{Component, Path, PathBuf};

use baml_base::{SourceRoot, SourceRootKind};
use sha2::{Digest as _, Sha256};

use crate::{canonicalize_lossy, project_resolution::BAML_WORKSPACE_TOML};

/// The top of the workspace that the package at `root` is in, or its folder.
/// Without links.
pub fn home_of(db: &dyn baml_compiler2_hir::Db, root: SourceRoot) -> PathBuf {
    home_of_folder(root.path(db))
}

/// [`home_of`] for the folder of a package.
#[must_use]
pub fn home_of_folder(dir: &Path) -> PathBuf {
    let dir = real(dir);
    let top = dir
        .ancestors()
        .find(|folder| folder.join(BAML_WORKSPACE_TOML).is_file());
    top.unwrap_or(&dir).to_path_buf()
}

fn real(path: &Path) -> PathBuf {
    canonicalize_lossy(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()))
}

/// What tells `package` from another one with the same name in one program.
/// `None` for BAML's own packages and those of the project at `home`, where no
/// two have the same name.
///
/// Comes from the path between the two, so it is the same on every machine that
/// has them in the same places.
pub fn outside_suffix(
    db: &dyn baml_compiler2_hir::Db,
    home: &Path,
    package: SourceRoot,
) -> Option<String> {
    if package.kind(db) == SourceRootKind::Stdlib {
        return None;
    }
    outside_suffix_of_folder(home, package.path(db))
}

/// [`outside_suffix`] for the folder of a package.
#[must_use]
pub fn outside_suffix_of_folder(home: &Path, dir: &Path) -> Option<String> {
    let home = real(home);
    if home_of_folder(dir) == home {
        return None;
    }
    let mut hash = Sha256::new();
    for part in relative(&home, &real(dir)).components() {
        hash.update(part.as_os_str().as_encoded_bytes());
        hash.update([0]);
    }
    Some(hex::encode(&hash.finalize()[..8]))
}

/// The path from the folder `from` to `to`, which are both absolute.
#[must_use]
pub fn relative(from: &Path, to: &Path) -> PathBuf {
    let shared = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    if shared == 0 {
        // Another drive on Windows.
        return to.to_path_buf();
    }
    let up = from.components().skip(shared).map(|_| Component::ParentDir);
    up.chain(to.components().skip(shared)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_path_goes_up_and_down() {
        let path = |from, to| relative(Path::new(from), Path::new(to));
        assert_eq!(path("/a/.baml/rust/x", "/a"), Path::new("../../.."));
        assert_eq!(path("/a", "/a/packages/auth"), Path::new("packages/auth"));
        assert_eq!(path("/a/b", "/a/c/d"), Path::new("../c/d"));
    }
}
