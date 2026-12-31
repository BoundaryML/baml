//! Finds the paths a pattern matches, over whichever filesystem is in use.

use std::path::{Path, PathBuf};

use std_rawfs::{DirEntry, Error, FileKind, Fs, Result};

use crate::{GlobPattern, ScanConfig};

/// A folder being listed.
struct Frame {
    path: PathBuf,
    /// Relative to the root and ending with `/`; empty for the root.
    rel: String,
    /// Without symlinks. Only known when following them.
    real: Option<PathBuf>,
    entries: std::vec::IntoIter<DirEntry>,
}

struct Walker {
    fs: Fs,
    /// Whether paths can contain `\` separators, which results never do.
    windows: bool,
}

fn walk_error(e: Error, path: &Path) -> Error {
    e.context(format_args!("Walk error: {}", path.to_string_lossy()))
}

/// `e` is why `path` could not be followed, which is only an error if asked for.
fn broken_symlink(e: Error, path: &Path, cfg: &ScanConfig) -> Result<()> {
    if cfg.throw_on_broken {
        let path = path.to_string_lossy();
        return Err(e.context(format_args!("Broken symlink: {path}")));
    }
    Ok(())
}

impl Walker {
    fn with_slashes(&self, path: &Path) -> String {
        let path = path.to_string_lossy();
        if self.windows {
            path.replace('\\', "/")
        } else {
            path.into_owned()
        }
    }

    async fn list(&self, path: PathBuf, rel: String, real: Option<PathBuf>) -> Result<Frame> {
        let mut entries = self
            .fs
            .read_dir(&path)
            .await
            .map_err(|e| walk_error(e, &path))?;
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(Frame {
            path,
            rel,
            real,
            entries: entries.into_iter(),
        })
    }

    async fn real_path(&self, path: &Path) -> Result<PathBuf> {
        let real = self
            .fs
            .canonicalize(path)
            .await
            .map_err(|e| walk_error(e, path))?;
        Ok(if self.windows {
            self.with_slashes(&real).into()
        } else {
            real
        })
    }
}

/// Lists folders depth first, with the names in each folder in sorted order.
pub(crate) async fn walk(fs: Fs, pattern: &GlobPattern, cfg: &ScanConfig) -> Result<Vec<String>> {
    let root = fs
        .absolute(&cfg.cwd)
        .await
        .map_err(|e| e.context("Failed to get cwd"))?;
    let windows = fs.is_windows(&root.to_string_lossy()).await?;
    let walker = Walker { fs, windows };
    let fs = &walker.fs;

    match fs.stat(&root, true).await {
        Ok(stat) if stat.kind == FileKind::Dir => {}
        Ok(_) => return Ok(Vec::new()),
        Err(e) if e.is_not_found() && fs.stat(&root, false).await.is_ok() => {
            broken_symlink(e, &root, cfg)?;
            return Ok(Vec::new());
        }
        Err(e) => return Err(walk_error(e, &root)),
    }
    let real = if cfg.follow_symlinks {
        Some(walker.real_path(&root).await?)
    } else {
        None
    };

    let mut results = Vec::new();
    // The folders above the current one, which a symlink must not lead back to.
    let mut stack = vec![walker.list(root, String::new(), real).await?];
    while let Some(frame) = stack.last_mut() {
        let Some(DirEntry { name, mut kind }) = frame.entries.next() else {
            stack.pop();
            continue;
        };
        let text = name.to_string_lossy();
        if !cfg.dot && text.starts_with('.') {
            continue;
        }
        let path = frame.path.join(&name);
        let mut rel = format!("{}{text}", frame.rel);
        let mut real = frame.real.as_ref().map(|parent| parent.join(&name));

        if kind == FileKind::Symlink && cfg.follow_symlinks {
            kind = match fs.stat(&path, true).await {
                Ok(stat) => stat.kind,
                Err(e) if e.is_not_found() => {
                    broken_symlink(e, &path, cfg)?;
                    continue;
                }
                Err(e) => return Err(walk_error(e, &path)),
            };
            if kind == FileKind::Dir {
                let target = walker.real_path(&path).await?;
                if stack
                    .iter()
                    .any(|frame| frame.real.as_ref() == Some(&target))
                {
                    let e = Error::other("symbolic link points to a folder that contains it");
                    return Err(walk_error(e, &path));
                }
                real = Some(target);
            }
        }

        if kind == FileKind::File || !cfg.only_files {
            let abs = walker.with_slashes(&path);
            if pattern.is_match_entry(&rel, &abs) {
                results.push(if cfg.absolute { abs } else { rel.clone() });
            }
        }
        if kind == FileKind::Dir {
            rel.push('/');
            stack.push(walker.list(path, rel, real).await?);
        }
    }
    Ok(results)
}
