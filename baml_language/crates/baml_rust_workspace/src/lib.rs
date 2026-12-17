//! Generates Rust code for BAML packages that have Rust functions.
//!
//! [`package`] is for the packages of users. [`std_crates`] is for the standard
//! library, whose generated code is checked in.

mod ident;
pub mod mod_lines;
pub mod package;
pub mod std_crates;

use std::{fs, io, io::Write as _, path::Path};

/// A path for a TOML file, which has `/` on Windows too. Elsewhere, `\` can be
/// part of a name.
#[must_use]
pub fn slashes(path: &Path) -> String {
    path.display()
        .to_string()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// Writes a file unless it already has this content, so that its modification
/// time only moves when there is something to compile again. A file that is
/// replaced keeps its permissions.
///
/// # Errors
/// If the file cannot be written.
pub fn write_file_if_changed_atomic(path: &Path, content: &str) -> Result<(), io::Error> {
    if fs::read_to_string(path).is_ok_and(|current| current == content) {
        return Ok(());
    }
    let replaced = fs::metadata(path).ok();
    #[cfg_attr(not(unix), expect(unused_mut))]
    let mut builder = tempfile::Builder::new();
    // Temporary files are private. That is right until this has the permissions
    // of the file it replaces, but a new file is a normal one.
    #[cfg(unix)]
    if replaced.is_none() {
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    }
    let mut file = builder.tempfile_in(path.parent().unwrap_or(Path::new(".")))?;
    file.write_all(content.as_bytes())?;
    #[cfg(unix)]
    if let Some(replaced) = replaced {
        file.as_file().set_permissions(replaced.permissions())?;
    }
    file.persist(path)?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn a_backslash_in_a_unix_name_stays() {
        assert_eq!(slashes(Path::new("a\\b/c")), "a\\b/c");
    }

    #[test]
    fn a_replaced_file_keeps_its_permissions() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lib.rs");
        let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        write_file_if_changed_atomic(&path, "old").unwrap();
        // With any umask, a new file would not get both of these.
        for unusual in [0o600, 0o767] {
            fs::set_permissions(&path, fs::Permissions::from_mode(unusual)).unwrap();
            write_file_if_changed_atomic(&path, &format!("{unusual}")).unwrap();
            assert_eq!(mode(), unusual);
        }
    }
}
