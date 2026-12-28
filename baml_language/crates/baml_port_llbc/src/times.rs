//! The modification times of the Rust sources a port writes.
//!
//! A port writes its bindings anew, and the copies of the sources it makes
//! again, and Cargo takes a file with a new time for a changed one: the check
//! of the bindings would then compile every crate again. A file written with
//! the content it had before the port keeps the time it had.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::{Context as _, Result};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::content;

/// The directories of a port's output that hold Rust sources.
const ROOTS: [&str; 2] = ["rust", "baml_src"];
/// What Cargo builds into, which is not a source.
const BUILT: &str = "target";

/// The content and time of each source file before the port wrote any.
pub(crate) struct Times {
    out: PathBuf,
    /// A hash of what each file held, and its time.
    was: FxHashMap<PathBuf, (u128, SystemTime)>,
}

impl Times {
    /// The sources under the output `out`, as they are now.
    pub(crate) fn of(out: &Path) -> Result<Self> {
        let was = sources(out)?
            .into_par_iter()
            .map(|file| {
                let time = std::fs::metadata(&file)?.modified()?;
                Ok((content::of_file(&file)?, time)).map(|at| (file, at))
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
            // A file that still has its time was not written.
            if std::fs::metadata(&file)?.modified()? == *time {
                return Ok(());
            }
            if content::of_file(&file)? == *was {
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
