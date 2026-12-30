//! The lockfile: which version of each package of a registry a project uses.
//!
//! ```toml
//! # Written by BAML. Do not edit it.
//! version = 1
//!
//! [[package]]
//! package = "boundary/http_client"
//! version = "2.1.3"
//! uuid = "0193a6a2-7d4f-7b62-a3f5-0c8a0e3b5a11"
//! sha256 = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
//! size = 48211
//! dependencies = ["boundary/json 1.4.0"]
//! ```
//!
//! It is `baml.lock` beside the `baml.toml` of a package that is in no workspace, and
//! `baml.workspace.lock` beside a `baml.workspace.toml`, for every package of the workspace.
//!
//! A lockfile holds the packages of a registry only. Each names the versions its own
//! dependencies were given, and every one of those is in the lockfile too, so that a lockfile
//! that parses is whole. The project's own packages are not listed: a dependency of one of them
//! is given the newest locked version that it accepts, which [`Lockfile::for_project`] answers.
//! So a lockfile says what a project uses whichever folders its packages are in, and a
//! requirement that no locked version meets is how a lockfile is found to be out of date.
//!
//! The `sha256` and `size` are of the source archive the registry served when the version was
//! chosen. Whatever is downloaded for the version later is checked against them.

use std::collections::{BTreeMap, BTreeSet};

use barn_core::{Blob, PackageKey, PackageVersion, Sha256Digest};
use serde::Deserialize;
use uuid::Uuid;

use crate::{PackageId, Wanted};

/// The one form of lockfile this crate reads and writes.
const VERSION: u32 = 1;

/// The versions chosen for a project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lockfile {
    packages: BTreeMap<PackageId, Locked>,
}

/// One chosen version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locked {
    /// Which package of that name: the one its history was created as.
    pub uuid: Uuid,
    /// The archive of the version's source.
    pub source: Blob,
    /// The versions its own dependencies were given.
    pub dependencies: BTreeSet<PackageId>,
}

/// Text that is not a lockfile.
#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("it is not a lockfile BAML wrote: {0}")]
    Toml(#[from] toml::de::Error),
    #[error(
        "it is in format {0}, and this BAML reads format {VERSION}; a newer BAML wrote it, so \
         update BAML"
    )]
    Version(u32),
    #[error("`{package}` is not a package")]
    Package { package: String },
    #[error("`{version}` is not a version of `{package}`")]
    PackageVersion { package: String, version: String },
    #[error("the `sha256` of `{0}` is not one")]
    Digest(Box<PackageId>),
    #[error("`{dependency}`, a dependency of `{of}`, is not a package and a version")]
    Dependency {
        of: Box<PackageId>,
        dependency: String,
    },
    #[error("`{0}` is listed twice")]
    Twice(Box<PackageId>),
    #[error("`{of}` depends on `{dependency}`, which is not listed")]
    Missing {
        of: Box<PackageId>,
        dependency: Box<PackageId>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u32,
    #[serde(default)]
    package: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    package: String,
    version: String,
    uuid: Uuid,
    sha256: String,
    size: u64,
    #[serde(default)]
    dependencies: Vec<String>,
}

impl Lockfile {
    /// The lockfile holding `packages`, or the first dependency of one that is not among them.
    pub fn new(packages: BTreeMap<PackageId, Locked>) -> Result<Self, LockError> {
        for (of, locked) in &packages {
            if let Some(dependency) =
                (locked.dependencies.iter()).find(|id| !packages.contains_key(id))
            {
                return Err(LockError::Missing {
                    of: Box::new(of.clone()),
                    dependency: Box::new(dependency.clone()),
                });
            }
        }
        Ok(Self { packages })
    }

