//! The repository-owned platform contract (`release/platforms.json`): the
//! single machine-readable source for the release target set, each target's
//! per-artifact support.
//!
//! The toolchain and wrapper build matrices are generated from this file; the
//! Rust target list is kept in sync with [`crate::SUPPORTED_RELEASE_TARGETS`]
//! by the tests below. The wrapper entries are read by
//! `scripts/baml_release_platforms.py`.
//!
//! Support is encoded structurally: an artifact that is `None` in [`Artifacts`]
//! is not built for the target (unsupported), so "unsupported but configured"
//! is unrepresentable; and each artifact owns its single `experimental` flag,
//! so the support tier and the build config can never disagree.

use serde::Deserialize;

const PLATFORMS_JSON: &str = include_str!("../../../../release/platforms.json");

#[derive(Debug, Clone, Deserialize)]
pub struct Platforms {
    pub schema: u32,
    pub targets: Vec<Platform>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Platform {
    pub triple: String,
    pub os: String,
    pub arch: String,
    pub libc: Option<String>,
    pub archive_suffix: String,
    pub artifacts: Artifacts,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Artifacts {
    #[serde(default)]
    pub toolchain: Option<ToolchainArtifact>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolchainArtifact {
    pub runner: String,
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub cross_image: Option<String>,
    #[serde(default)]
    pub experimental: bool,
}

pub fn platforms() -> Platforms {
    let platforms: Platforms =
        serde_json::from_str(PLATFORMS_JSON).expect("release/platforms.json is valid JSON");
    validate_platforms(&platforms).expect("release/platforms.json has valid artifact dependencies");
    platforms
}

fn validate_platforms(platforms: &Platforms) -> Result<(), String> {
    for target in &platforms.targets {
        if let Some(toolchain) = &target.artifacts.toolchain
            && toolchain.container.is_some()
            && toolchain.cross_image.is_some()
        {
            return Err(format!(
                "{}: toolchain container and cross_image are mutually exclusive",
                target.triple
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::SUPPORTED_RELEASE_TARGETS;

    #[test]
    fn platform_contract_parses() {
        let p = platforms();
        assert_eq!(p.schema, 1);
        assert_eq!(p.targets.len(), SUPPORTED_RELEASE_TARGETS.len());
    }

    #[test]
    fn platform_contract_matches_supported_release_targets() {
        let p = platforms();
        let from_json: BTreeSet<&str> = p.targets.iter().map(|t| t.triple.as_str()).collect();
        let from_const: BTreeSet<&str> = SUPPORTED_RELEASE_TARGETS.iter().copied().collect();
        assert_eq!(
            from_json, from_const,
            "release/platforms.json target set must match SUPPORTED_RELEASE_TARGETS"
        );
    }

    #[test]
    fn every_target_has_a_toolchain_runner() {
        for t in platforms().targets {
            let toolchain = t
                .artifacts
                .toolchain
                .as_ref()
                .unwrap_or_else(|| panic!("{}: toolchain artifact missing", t.triple));
            assert!(
                !toolchain.runner.is_empty(),
                "{}: empty toolchain runner",
                t.triple
            );
        }
    }

    #[test]
    fn toolchain_artifact_rejects_unknown_fields() {
        let json = r#"{
            "runner": "ubuntu-latest",
            "cross_iamge": "misspelled-image"
        }"#;
        assert!(serde_json::from_str::<ToolchainArtifact>(json).is_err());
    }

    #[test]
    fn target_fields_are_consistent_with_the_triple() {
        for t in platforms().targets {
            assert!(
                t.triple.starts_with(&t.arch),
                "{}: arch {} not in triple",
                t.triple,
                t.arch
            );
            let os_marker = match t.os.as_str() {
                "macos" => "apple-darwin",
                "linux" => "unknown-linux",
                "windows" => "pc-windows",
                other => panic!("{}: unknown os {other}", t.triple),
            };
            assert!(
                t.triple.contains(os_marker),
                "{}: os {} inconsistent with triple",
                t.triple,
                t.os
            );
            if let Some(libc) = &t.libc {
                assert!(
                    t.triple.ends_with(libc),
                    "{}: libc {} inconsistent with triple",
                    t.triple,
                    libc
                );
            }
            let expected_suffix = if t.os == "windows" { ".zip" } else { ".tar.gz" };
            assert_eq!(
                t.archive_suffix, expected_suffix,
                "{}: unexpected archive_suffix",
                t.triple
            );
        }
    }

    #[test]
    fn a_missing_artifact_key_means_unsupported() {
        let json = r#"{
            "triple": "x86_64-unknown-linux-gnu", "os": "linux", "arch": "x86_64",
            "libc": "gnu", "archive_suffix": ".tar.gz",
            "artifacts": {}
        }"#;
        let p: Platform = serde_json::from_str(json).unwrap();
        assert!(p.artifacts.toolchain.is_none());
    }
}
