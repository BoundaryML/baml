use baml_pkg_semver::{
    BamlStr, Ref, Throws, impls,
    root::{ReleaseTag, SemverError, VersionInfo},
};
use semver::{Version, VersionReq};

baml_pkg_semver::link!(pub struct Package);

fn parse(version: &str) -> Result<Version, SemverError> {
    Version::parse(version).map_err(SemverError::from_display)
}

impl impls::root::Namespace for Package {
    fn parse_version(raw: BamlStr) -> Result<VersionInfo, Throws<SemverError>> {
        let version = parse(&raw)?;
        Ok(VersionInfo {
            major: version.major as i64,
            minor: version.minor as i64,
            patch: version.patch as i64,
            pre: version.pre.as_str().into(),
        })
    }

    fn satisfies(version: BamlStr, requirement: BamlStr) -> Result<bool, Throws<SemverError>> {
        let requirement = VersionReq::parse(&requirement).map_err(SemverError::from_display)?;
        Ok(requirement.matches(&parse(&version)?))
    }
}

impl impls::root::ReleaseTag for Package {
    fn is_prerelease(release_tag: Ref<'_, ReleaseTag>) -> Result<bool, Throws<SemverError>> {
        Ok(!parse(&release_tag.tag())?.pre.is_empty())
    }
}