    /// Reads the text of a lockfile.
    pub fn parse(text: &str) -> Result<Self, LockError> {
        // The format is read first and alone, so that a later one is told apart from a mistake.
        #[derive(Deserialize)]
        struct Format {
            version: u32,
        }
        let Format { version } = toml::from_str(text)?;
        if version != VERSION {
            return Err(LockError::Version(version));
        }
        let document: Document = toml::from_str(text)?;
        debug_assert_eq!(document.version, VERSION);
        let mut packages = BTreeMap::new();
        for entry in document.package {
            let package = crate::package_key(&entry.package).ok_or_else(|| LockError::Package {
                package: entry.package.clone(),
            })?;
            let version: PackageVersion =
                (entry.version.parse()).map_err(|_| LockError::PackageVersion {
                    package: entry.package.clone(),
                    version: entry.version.clone(),
                })?;
            let id = PackageId { package, version };
            let sha256: Sha256Digest =
                (entry.sha256.parse()).map_err(|_| LockError::Digest(Box::new(id.clone())))?;
            let dependencies = (entry.dependencies.into_iter())
                .map(|dependency| {
                    dependency.parse().map_err(|_| LockError::Dependency {
                        of: Box::new(id.clone()),
                        dependency,
                    })
                })
                .collect::<Result<_, _>>()?;
            let locked = Locked {
                uuid: entry.uuid,
                source: Blob {
                    sha256,
                    size: entry.size,
                },
                dependencies,
            };
            if packages.insert(id.clone(), locked).is_some() {
                return Err(LockError::Twice(Box::new(id)));
            }
        }
        Self::new(packages)
    }

    /// The text of the lockfile. The same packages give the same bytes.
    pub fn render(&self) -> String {
        use std::fmt::Write as _;

        let mut text = format!("# Written by BAML. Do not edit it.\nversion = {VERSION}\n");
        for (id, locked) in &self.packages {
            // Every value is of a type whose spelling needs no escaping in a TOML string.
            write!(
                text,
                "\n[[package]]\npackage = \"{}\"\nversion = \"{}\"\nuuid = \"{}\"\nsha256 = \
                 \"{}\"\nsize = {}\n",
                id.package, id.version, locked.uuid, locked.source.sha256, locked.source.size
            )
            .expect("writing to a string cannot fail");
            if !locked.dependencies.is_empty() {
                let dependencies: Vec<String> = (locked.dependencies.iter())
                    .map(|dependency| format!("\"{dependency}\""))
                    .collect();
                writeln!(text, "dependencies = [{}]", dependencies.join(", "))
                    .expect("writing to a string cannot fail");
            }
        }
        text
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    pub fn get(&self, id: &PackageId) -> Option<&Locked> {
        self.packages.get(id)
    }

    /// Every chosen version, by package and then version.
    pub fn packages(&self) -> impl ExactSizeIterator<Item = (&PackageId, &Locked)> {
        self.packages.iter()
    }

    /// The chosen versions of `package`, oldest first.
    pub fn versions_of(&self, package: &PackageKey) -> impl DoubleEndedIterator<Item = &PackageId> {
        (self.packages.keys()).filter(move |id| id.package == *package)
    }

    /// The version a dependency of one of the project's own packages is given: the newest
    /// chosen one that it accepts. None says the lockfile is out of date.
    pub fn for_project(&self, wanted: &Wanted) -> Option<&PackageId> {
        newest(self.packages.keys(), wanted)
    }

    /// The version a dependency of the locked package `of` is given: the newest of those it was
    /// given that the dependency accepts. None for a package that is not locked, or for a
    /// requirement that is not one of its own.
    pub fn for_dependency_of(&self, of: &PackageId, wanted: &Wanted) -> Option<&PackageId> {
        newest(self.packages.get(of)?.dependencies.iter(), wanted)
    }

    /// The lockfile without the packages that nothing in `roots` reaches.
    #[must_use]
    pub fn reached_from<'a>(&self, roots: impl IntoIterator<Item = &'a Wanted>) -> Self {
        let mut pending: Vec<&PackageId> = (roots.into_iter())
            .filter_map(|wanted| self.for_project(wanted))
            .collect();
        let mut packages = BTreeMap::new();
        while let Some(id) = pending.pop() {
            if !packages.contains_key(id) {
                let locked = &self.packages[id];
                pending.extend(&locked.dependencies);
                packages.insert(id.clone(), locked.clone());
            }
        }
        Self { packages }
    }
}

/// The newest of `ids` that `wanted` accepts.
fn newest<'a>(ids: impl Iterator<Item = &'a PackageId>, wanted: &Wanted) -> Option<&'a PackageId> {
    ids.filter(|id| id.satisfies(wanted))
        .max_by(|one, other| one.version.cmp(&other.version))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id;

    const TEXT: &str = "\
# Written by BAML. Do not edit it.
version = 1

