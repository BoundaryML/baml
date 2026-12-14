#![forbid(unsafe_code)]

use baml_bindings::{OwnedThrow, ReleaseTag, SemverError, VersionInfo};

pub struct Functions;

impl baml_bindings::Functions for Functions {
    fn parse_version(raw: &str) -> Result<VersionInfo::Owned, OwnedThrow<SemverError::Owned>> {
        let ver = semver::Version::parse(raw).map_err(SemverError::Owned::from_display)?;
        Ok(VersionInfo::Owned {
            major: ver.major as i64,
            minor: ver.minor as i64,
            patch: ver.patch as i64,
            pre: ver.pre.to_string(),
        })
    }

    fn satisfies(version: &str, requirement: &str) -> Result<bool, OwnedThrow<SemverError::Owned>> {
        let ver = semver::Version::parse(version).map_err(SemverError::Owned::from_display)?;
        let req =
            semver::VersionReq::parse(requirement).map_err(SemverError::Owned::from_display)?;
        Ok(req.matches(&ver))
    }
}

impl ReleaseTag::Methods for Functions {
    fn is_prerelease(this: ReleaseTag::Owned) -> Result<bool, OwnedThrow<SemverError::Owned>> {
        let ver = semver::Version::parse(&this.tag).map_err(SemverError::Owned::from_display)?;
        Ok(!ver.pre.is_empty())
    }
}
