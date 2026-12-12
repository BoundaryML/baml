#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

use std::{
    collections::HashSet,
    future::Future,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
};
#[cfg(not(target_family = "wasm"))]
use std::{
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use crate::bindings::{OwnedThrow, archive::Format, errors::Io};

pub struct Natives;

/// Runs `work` off the scheduler thread. On wasm there are no threads, so the
/// work runs inline and the future is ready on first poll.
#[cfg(not(target_family = "wasm"))]
fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    BlockingFuture::spawn(work)
}

#[cfg(target_family = "wasm")]
fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    std::future::ready(work())
}

#[cfg(not(target_family = "wasm"))]
struct BlockingFuture<T> {
    state: Arc<Mutex<(Option<T>, Option<Waker>)>>,
}

#[cfg(not(target_family = "wasm"))]
impl<T: Send + 'static> BlockingFuture<T> {
    fn spawn(work: impl FnOnce() -> T + Send + 'static) -> Self {
        let state: Arc<Mutex<(Option<T>, Option<Waker>)>> = Arc::new(Mutex::new((None, None)));
        let shared = Arc::clone(&state);
        std::thread::spawn(move || {
            let result = work();
            let waker = {
                let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
                guard.0 = Some(result);
                guard.1.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
        });
        Self { state }
    }
}

#[cfg(not(target_family = "wasm"))]
impl<T> Future for BlockingFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(val) = guard.0.take() {
            Poll::Ready(val)
        } else {
            guard.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

fn io_err(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl crate::bindings::archive::Rust for Natives {
    async fn extract(
        data: Vec<u8>,
        format: Format,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        run_blocking(move || extract_to(&data, format.as_str(), &destination))
            .await
            .map_err(io_err)
    }

    async fn read_file(
        data: Vec<u8>,
        format: Format,
        name: String,
    ) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        run_blocking(move || read_archive_file(&data, format.as_str(), &name))
            .await
            .map_err(io_err)
    }

    async fn entries(data: Vec<u8>, format: Format) -> Result<Vec<String>, OwnedThrow<Io::Owned>> {
        run_blocking(move || archive_entries(&data, format.as_str()))
            .await
            .map_err(io_err)
    }
}

// The exported `extract` writes to the operating system on native targets and
// to the virtual file system on wasm. Native test builds compile both.
#[cfg(target_family = "wasm")]
use self::extract_to_vfs as extract_to;

#[cfg(not(target_family = "wasm"))]
fn extract_to(data: &[u8], suffix: &str, destination: &str) -> Result<(), String> {
    let dest = PathBuf::from(destination);
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    if std::fs::symlink_metadata(&dest)
        .map_err(|e| e.to_string())?
        .file_type()
        .is_symlink()
        || std::fs::read_dir(&dest)
            .map_err(|e| e.to_string())?
            .next()
            .is_some()
    {
        return Err("Archive destination must be an empty directory, not a symlink".to_owned());
    }
    extract_archive(data, suffix, &dest)
}

fn path_string(path: impl AsRef<Path>) -> Result<String, String> {
    path.as_ref()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "Path is not valid UTF-8".to_owned())
}

fn archive_path(path: &Path) -> Result<PathBuf, String> {
    let text = path.to_string_lossy();
    if text.contains('\\') || text.as_bytes().get(1) == Some(&b':') {
        return Err(format!("Unsafe archive path: {}", path.display()));
    }
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => result.push(part),
            Component::CurDir => {}
            _ => return Err(format!("Unsafe archive path: {}", path.display())),
        }
    }
    Ok(result)
}

fn zip_is_regular(mode: Option<u32>) -> bool {
    matches!(mode.unwrap_or(0) & 0o170_000, 0 | 0o100_000)
}

#[derive(Default)]
struct ArchivePaths {
    entries: HashSet<PathBuf>,
    files: HashSet<PathBuf>,
    directories: HashSet<PathBuf>,
}

/// Rejects duplicate names and file/directory conflicts, including implicit parents.
fn unique_archive_path(
    path: &Path,
    is_directory: bool,
    seen: &mut ArchivePaths,
) -> Result<PathBuf, String> {
    let normalized = archive_path(path)?;
    if seen.entries.contains(&normalized) {
        return Err(format!("Duplicate archive path: {}", path.display()));
    }
    if (!is_directory && seen.directories.contains(&normalized))
        || normalized
            .ancestors()
            .skip(1)
            .any(|parent| seen.files.contains(parent))
    {
        return Err(format!("Conflicting archive path: {}", path.display()));
    }
    seen.entries.insert(normalized.clone());
    if is_directory {
        seen.directories.insert(normalized.clone());
    } else {
        seen.files.insert(normalized.clone());
    }
    seen.directories
        .extend(normalized.ancestors().skip(1).map(Path::to_path_buf));
    Ok(normalized)
}

