//! The modification times of the Rust sources a port writes.
//!
//! A port writes its copies of the sources and its bindings anew, and Cargo
//! takes a file with a new time for a changed one: the check of the bindings
//! would then compile every crate again. A file written with the content it
//! had before the port keeps the time it had.

use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context as _, Result};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// The directories of a port's output that hold Rust sources.
const ROOTS: [&str; 2] = ["rust", "baml_native"];
/// What Cargo builds into, which is not a source.
const BUILT: &str = "target";

/// What a file held: its length and a hash of its content.
type Held = (u64, u64);

/// The content and time of each source file before the port wrote any.
pub(crate) struct Times {
    out: PathBuf,
    was: FxHashMap<PathBuf, (Held, SystemTime)>,
}

impl Times {
    /// The sources under the output `out`, as they are now.
    pub(crate) fn of(out: &Path) -> Result<Self> {
        let was = sources(out)?
            .into_par_iter()
            .map(|file| {
                let time = std::fs::metadata(&file)?.modified()?;
                Ok((held(&file)?, time)).map(|at| (file, at))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            out: out.to_owned(),
            was,
        })
    }

    /// The output these are the sources of.
    pub(crate) fn out(&self) -> &Path {
        &self.out
    }

    /// Gives each source the port left as it was the time it had.
    pub(crate) fn keep(&self) -> Result<()> {
        sources(&self.out)?.into_par_iter().try_for_each(|file| {
            let Some((was, time)) = self.was.get(&file) else {
                return Ok(());
            };
            if held(&file)? == *was {
                std::fs::File::options()
                    .write(true)
                    .open(&file)
                    .and_then(|f| f.set_modified(*time))
                    .with_context(|| format!("keeping the time of {}", file.display()))?;
            }
            Ok(())
        })
    }
}

fn held(file: &Path) -> Result<Held> {
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    let mut hasher = std::hash::DefaultHasher::new();
    bytes.hash(&mut hasher);
    Ok((bytes.len() as u64, hasher.finish()))
}

fn sources(out: &Path) -> Result<Vec<PathBuf>> {
    let mut files = vec![];
    for root in ROOTS {
        let root = out.join(root);
        if root.is_dir() {
            walk(&root, &mut files)?;
        }
    }
    Ok(files)
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() && entry.file_name() != BUILT {
            walk(&entry.path(), files)?;
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    Ok(())
}
