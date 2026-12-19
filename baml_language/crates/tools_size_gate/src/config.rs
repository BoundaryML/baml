use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, de};

use crate::human_size;

#[derive(Debug, Deserialize)]
pub(crate) struct Config {
    #[serde(default = "default_baseline_dir")]
    pub baseline_dir: PathBuf,

    #[serde(default)]
    pub artifacts: BTreeMap<String, ArtifactConfig>,
}

fn default_baseline_dir() -> PathBuf {
    PathBuf::from(".ci/size-gate")
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ArtifactKind {
    #[default]
    Cdylib,

    Bin,

    Pack,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum GateMetric {
    #[default]
    File,
    Gzip,
}

impl GateMetric {
    pub(crate) fn label(self) -> &'static str {
        match self {
            GateMetric::File => "file",
            GateMetric::Gzip => "gzip",
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct ArtifactConfig {
    #[serde(default)]
    pub kind: ArtifactKind,

    #[serde(default)]
    pub gate: GateMetric,

    pub package: Option<String>,

    pub bin: Option<String>,

    pub pack: Option<PackConfig>,

    pub target: Option<String>,

    #[serde(default)]
    pub no_default_features: bool,

    #[serde(default)]
    pub features: Vec<String>,

    #[serde(default)]
    pub wasm: bool,

    #[serde(default)]
    pub policy: Policy,

    #[serde(default)]
    pub platform: BTreeMap<String, Policy>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PackConfig {
    pub cli_package: String,
    pub cli_bin: String,
    pub host_package: String,
    pub host_bin: String,
    pub fixture: PathBuf,
    pub function: String,
}

impl ArtifactConfig {
    pub(crate) fn is_wasm(&self) -> bool {
        self.wasm || self.target.as_deref() == Some("wasm32-unknown-unknown")
    }

    pub(crate) fn should_strip(&self) -> bool {
        match self.kind {
            ArtifactKind::Bin => true,
            ArtifactKind::Cdylib => !self.is_wasm(),
            ArtifactKind::Pack => false,
        }
    }

    pub(crate) fn require_package(&self) -> Result<&str> {
        self.package
            .as_deref()
            .context("artifact is missing required `package` field")
    }

    pub(crate) fn require_pack(&self) -> Result<&PackConfig> {
        self.pack
            .as_ref()
            .context("artifact with kind = \"pack\" is missing a [artifacts.*.pack] table")
    }

    pub(crate) fn effective_policy(&self, platform: &str) -> Policy {
        let mut effective = self.policy.clone();
        if let Some(over) = self.platform.get(platform) {
            if over.max_file_bytes.is_some() {
                effective.max_file_bytes = over.max_file_bytes;
            }
            if over.max_gzip_bytes.is_some() {
                effective.max_gzip_bytes = over.max_gzip_bytes;
            }
            if over.max_stripped_bytes.is_some() {
                effective.max_stripped_bytes = over.max_stripped_bytes;
            }
            if over.max_delta_bytes.is_some() {
                effective.max_delta_bytes = over.max_delta_bytes;
            }
            if over.max_delta_pct.is_some() {
                effective.max_delta_pct = over.max_delta_pct;
            }
        }
        effective
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
#[allow(clippy::struct_field_names)]
pub(crate) struct Policy {
    #[serde(default, deserialize_with = "deserialize_optional_size")]
    pub max_file_bytes: Option<u64>,

    #[serde(default, deserialize_with = "deserialize_optional_size")]
    pub max_gzip_bytes: Option<u64>,

    #[serde(default, deserialize_with = "deserialize_optional_size")]
    pub max_stripped_bytes: Option<u64>,

    pub max_delta_bytes: Option<i64>,

    pub max_delta_pct: Option<f64>,
}

fn deserialize_optional_size<'de, D>(deserializer: D) -> std::result::Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)?
        .map(|value| parse_size(&value).map_err(de::Error::custom))
        .transpose()
}

fn parse_size(value: &str) -> Result<u64> {
    human_size::parse(value)
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("invalid size threshold `{value}`"))
}

impl Config {
    pub(crate) fn load(workspace_root: &Path) -> Result<Self> {
        let config_path = workspace_root.join(".cargo/size-gate.toml");
        let content = std::fs::read_to_string(&config_path)
            .with_context(|| format!("failed to read config: {}", config_path.display()))?;
        let config: Config =
            toml::from_str(&content).with_context(|| "failed to parse size-gate.toml")?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        for (name, artifact) in &self.artifacts {
            if artifact.kind == ArtifactKind::Pack {
                let ignored = [
                    ("package", artifact.package.is_some()),
                    ("target", artifact.target.is_some()),
                    ("no_default_features", artifact.no_default_features),
                    ("features", !artifact.features.is_empty()),
                ];
                if let Some((field, _)) = ignored.iter().find(|(_, set)| *set) {
                    anyhow::bail!(
                        "artifact `{name}` (kind = \"pack\") sets `{field}`, which is ignored \
                         for pack artifacts — configure the build via [artifacts.{name}.pack] \
                         instead"
                    );
                }
                artifact
                    .pack
                    .as_ref()
                    .with_context(|| format!("artifact `{name}` (kind = \"pack\") is missing a [artifacts.{name}.pack] table"))?;
            }
        }
        Ok(())
    }

    pub(crate) fn platform_for_artifact(artifact: &ArtifactConfig) -> String {
        artifact.target.clone().unwrap_or_else(host_triple)
    }
}

pub(crate) fn host_triple() -> String {
    if let Ok(target) = std::env::var("CARGO_BUILD_TARGET") {
        return target;
    }

    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;

    match (arch, os) {
        ("aarch64", "macos") => "aarch64-apple-darwin".to_owned(),
        ("x86_64", "macos") => "x86_64-apple-darwin".to_owned(),
        ("x86_64", "linux") => "x86_64-unknown-linux-gnu".to_owned(),
        ("aarch64", "linux") => "aarch64-unknown-linux-gnu".to_owned(),
        ("x86_64", "windows") => "x86_64-pc-windows-msvc".to_owned(),
        ("aarch64", "windows") => "aarch64-pc-windows-msvc".to_owned(),
        _ => format!("{arch}-unknown-{os}"),
    }
}
