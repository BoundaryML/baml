//! Generates Rust code for BAML packages that have Rust functions.
//!
//! [`package`] is for the packages of users. [`std_crates`] is for the standard
//! library, whose generated code is checked in.

mod ident;
pub mod mod_lines;
pub mod package;
pub mod std_crates;

use std::{fs, io, io::Write as _, path::Path};

/// A path for a TOML file, which has `/` on Windows too.
#[must_use]
pub fn slashes(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// Writes a file unless it already has this content, so that its modification
/// time only moves when there is something to compile again.
///
/// # Errors
/// If the file cannot be written.
pub fn write_file_if_changed_atomic(path: &Path, content: &str) -> Result<(), io::Error> {
    if fs::read_to_string(path).is_ok_and(|current| current == content) {
        return Ok(());
    }
    let mut builder = tempfile::Builder::new();
    // Temporary files are private by default, but this becomes a normal file.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut file = builder.tempfile_in(path.parent().unwrap_or(Path::new(".")))?;
    file.write_all(content.as_bytes())?;
    file.persist(path)?;
    Ok(())
}
