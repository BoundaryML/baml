//! Where the source of a locked package is on this machine.
//!
//! ```text
//! <BAML home>/packages/
//!   sources/<organization>/<name>/<version>/<sha256>/    one version's files, as published
//!     baml.toml
//!     baml_src/...
//! ```
//!
//! A version's folder is named by the digest of its archive as well as by its version, so the
//! folder a lockfile leads to holds the bytes the lockfile names and no others: a registry
//! that served something else for the version would fill a different folder.
//!
//! A folder is there whole or not at all. A source is unpacked beside its folder and moved into
//! place, so a reader never finds half of one, and two writers of the same version leave one.
//! Nothing in a folder is changed after that.

use std::path::{Path, PathBuf};

use barn_core::{PackageKey, Sha256Digest};

use crate::PackageId;

/// The store at one folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    root: PathBuf,
}

/// The folder of sources in a store.
const SOURCES: &str = "sources";

impl Store {
    /// The store of the BAML home `home`.
    pub fn in_home(home: &Path) -> Self {
        Self {
            root: home.join("packages"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where the source of `id` is unpacked, if its archive is `archive`. Nothing may be there.
    pub fn folder(&self, id: &PackageId, archive: &Sha256Digest) -> PathBuf {
        let PackageKey { org, name } = &id.package;
        (self
            .root
            .join(SOURCES)
            .join(org.as_str())
            .join(name.as_str()))
        .join(id.version.to_string())
        .join(archive.to_string())
    }

    /// Which version's source `folder` is, if it is one of this store's.
    pub fn holds(&self, folder: &Path) -> Option<(PackageId, Sha256Digest)> {
        let mut parts =
            (folder.strip_prefix(self.root.join(SOURCES)).ok()?.iter()).map(|part| part.to_str());
        let (org, name, version, archive) = (
            parts.next()??,
            parts.next()??,
            parts.next()??,
            parts.next()??,
        );
        if parts.next().is_some() {
            return None;
        }
        let id = PackageId {
            package: crate::package_key(&format!("{org}/{name}"))?,
            version: version.parse().ok()?,
        };
        Some((id, archive.parse().ok()?))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod unpack {
    use std::{fs, io, path::PathBuf};

    use barn_core::{Sha256Digest, SourceTree};

    use super::Store;
    use crate::PackageId;

    impl Store {
        /// Unpacks `source`, the files of the archive `archive` of `id`, and returns their
        /// folder. A folder that is there already is left as it is.
        pub fn unpack(
            &self,
            id: &PackageId,
            archive: &Sha256Digest,
            source: &SourceTree,
        ) -> io::Result<PathBuf> {
            let folder = self.folder(id, archive);
            if folder.is_dir() {
                return Ok(folder);
            }
            let parent = folder
                .parent()
                .expect("a version's folder is in its version's");
            fs::create_dir_all(parent)?;
            // Beside the folder, so that the move is within one filesystem.
            let unpacked = tempfile::Builder::new()
                .prefix(".unpacking-")
                .tempdir_in(parent)?;
            for (path, bytes) in source.files() {
                // A source path is relative, has no `..` and names no link, so it stays inside.
                let file = unpacked.path().join(path.as_str());
                fs::create_dir_all(file.parent().expect("a file is in a folder"))?;
                fs::write(file, bytes)?;
            }
            match fs::rename(unpacked.path(), &folder) {
                Ok(()) => {
                    // It is the version's folder now, and not this handle's to delete.
                    let _ = unpacked.keep();
                    Ok(folder)
                }
                // Another process unpacked the same archive first.
                Err(_) if folder.is_dir() => Ok(folder),
                Err(error) => Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use barn_core::SourceTree;

    use super::*;
    use crate::id;

    fn digest(byte: &str) -> Sha256Digest {
        byte.repeat(32).parse().unwrap()
    }

    #[test]
    fn a_folder_says_which_version_it_holds() {
        let store = Store::in_home(Path::new("/home/.baml"));
        let (one, archive) = (id("boundary/http_client 2.1.3-rc.1"), digest("ab"));
        let folder = store.folder(&one, &archive);
        assert_eq!(
            folder,
            Path::new("/home/.baml/packages/sources/boundary/http_client/2.1.3-rc.1")
                .join("ab".repeat(32))
        );
        assert_eq!(store.holds(&folder), Some((one, archive)));
        for other in [
            folder.join("baml_src"),
            folder.parent().unwrap().to_path_buf(),
            PathBuf::from("/home/project"),
            PathBuf::from("/home/.baml/packages/sources/Boundary/http_client/2.1.3")
                .join("ab".repeat(32)),
        ] {
            assert_eq!(store.holds(&other), None, "{}", other.display());
        }
    }

    #[test]
    fn a_source_is_unpacked_once() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let manifest = "[package]\norganization = \"boundary\"\nname = \"json\"\nversion = \"1.4.0\"\npublish = true\n";
        let file = |path: &str, text: &str| (path.parse().unwrap(), text.as_bytes().to_vec());
        let source = SourceTree::from_files(vec![
            file("baml.toml", manifest),
            file("baml_src/nested/main.baml", "// main\n"),
        ])
        .unwrap();
        let (one, archive) = (id("boundary/json 1.4.0"), digest("cd"));
        let folder = store.unpack(&one, &archive, &source).unwrap();
        assert_eq!(folder, store.folder(&one, &archive));
        assert_eq!(
            std::fs::read_to_string(folder.join("baml.toml")).unwrap(),
            manifest
        );
        assert_eq!(
            std::fs::read_to_string(folder.join("baml_src/nested/main.baml")).unwrap(),
            "// main\n"
        );
        // Unpacking again changes nothing and leaves nothing beside the folder.
        std::fs::write(folder.join("marker"), "").unwrap();
        assert_eq!(store.unpack(&one, &archive, &source).unwrap(), folder);
        assert!(folder.join("marker").is_file());
        let beside: Vec<_> = std::fs::read_dir(folder.parent().unwrap())
            .unwrap()
            .collect();
        assert_eq!(beside.len(), 1);
    }
}