[[package]]
package = \"boundary/http_client\"
version = \"1.9.0\"
uuid = \"0193a6a2-7d4f-7b62-a3f5-0c8a0e3b5a11\"
sha256 = \"9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08\"
size = 300

[[package]]
package = \"boundary/http_client\"
version = \"2.1.3\"
uuid = \"0193a6a2-7d4f-7b62-a3f5-0c8a0e3b5a11\"
sha256 = \"2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae\"
size = 48211
dependencies = [\"boundary/json 1.4.0\"]

[[package]]
package = \"boundary/json\"
version = \"1.4.0\"
uuid = \"0193a6a2-7d4f-7b62-a3f5-0c8a0e3b5a22\"
sha256 = \"fcde2b2edba56bf408601fb721fe9b5c338d10ee429ea04fae5511b68fbf8fb9\"
size = 1024
";

    fn wanted(package: &str, version: &str) -> Wanted {
        Wanted::parse(package, version).unwrap()
    }

    #[test]
    fn a_lockfile_is_written_as_it_is_read() {
        let lock = Lockfile::parse(TEXT).unwrap();
        assert_eq!(lock.packages().len(), 3);
        assert_eq!(lock.render(), TEXT);
        assert_eq!(Lockfile::default().render().lines().count(), 2);
        assert!(
            Lockfile::parse(&Lockfile::default().render())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_dependency_is_given_the_newest_locked_version_it_accepts() {
        let lock = Lockfile::parse(TEXT).unwrap();
        let http = |version| wanted("boundary/http_client", version);
        assert_eq!(
            lock.for_project(&http("^2.1")),
            Some(&id("boundary/http_client 2.1.3"))
        );
        assert_eq!(
            lock.for_project(&http("^1")),
            Some(&id("boundary/http_client 1.9.0"))
        );
        assert_eq!(
            lock.for_project(&http(">=1, <3")),
            Some(&id("boundary/http_client 2.1.3"))
        );
        // The lockfile is out of date for a requirement none of its versions meets.
        assert_eq!(lock.for_project(&http("^2.2")), None);
        assert_eq!(lock.for_project(&wanted("boundary/other", "*")), None);
        // A locked package is given only what it was given.
        let json = wanted("boundary/json", "^1");
        let of = |text| lock.for_dependency_of(&id(text), &json);
        assert_eq!(
            of("boundary/http_client 2.1.3"),
            Some(&id("boundary/json 1.4.0"))
        );
        assert_eq!(of("boundary/http_client 1.9.0"), None);
    }

    #[test]
    fn what_nothing_reaches_is_left_out() {
        let lock = Lockfile::parse(TEXT).unwrap();
        let kept = lock.reached_from([&wanted("boundary/http_client", "^2")]);
        let ids: Vec<String> = kept.packages().map(|(id, _)| id.to_string()).collect();
        assert_eq!(ids, ["boundary/http_client 2.1.3", "boundary/json 1.4.0"]);
        assert!(lock.reached_from([]).is_empty());
    }

    #[test]
    fn a_lockfile_that_is_not_whole_is_refused() {
        let refused = |text: &str| Lockfile::parse(text).unwrap_err().to_string();
        assert!(refused("version = 2\n[[package]]\nnew = true\n").contains("format 2"));
        assert!(refused("").contains("not a lockfile"));
        assert!(
            refused(&TEXT.replace("size = 1024", "size = 1024\nextra = 1"))
                .contains("not a lockfile")
        );
        let without_json = TEXT
            .split("\n[[package]]\npackage = \"boundary/json\"")
            .next()
            .unwrap();
        assert_eq!(
            refused(without_json),
            "`boundary/http_client 2.1.3` depends on `boundary/json 1.4.0`, which is not listed"
        );
        let twice = format!(
            "{TEXT}{}",
            TEXT.split_once("\n[[package]]")
                .unwrap()
                .1
                .split("\n[[package]]")
                .next()
                .map(|entry| format!("\n[[package]]{entry}"))
                .unwrap()
        );
        assert_eq!(
            refused(&twice),
            "`boundary/http_client 1.9.0` is listed twice"
        );
        assert!(
            refused(&TEXT.replace("boundary/json 1.4.0\"]", "boundary/json\"]"))
                .contains("is not a package and a version")
        );
        assert!(refused(&TEXT.replace("9f86", "zzzz")).contains("`sha256`"));
    }
}
