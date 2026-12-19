//! The packages of a registry that a BAML project uses.
//!
//! A dependency such as `http = { package = "boundary/http_client", version = "^2.1" }` names a
//! package of a registry and the versions of it that will do. Three things turn that into BAML
//! files a compiler can read, and each is a module here:
//!
//! | Module | What it is |
//! | --- | --- |
//! | [`resolve`] | Choosing one version for every requirement, from what the registry has |
//! | [`lock`] | The lockfile, which records what was chosen so that it is chosen again |
//! | [`store`] | Where on this machine the source of a chosen version is unpacked |
//!
//! Nothing here asks a registry anything. Choosing versions reads package histories its caller
//! fetches, and the store is given sources its caller downloaded. So reading a lockfile and
//! finding a locked package's folder work wherever BAML does, an editor and a browser included.
//!
//! The formats of the registry itself are `barn-core`'s, and are named here as [`core`].

pub mod lock;
pub mod resolve;
pub mod store;
#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::{fmt, str::FromStr};

pub use barn_core as core;
use barn_core::{OrgSlug, PackageKey, PackageName, PackageVersion, Requirement};

/// The lockfile of a package that is in no workspace, beside its `baml.toml`.
pub const BAML_LOCK: &str = "baml.lock";
/// The lockfile of a workspace, beside its `baml.workspace.toml`.
pub const BAML_WORKSPACE_LOCK: &str = "baml.workspace.lock";

/// A package of a registry and the versions of it that a dependent accepts: what a dependency
/// with a `package` and a `version` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub package: PackageKey,
    pub req: Requirement,
}

/// A `package` and a `version` of a dependency that do not say what is wanted.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidWanted {
    #[error("`{0}` is not a package: spell it `organization/name`")]
    Package(String),
    #[error("`{0}` is not a version requirement such as `^2.1`")]
    Requirement(String),
}

impl Wanted {
    /// Reads a dependency's `package` and `version`.
    pub fn parse(package: &str, version: &str) -> Result<Self, InvalidWanted> {
        Ok(Self {
            package: package_key(package)
                .ok_or_else(|| InvalidWanted::Package(package.to_owned()))?,
            req: (version.parse()).map_err(|_| InvalidWanted::Requirement(version.to_owned()))?,
        })
    }
}

impl fmt::Display for Wanted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.package, self.req)
    }
}

/// The package spelled `organization/name`, if `text` spells one.
pub fn package_key(text: &str) -> Option<PackageKey> {
    let (org, name) = text.split_once('/')?;
    Some(PackageKey {
        org: org.parse::<OrgSlug>().ok()?,
        name: name.parse::<PackageName>().ok()?,
    })
}

/// One version of one package: what a lockfile holds and a store unpacks. It is spelled
/// `organization/name 1.2.3`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageId {
    pub package: PackageKey,
    pub version: PackageVersion,
}

impl PackageId {
    /// Whether this is a version of `wanted`'s package that it accepts.
    pub fn satisfies(&self, wanted: &Wanted) -> bool {
        self.package == wanted.package && wanted.req.matches(&self.version)
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.package, self.version)
    }
}

/// A string that is not `organization/name 1.2.3`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("`{0}` is not a package and a version, such as `boundary/http_client 2.1.3`")]
pub struct InvalidPackageId(String);

impl FromStr for PackageId {
    type Err = InvalidPackageId;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidPackageId(text.to_owned());
        let (package, version) = text.split_once(' ').ok_or_else(invalid)?;
        Ok(Self {
            package: package_key(package).ok_or_else(invalid)?,
            version: version.parse().map_err(|_| invalid())?,
        })
    }
}

#[cfg(test)]
pub(crate) fn id(text: &str) -> PackageId {
    text.parse().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_id_has_one_spelling() {
        let one = id("boundary/http_client 2.1.3");
        assert_eq!(one.to_string(), "boundary/http_client 2.1.3");
        for wrong in [
            "boundary/http_client",
            "boundary/http_client  2.1.3",
            "http_client 2.1.3",
            "boundary/http-client 2.1.3",
            "boundary/http_client 2.1",
            "boundary/http_client 2.1.3+build",
        ] {
            assert!(wrong.parse::<PackageId>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_dependency_says_what_is_wanted() {
        let wanted = Wanted::parse("boundary/http_client", "^2.1").unwrap();
        assert!(id("boundary/http_client 2.4.0").satisfies(&wanted));
        assert!(!id("boundary/http_client 3.0.0").satisfies(&wanted));
        assert!(!id("boundary/other 2.4.0").satisfies(&wanted));
        assert_eq!(
            Wanted::parse("http_client", "^2.1"),
            Err(InvalidWanted::Package("http_client".into()))
        );
        assert_eq!(
            Wanted::parse("boundary/http_client", "two"),
            Err(InvalidWanted::Requirement("two".into()))
        );
    }
}
