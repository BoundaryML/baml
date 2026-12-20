//! The merged crate of a build, kept from one port to the next.
//!
//! Which crates are translated, and what merging their translations and
//! leaving out what the port does not reach gives, follow from this program,
//! from the units of the build, from what the port covers and from the
//! translations themselves. So the merged crate is kept beside the
//! translations with a hash of all of those, and a port that finds the hash
//! to be what it would be now reads that crate and none of the translations.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use charon_lib::export::CrateData;
use charon_lib::options::SerializationFormat;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::content;
use crate::units::Unit;

const RECORD_EXTENSION: &str = ".merged.json";
const CRATE_EXTENSION: &str = ".merged.postcard";

/// How many merged crates a directory keeps: those of the things the latest
/// ports covered.
const MOST: usize = 4;

/// A translation a merged crate is of: the number of its unit, the stem of
/// its file, and a hash of the file.
pub(crate) type Part = (usize, String, String);

/// Where the merged crates of a build are kept.
pub(crate) struct Kept {
    dir: PathBuf,
    /// Names the files of the ports that cover what this one does: one
    /// merged crate is kept for each thing to cover.
    covered: String,
    /// What a merged crate follows from besides the translations.
    given: Vec<u8>,
}

/// What a kept merged crate is of.
#[derive(Serialize, Deserialize)]
struct Record {
    /// The unit and the file stem of each translation.
    parts: Vec<(usize, String)>,
    /// The depth the translations give each unit.
    depths: Vec<Option<usize>>,
    /// See [`Kept::key`].
    key: String,
}

impl Kept {
    /// The merged crates kept in `dir` for ports that cover `covers` of a
    /// build of `units`, which have the depths no translation has a say in.
    pub(crate) fn new(dir: &Path, covers: &impl Serialize, units: &[Unit]) -> Result<Kept> {
        let covers = serde_json::to_vec(covers)?;
        let mut covered = content::Parts::default();
        covered.add(&covers);
        let mut given = content::of_porter()?.to_le_bytes().to_vec();
        given.extend(covers);
        given.extend(serde_json::to_vec(units)?);
        Ok(Kept {
            dir: dir.to_owned(),
            covered: covered.hex(),
            given,
        })
    }

    /// What tells the merged crate of `parts`, which give the units `depths`,
    /// from every other.
    fn key(&self, parts: &[Part], depths: &[Option<usize>]) -> Result<String> {
        let mut key = content::Parts::default();
        key.add(&self.given)
            .add(&serde_json::to_vec(&(parts, depths))?);
        Ok(key.hex())
    }

    fn record(&self) -> PathBuf {
        self.dir.join(format!("{}{RECORD_EXTENSION}", self.covered))
    }

    fn merged(&self, key: &str) -> PathBuf {
        let name = format!("{}-{key}{CRATE_EXTENSION}", self.covered);
        self.dir.join(name)
    }

    /// The file of the merged crate that is kept, and the depths of the
    /// units, if the crate is of the translations a port would read now:
    /// `current` gives the file stem of the translation of a unit.
    pub(crate) fn find(
        &self,
        current: &dyn Fn(usize) -> Option<String>,
        file: &(dyn Fn(&str) -> PathBuf + Sync),
    ) -> Result<Option<(PathBuf, Vec<Option<usize>>)>> {
        let Ok(record) = std::fs::read(self.record()) else {
            return Ok(None);
        };
        // A record another version of this program wrote may not parse.
        let Ok(record) = serde_json::from_slice::<Record>(&record) else {
            return Ok(None);
        };
        if (record.parts.iter()).any(|(unit, stem)| current(*unit).as_ref() != Some(stem)) {
            return Ok(None);
        }
        let hashed = |(unit, stem): &(usize, String)| -> Result<Option<Part>> {
            let file = file(stem);
            if !file.is_file() {
                return Ok(None);
            }
            Ok(Some((*unit, stem.clone(), hash(&file)?)))
        };
        let parts: Result<Option<Vec<Part>>> = record.parts.par_iter().map(hashed).collect();
        let Some(parts) = parts? else {
            return Ok(None);
        };
        let merged = self.merged(&record.key);
        if self.key(&parts, &record.depths)? != record.key || !merged.is_file() {
            return Ok(None);
        }
        // Its time tells how lately a port covered this.
        let used = std::fs::File::options().write(true).open(&merged)?;
        used.set_modified(std::time::SystemTime::now())?;
        Ok(Some((merged, record.depths)))
    }

    /// Keeps `merged`, the merged crate of `parts`, which give the units
    /// `depths`, in place of the one kept for what this port covers.
    pub(crate) fn keep(
        &self,
        merged: &CrateData,
        parts: &[Part],
        depths: Vec<Option<usize>>,
    ) -> Result<()> {
        let key = self.key(parts, &depths)?;
        let file = self.merged(&key);
        // A file is whole once it has its name.
        let unnamed = self.dir.join(format!("{}.merged.tmp", self.covered));
        merged
            .serialize_to_files(vec![(unnamed.clone(), SerializationFormat::Postcard)], true)
            .map_err(|()| anyhow::anyhow!("writing {}", unnamed.display()))?;
        std::fs::rename(&unnamed, &file)?;
        let record = Record {
            parts: (parts.iter())
                .map(|(unit, stem, _)| (*unit, stem.clone()))
                .collect(),
            depths,
            key,
        };
        std::fs::write(&unnamed, serde_json::to_vec(&record)?)?;
        std::fs::rename(&unnamed, self.record())?;
        let mut others = vec![];
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some((covered, _)) = (name.strip_suffix(CRATE_EXTENSION))
                .and_then(|covered_and_key| covered_and_key.split_once('-'))
            else {
                continue;
            };
            if covered != self.covered {
                let record = self.dir.join(format!("{covered}{RECORD_EXTENSION}"));
                others.push((entry.metadata()?.modified()?, entry.path(), record));
            } else if entry.path() != file {
                std::fs::remove_file(entry.path())?;
            }
        }
        others.sort();
        for (_, merged, record) in others.iter().rev().skip(MOST - 1) {
            std::fs::remove_file(merged)?;
            if record.exists() {
                std::fs::remove_file(record)?;
            }
        }
        Ok(())
    }
}

/// The hash of a translation that a [`Part`] has.
pub(crate) fn hash(file: &Path) -> Result<String> {
    Ok(format!("{:032x}", content::of_file(file)?))
}

/// Reads the merged crate kept in `file`.
pub(crate) fn read(file: &Path) -> Result<CrateData> {
    CrateData::deserialize_from_file(file, SerializationFormat::Postcard)
        .with_context(|| format!("reading {}", file.display()))
}
