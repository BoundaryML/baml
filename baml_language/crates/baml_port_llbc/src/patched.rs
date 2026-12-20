//! The patched copies of a build's packages, kept from one port to the next.
//!
//! A copy and what its walk found follow from this program, from the files
//! of the package and from how the build compiles it. So what the walk
//! found is kept beside the copies with a hash of all of those, and a port
//! that finds the hash to be what it would be now leaves the copy as it is:
//! its files and directories keep their times, which Cargo goes by.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::content;
use crate::patch::Walked;

/// The directory, among the copies, of what is kept of each.
const DIR: &str = ".kept";

/// What is kept of the copies in one directory.
pub(crate) struct Kept {
    /// The port's output directory.
    out: PathBuf,
    copies: PathBuf,
    /// What every copy follows from.
    given: Vec<u8>,
}

/// What is kept of a copy.
#[derive(Serialize, Deserialize)]
struct Record {
    /// See [`Kept::key`].
    key: String,
    walked: Walked,
    /// The files that a port changes after the patch, as the patch left
    /// them.
    patched: BTreeMap<PathBuf, String>,
}

impl Kept {
    /// What is kept of the copies in the directory `copies` of the output
    /// `out`, which all follow from `given`.
    pub(crate) fn new(out: &Path, copies: &str, given: &impl Serialize) -> Result<Kept> {
        let copies = out.join(copies);
        std::fs::create_dir_all(copies.join(DIR))?;
        let mut all = content::of_porter()?.to_le_bytes().to_vec();
        all.extend(copies.as_os_str().as_encoded_bytes());
        all.extend(serde_json::to_vec(given)?);
        Ok(Kept {
            out: out.to_owned(),
            copies,
            given: all,
        })
    }

    /// What tells a copy of the package whose files hash to `files`, which
    /// the build compiles as `given` says, from every other.
    pub(crate) fn key(&self, files: &content::Parts, given: &[u8]) -> String {
        let mut key = content::Parts::default();
        key.add(&self.given).add(files.hex().as_bytes()).add(given);
        key.hex()
    }

    fn record(&self, copy: &Path) -> PathBuf {
        let mut name = copy.file_name().map(OsString::from).unwrap_or_default();
        name.push(".json");
        self.copies.join(DIR).join(name)
    }

    /// What the walk of `copy`, one of the copies, found: what is kept of
    /// it when that is for `key`, and what `make`, which makes the copy,
    /// gives if not.
    pub(crate) fn copy(
        &self,
        copy: &Path,
        key: &str,
        make: impl FnOnce() -> Result<Walked>,
    ) -> Result<Walked> {
        let record = self.record(copy);
        // A record another version of this program wrote may not parse.
        let kept = std::fs::read(&record)
            .ok()
            .and_then(|kept| serde_json::from_slice::<Record>(&kept).ok())
            .filter(|kept| kept.key == key && copy.is_dir());
        if let Some(kept) = kept {
            for (file, patched) in &kept.patched {
                let now = std::fs::read(file).ok();
                if now.as_deref() != Some(patched.as_bytes()) {
                    std::fs::write(file, patched)
                        .with_context(|| format!("writing {}", file.display()))?;
                }
            }
            return Ok(kept.walked);
        }
        // What is kept is of a whole copy.
        if record.exists() {
            std::fs::remove_file(&record)?;
        }
        let walked = make()?;
        let patched = (walked.changed_later(&self.out).into_iter())
            .map(|file| {
                let patched = std::fs::read_to_string(&file)
                    .with_context(|| format!("reading {}", file.display()))?;
                Ok((file, patched))
            })
            .collect::<Result<_>>()?;
        let kept = Record {
            key: key.to_owned(),
            walked,
            patched,
        };
        std::fs::write(&record, serde_json::to_vec(&kept)?)?;
        Ok(kept.walked)
    }

    /// Removes the copies that are not named one of `names`, with what is
    /// kept of them.
    pub(crate) fn only(&self, names: &BTreeSet<OsString>) -> Result<()> {
        for entry in std::fs::read_dir(&self.copies)? {
            let entry = entry?;
            if entry.file_name() == DIR || names.contains(&entry.file_name()) {
                continue;
            }
            let record = self.record(&entry.path());
            if record.exists() {
                std::fs::remove_file(record)?;
            }
            if entry.file_type()?.is_dir() {
                std::fs::remove_dir_all(entry.path())?;
            } else {
                std::fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::{Krate, Sources};

    #[test]
    fn a_copy_is_made_once_for_a_key() {
        let out = tempfile::tempdir().unwrap();
        let out = out.path();
        let kept = Kept::new(out, "rust", &()).unwrap();
        let copy = out.join("rust/a");
        let manifest = copy.join("Cargo.toml");
        let made = std::cell::Cell::new(0);
        let make = || {
            made.set(made.get() + 1);
            std::fs::create_dir_all(&copy)?;
            std::fs::write(&manifest, "[package]\n")?;
            let mut sources = Sources::default();
            let krate = Krate {
                name: "a".into(),
                package: "a".into(),
                version: "0.1.0".into(),
                path: "rust/a".into(),
                member: false,
                selected: false,
                depth: None,
                features: vec![],
                externs: BTreeMap::new(),
                git: None,
            };
            sources.crates.insert("a".into(), krate);
            Ok(Walked::from(sources))
        };
        kept.copy(&copy, "one", make).unwrap();

        // The port gives the manifest the crates its outlines name.
        std::fs::write(&manifest, "[package]\n[dependencies]\n").unwrap();
        let walked = kept.copy(&copy, "one", make).unwrap();
        assert_eq!(made.get(), 1);
        assert_eq!(
            walked.changed_later(out),
            BTreeSet::from([manifest.clone()])
        );
        assert_eq!(std::fs::read_to_string(&manifest).unwrap(), "[package]\n");

        kept.copy(&copy, "other", make).unwrap();
        assert_eq!(made.get(), 2);

        std::fs::remove_dir_all(&copy).unwrap();
        kept.copy(&copy, "other", make).unwrap();
        assert_eq!(made.get(), 3);

        kept.only(&BTreeSet::new()).unwrap();
        assert!(!copy.exists() && !kept.record(&copy).exists());
    }
}
