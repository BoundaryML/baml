//! Native BEP-092 C-ABI implementations for `baml.archive` (3 async functions).
//!
//! Supports `"tar.gz"` (`flate2::read::GzDecoder` + `tar::Archive`) and `"zip"`
//! (`zip::ZipArchive`) with full path traversal, duplicate path, file/directory
//! conflict, destination safety, and link validation matching
//! `sys_native::installation`.

use std::{
    collections::HashSet,
    ffi::c_void,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
};

use baml_heap2_types::Value;
use bex2_heap::OSWorker;

use super::{
    alloc_string_array, arg, read_bytes_vec, read_str_owned, start_blocking_async, throw_baml_error,
};

// =============================================================================
// Archive Validation & Operations (ported from `sys_native::installation`)
// =============================================================================

fn archive_suffix(format: &str) -> Result<&'static str, String> {
    match format {
        "zip" => Ok("zip"),
        "tar.gz" => Ok("tar.gz"),
        _ => Err("Unsupported archive format".to_owned()),
    }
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

// =============================================================================
// Exported BEP-092 C-ABI Symbols (3 ASYNC functions)
// =============================================================================

/// `baml.archive.extract(data: uint8array, format: "tar.gz" | "zip", destination: string) -> void throws root.errors.Io`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_7_archive_7_extract")]
pub unsafe extern "C" fn baml_archive_extract(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let data = unsafe { read_bytes_vec(arg(argv, 0)) };
    let format = unsafe { read_str_owned(arg(argv, 1)) };
    let destination = unsafe { read_str_owned(arg(argv, 2)) };

    unsafe {
        start_blocking_async(
            w,
            move || {
                let suffix = archive_suffix(&format)?;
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
                    return Err(
                        "Archive destination must be an empty directory, not a symlink".to_owned(),
                    );
                }
                extract_archive(&data, suffix, &dest)
            },
            |w, result| match result {
                Ok(()) => Ok(Value::NULL),
                Err(msg) => {
                    throw_baml_error(w, "errors.Io", &msg);
                    Err(())
                }
            },
        )
    }
}

/// `baml.archive.read_file(data: uint8array, format: "tar.gz" | "zip", name: string) -> uint8array throws root.errors.Io`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_7_archive_10_read_ufile")]
pub unsafe extern "C" fn baml_archive_read_file(
    w: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let data = unsafe { read_bytes_vec(arg(argv, 0)) };
    let format = unsafe { read_str_owned(arg(argv, 1)) };
    let name = unsafe { read_str_owned(arg(argv, 2)) };

    unsafe {
        start_blocking_async(
            w,
            move || read_archive_file(&data, archive_suffix(&format)?, &name),
            |w, result| match result {
                Ok(bytes) => Ok(w.alloc_bytes(&bytes)),
                Err(msg) => {
                    throw_baml_error(w, "errors.Io", &msg);
                    Err(())
                }
            },
        )
    }
}

/// `baml.archive.entries(data: uint8array, format: "tar.gz" | "zip") -> string[] throws root.errors.Io`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_7_archive_7_entries")]
pub unsafe extern "C" fn baml_archive_entries(w: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let data = unsafe { read_bytes_vec(arg(argv, 0)) };
    let format = unsafe { read_str_owned(arg(argv, 1)) };

    unsafe {
        start_blocking_async(
            w,
            move || archive_entries(&data, archive_suffix(&format)?),
            |w, result| match result {
                Ok(entries) => Ok(alloc_string_array(w, &entries)),
                Err(msg) => {
                    throw_baml_error(w, "errors.Io", &msg);
                    Err(())
                }
            },
        )
    }
}