#[cfg(not(target_family = "wasm"))]
fn extract_archive(data: &[u8], format: &str, dest: &Path) -> Result<(), String> {
    let mut seen = ArchivePaths::default();
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let path = unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)?;
            let out = dest.join(path);
            if file.is_dir() {
                std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            } else if zip_is_regular(file.unix_mode()) {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut output = std::fs::File::create(&out).map_err(|e| e.to_string())?;
                std::io::copy(&mut file, &mut output).map_err(|e| e.to_string())?;
                #[cfg(unix)]
                if let Some(mode) = file.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&out, std::fs::Permissions::from_mode(mode & 0o777))
                        .map_err(|e| e.to_string())?;
                }
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let path = unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )?;
            let out = dest.join(path);
            if entry.header().entry_type().is_dir() {
                std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = out.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                entry.unpack(out).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

fn read_archive_file(data: &[u8], format: &str, name: &str) -> Result<Vec<u8>, String> {
    let wanted = archive_path(Path::new(name))?;
    let mut bytes = Vec::new();
    let mut seen = ArchivePaths::default();
    let mut found = false;
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            if unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)? == wanted
                && !file.is_dir()
                && zip_is_regular(file.unix_mode())
            {
                file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                found = true;
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            if unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )? == wanted
                && entry.header().entry_type().is_file()
            {
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                found = true;
            }
        }
    }
    if found {
        Ok(bytes)
    } else {
        Err(format!("Archive does not contain file {name}"))
    }
}

fn archive_entries(data: &[u8], format: &str) -> Result<Vec<String>, String> {
    let mut seen = ArchivePaths::default();
    let mut paths = Vec::new();
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let entry = archive.by_index(i).map_err(|e| e.to_string())?;
            let path = unique_archive_path(Path::new(entry.name()), entry.is_dir(), &mut seen)?;
            if !entry.is_dir() {
                if !zip_is_regular(entry.unix_mode()) {
                    return Err("Unsafe archive link".to_owned());
                }
                paths.push(path_string(path)?.replace('\\', "/"));
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )?;
            let kind = entry.header().entry_type();
            if kind.is_symlink() || kind.is_hard_link() {
                return Err("Unsafe archive link".to_owned());
            }
            if kind.is_file() {
                paths.push(path_string(path)?.replace('\\', "/"));
            }
        }
    }
    Ok(paths)
}

/// Extracts into the virtual file system (`baml_native_rt::vfs`), with the
/// same checks as the operating-system version. Exported on wasm; native test
/// builds call it directly.
#[cfg(any(test, target_family = "wasm"))]
fn extract_to_vfs(data: &[u8], format: &str, destination: &str) -> Result<(), String> {
    use baml_native_rt::vfs;

    let mut v = vfs::global();
    v.create_dir_all(destination).map_err(|e| e.to_string())?;
    if !v
        .read_dir(destination)
        .map_err(|e| e.to_string())?
        .is_empty()
    {
        return Err("Archive destination must be an empty directory, not a symlink".to_owned());
    }
    let dest = v.absolute(destination).map_err(|e| e.to_string())?;
    let join = |path: &Path| -> Result<String, String> {
        let rel = path_string(path)?.replace('\\', "/");
        Ok(if dest.ends_with('/') {
            format!("{dest}{rel}")
        } else {
            format!("{dest}/{rel}")
        })
    };
    let parent_of = |out: &str| out.rsplit_once('/').map(|(p, _)| p.to_owned());
    let mut seen = ArchivePaths::default();
    if format == "zip" {
        let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|e| e.to_string())?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
            let path = unique_archive_path(Path::new(file.name()), file.is_dir(), &mut seen)?;
            let out = join(&path)?;
            if file.is_dir() {
                v.create_dir_all(&out).map_err(|e| e.to_string())?;
            } else if zip_is_regular(file.unix_mode()) {
                if let Some(parent) = parent_of(&out).filter(|p| !p.is_empty()) {
                    v.create_dir_all(&parent).map_err(|e| e.to_string())?;
                }
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                v.write(&out, &bytes).map_err(|e| e.to_string())?;
                if let Some(mode) = file.unix_mode() {
                    v.set_mode(&out, mode & 0o777).map_err(|e| e.to_string())?;
                }
            }
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(Cursor::new(data)));
        for entry in archive.entries().map_err(|e| e.to_string())? {
            let mut entry = entry.map_err(|e| e.to_string())?;
            let path = unique_archive_path(
                &entry.path().map_err(|e| e.to_string())?,
                entry.header().entry_type().is_dir(),
                &mut seen,
            )?;
            let out = join(&path)?;
            if entry.header().entry_type().is_dir() {
                v.create_dir_all(&out).map_err(|e| e.to_string())?;
            } else if entry.header().entry_type().is_file() {
                if let Some(parent) = parent_of(&out).filter(|p| !p.is_empty()) {
                    v.create_dir_all(&parent).map_err(|e| e.to_string())?;
                }
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                v.write(&out, &bytes).map_err(|e| e.to_string())?;
                if let Ok(mode) = entry.header().mode() {
                    v.set_mode(&out, mode & 0o777).map_err(|e| e.to_string())?;
                }
            }
        }
    }
    Ok(())
}

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
