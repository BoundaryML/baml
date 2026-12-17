//! Builds a set of globs, and fails on some.

use std::collections::BTreeSet;
use std::io::{BufRead, Cursor};
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub enum GlobError {
    Empty,
    Bad { glob: String, at: usize },
}

impl std::error::Error for GlobError {}

impl std::fmt::Display for GlobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GlobError::Empty => write!(f, "empty glob"),
            GlobError::Bad { glob, at } => write!(f, "bad glob {glob} at {at}"),
        }
    }
}

/// Both hold a lock, so they are handles.
pub struct GlobsBuilder {
    globs: Mutex<BTreeSet<String>>,
}

pub struct Globs {
    globs: Mutex<Vec<String>>,
}

impl GlobsBuilder {
    pub fn new() -> GlobsBuilder {
        GlobsBuilder {
            globs: Mutex::new(BTreeSet::new()),
        }
    }
    pub fn add(&mut self, glob: &str) -> Result<&mut GlobsBuilder, GlobError> {
        if let Some(at) = glob.find('[') {
            return Err(GlobError::Bad {
                glob: glob.to_string(),
                at,
            });
        }
        self.globs.lock().unwrap().insert(glob.to_string());
        Ok(self)
    }
    pub fn clear(&mut self, glob: &str) -> &mut GlobsBuilder {
        self.globs.lock().unwrap().remove(glob);
        self
    }
    pub fn build(&self) -> Result<Globs, GlobError> {
        let globs: Vec<String> = self.globs.lock().unwrap().iter().cloned().collect();
        if globs.is_empty() {
            return Err(GlobError::Empty);
        }
        Ok(Globs {
            globs: Mutex::new(globs),
        })
    }
}

impl Globs {
    pub fn empty() -> Globs {
        Globs {
            globs: Mutex::new(vec![]),
        }
    }
    pub fn len(&self) -> usize {
        self.globs.lock().unwrap().len()
    }
}

/// The globs in `text`, one on each line.
pub fn lines(text: &str) -> Result<Cursor<Vec<u8>>, GlobError> {
    if text.is_empty() {
        return Err(GlobError::Empty);
    }
    Ok(Cursor::new(text.as_bytes().to_vec()))
}

pub fn count(lines: &mut Cursor<Vec<u8>>) -> usize {
    lines.lines().count()
}

pub fn add_each(
    builder: &mut GlobsBuilder,
    lines: &mut Cursor<Vec<u8>>,
) -> Result<usize, GlobError> {
    let mut added = 0;
    for line in lines.lines() {
        builder.add(&line.unwrap_or_default())?;
        added += 1;
    }
    Ok(added)
}
