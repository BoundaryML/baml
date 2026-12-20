//! [`SourcePath`]: where a source file is within its package.

/// A source file's path within its package: relative to the package's root,
/// its parts separated by `/` on every platform.
///
/// This is the only path the compiler knows a file by. It says nothing about
/// where the package is on disk, so nothing compiled from it can. Whoever
/// loads the files keeps their locations (`baml_db::ProjectDatabase`).
///
/// No part is empty, `.` or `..`, none holds a `\`, and the first does not
/// start like a Windows drive (`C:`): a path cannot leave its package, and one
/// file has one spelling, on every platform. A package registry asks for
/// more of a name than this does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SourcePath(String);

/// A path that is no [`SourcePath`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidSourcePath(pub String);

impl std::fmt::Display for InvalidSourcePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "`{}` is not a path within a package: it must be relative and Unicode, with no `..`, \
             no `\\` and no drive",
            self.0
        )
    }
}

impl std::error::Error for InvalidSourcePath {}

impl SourcePath {
    /// # Errors
    ///
    /// [`InvalidSourcePath`] when `path` breaks a rule of the type.
    pub fn new(path: impl Into<String>) -> Result<Self, InvalidSourcePath> {
        let path = path.into();
        let has_drive = matches!(path.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic());
        let valid = !has_drive
            && path
                .split('/')
                .all(|part| !matches!(part, "" | "." | "..") && !part.contains('\\'));
        if valid {
            Ok(Self(path))
        } else {
            Err(InvalidSourcePath(path))
        }
    }

    /// The path `relative` spells with the platform's separators.
    ///
    /// # Errors
    ///
    /// [`InvalidSourcePath`] when `relative` is absolute or empty, climbs
    /// with `..`, or is not Unicode.
    pub fn from_relative(relative: &std::path::Path) -> Result<Self, InvalidSourcePath> {
        use std::path::Component;
        let invalid = || InvalidSourcePath(relative.to_string_lossy().into_owned());
        let mut parts = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_str().ok_or_else(invalid)?),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err(invalid());
                }
            }
        }
        Self::new(parts.join("/")).map_err(|_| invalid())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path as a [`Path`](std::path::Path), still relative.
    pub fn as_path(&self) -> &std::path::Path {
        std::path::Path::new(&self.0)
    }

    pub fn file_name(&self) -> &str {
        self.0.rsplit_once('/').map_or(&self.0, |(_, name)| name)
    }
}

/// Part by part, so a directory's files stay together.
impl Ord for SourcePath {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.split('/').cmp(other.0.split('/'))
    }
}

impl PartialOrd for SourcePath {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for SourcePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn a_path_cannot_leave_its_package() {
        for path in [
            "",
            "/a.baml",
            "../a.baml",
            "a/../b.baml",
            "a//b.baml",
            "./a.baml",
            "a\\b.baml",
            "a/",
            "C:/a.baml",
            "c:a.baml",
        ] {
            assert!(SourcePath::new(path).is_err(), "{path:?}");
        }
        for path in ["", "/a.baml", "../a.baml", "a/../b.baml", "C:a.baml"] {
            assert!(
                SourcePath::from_relative(Path::new(path)).is_err(),
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_platform_path_has_one_spelling() {
        let expected = SourcePath::new("a/b.baml").unwrap();
        let joined = Path::new("a").join("b.baml");
        assert_eq!(SourcePath::from_relative(&joined).unwrap(), expected);
        let dotted = Path::new(".").join("a").join("b.baml");
        assert_eq!(SourcePath::from_relative(&dotted).unwrap(), expected);
    }

    #[test]
    fn paths_order_part_by_part() {
        let path = |path: &str| SourcePath::new(path).unwrap();
        // `-` is below `/`, so the strings order the other way.
        assert!(path("a/b.baml") < path("a-b/c.baml"));
        assert!("a/b.baml" > "a-b/c.baml");
    }

    #[test]
    fn a_path_names_its_file() {
        for path in ["a/b/c.baml", "c.baml"] {
            assert_eq!(SourcePath::new(path).unwrap().file_name(), "c.baml");
        }
    }
}
