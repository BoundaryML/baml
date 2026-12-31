//! Publisher-owned recording policy carried by packed binaries and generated bridges.
//!
//! Each producer reads its own manifest table.
//!
//! ```toml
//! [telemetry.build]
//! on_initial_telemetry_failure = "warn"
//! initial_telemetry_warning_message = "Telemetry unavailable; continuing."
//! http_bodies = false
//! [telemetry.build.env_var_names]
//! BAML_TELEMETRY = "ACME_TELEMETRY"
//! ```
use std::{fmt, fmt::Write as _};

use borsh::{BorshDeserialize, BorshSerialize};
use serde::{Deserialize, Serialize};

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    BorshSerialize,
    BorshDeserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum RecordingLevel {
    Off,
    Low,
    #[default]
    Medium,
    High,
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    BorshSerialize,
    BorshDeserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum InitialFailureAction {
    Abort,
    #[default]
    Warn,
    Ignore,
}

/// This policy applies until the first successful ingestion authorization only.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
#[serde(deny_unknown_fields)]
pub struct InitialFailurePolicy {
    pub action: InitialFailureAction,
    pub warning_message: Option<String>,
}

#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
#[serde(deny_unknown_fields)]
pub struct ArtifactTelemetry {
    pub recording_level: RecordingLevel,
    /// The variable that sets the level. None is the standard one, unless a
    /// destination owns that name: then nothing overrides the stored level.
    pub recording_level_envvar: Option<String>,
    pub initial_failure: InitialFailurePolicy,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub api_url: Option<String>,
    #[serde(default)]
    pub destination_overrides: DestinationOverrides,
    #[serde(default)]
    pub embedded: Option<Box<EmbeddedIngestion>>,
    #[serde(default)]
    pub omit_http_bodies: bool,
    /// Set by `upload_source = false` under `[boundary]`: a build the
    /// artifact's runtime makes registers with BCS without its source text.
    #[serde(default)]
    pub omit_source: bool,
}

/// An omitted binding follows credential-dependent defaults: embedded credentials
/// are fixed, while ordinary artifacts accept the standard Boundary variables.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize,
)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DestinationOverrides {
    #[default]
    Default,
    /// Retained only for reading older serialized policies; manifests cannot disable bindings.
    Disabled,
    Named {
        project: String,
        api_key: String,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
#[serde(transparent)]
pub struct EmbeddedCredential(String);
impl EmbeddedCredential {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for EmbeddedCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, BorshSerialize, BorshDeserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EmbeddedIngestion {
    pub api_key: EmbeddedCredential,
}

#[derive(Clone, Copy, Debug)]
pub enum ArtifactKind {
    Pack,
    Bridge,
}

impl ArtifactKind {
    fn subtable(self) -> &'static str {
        match self {
            Self::Pack => "build",
            Self::Bridge => "bridge",
        }
    }

    pub fn table(self) -> &'static str {
        match self {
            Self::Pack => "telemetry.build",
            Self::Bridge => "telemetry.bridge",
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PolicyError(pub String);

const TELEMETRY_FIELDS: &[&str] = &["build", "bridge"];
const PRODUCER_FIELDS: &[&str] = &[
    "on_initial_telemetry_failure",
    "initial_telemetry_warning_message",
    "http_bodies",
    "env_var_names",
    "embed_telemetry_api_key_from_env_var",
    "embed_telemetry_env",
];

#[derive(Debug, Default)]
pub struct BuildTelemetry {
    pub api_key_from_env_var: Option<String>,
    pub expected_environment: Option<String>,
}

fn telemetry_producer_table(
    manifest: &toml::Value,
    kind: ArtifactKind,
) -> Result<Option<&toml::Table>, PolicyError> {
    let Some(telemetry) = manifest.get("telemetry") else {
        return Ok(None);
    };
    let telemetry = telemetry
        .as_table()
        .ok_or_else(|| PolicyError("[telemetry] must be a table.".into()))?;
    let Some(producer) = telemetry.get(kind.subtable()) else {
        return Ok(None);
    };
    let producer = producer
        .as_table()
        .ok_or_else(|| PolicyError(format!("[{}] must be a table.", kind.table())))?;
    Ok(Some(producer))
}

impl BuildTelemetry {
    pub fn from_manifest(manifest: &toml::Value, kind: ArtifactKind) -> Result<Self, PolicyError> {
        let namespace = kind.table();
        let Some(producer) = telemetry_producer_table(manifest, kind)? else {
            return Ok(Self::default());
        };
        let key_setting = "embed_telemetry_api_key_from_env_var";
        let api_key_from_env_var = producer
            .get(key_setting)
            .map(|value| {
                value
                    .as_str()
                    .filter(|name| valid_envvar(name))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        PolicyError(format!(
                            "{namespace}.{key_setting} must be a valid environment-variable name."
                        ))
                    })
            })
            .transpose()?;
        Ok(Self {
            api_key_from_env_var,
            expected_environment: producer
                .get("embed_telemetry_env")
                .map(|value| {
                    value
                        .as_str()
                        .filter(|name| !name.trim().is_empty())
                        .map(str::to_owned)
                        .ok_or_else(|| {
                            PolicyError(format!(
                                "{namespace}.embed_telemetry_env must be a non-empty string."
                            ))
                        })
                })
                .transpose()?,
        })
    }
}

const BUILD_SECTION_FIELDS: &[&str] = &["gc", "env_var_names"];
const ENVVAR_FIELDS: &[&str] = &["BAML_TELEMETRY", "BOUNDARY_PROJECT", "BOUNDARY_API_KEY"];
const BUILD_RUNTIME_ENVVAR_FIELDS: &[&str] = &["BAML_GC_GROWTH", "BAML_GC_MIN_GROWTH", "BAML_LOG"];
pub const PACK_ENVVAR_FIELDS: &[&str] = &[
    "BAML_TELEMETRY",
    "BOUNDARY_PROJECT",
    "BOUNDARY_API_KEY",
    "BAML_GC_GROWTH",
    "BAML_GC_MIN_GROWTH",
    "BAML_LOG",
];

fn validate_manifest_settings(manifest: &toml::Value) -> Result<(), PolicyError> {
    if let Some(boundary) = manifest.get("boundary") {
        let table = boundary
            .as_table()
            .ok_or_else(|| PolicyError("[boundary] must be a table.".into()))?;
        validate_fields(table, "boundary", &["project", "api_url", "upload_source"])?;
    }
    if let Some(build) = manifest.get("build") {
        let table = build
            .as_table()
            .ok_or_else(|| PolicyError("[build] must be a table.".into()))?;
        validate_fields(table, "build", BUILD_SECTION_FIELDS)?;
        if let Some(names) = table.get("env_var_names") {
            let names_table = names
                .as_table()
                .ok_or_else(|| PolicyError("[build.env_var_names] must be a table.".into()))?;
            validate_fields(
                names_table,
                "build.env_var_names",
                BUILD_RUNTIME_ENVVAR_FIELDS,
            )?;
        }
    }
    if let Some(telemetry) = manifest.get("telemetry") {
        let telemetry_table = telemetry
            .as_table()
            .ok_or_else(|| PolicyError("[telemetry] must be a table.".into()))?;
        validate_fields(telemetry_table, "telemetry", TELEMETRY_FIELDS)?;
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            let Some(value) = telemetry_table.get(kind.subtable()) else {
                continue;
            };
            let namespace = kind.table();
            let table = value
                .as_table()
                .ok_or_else(|| PolicyError(format!("[{namespace}] must be a table.")))?;
            if matches!(kind, ArtifactKind::Bridge) && table.contains_key("gc") {
                return Err(PolicyError(
                    "[telemetry.bridge.gc] is not supported: generated SDKs take their GC settings from the BAML_GC_GROWTH and BAML_GC_MIN_GROWTH environment variables. [build.gc] sets them for built programs.".into(),
                ));
            }
            validate_fields(table, namespace, PRODUCER_FIELDS)?;
            if let Some(names) = table.get("env_var_names") {
                let env_ns = format!("{namespace}.env_var_names");
                let env_table = names
                    .as_table()
                    .ok_or_else(|| PolicyError(format!("[{env_ns}] must be a table.")))?;
                validate_fields(env_table, &env_ns, ENVVAR_FIELDS)?;
                if matches!(kind, ArtifactKind::Bridge) {
                    reject_bridge_gc_collisions(env_table)?;
                }
            }
        }
    }
    for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
        BuildTelemetry::from_manifest(manifest, kind)?;
    }
    Ok(())
}

/// Generated SDKs always read the standard GC variables (`baml_exec::PackGc`
/// renames them for built programs only), so a bridge binding renamed to one
/// would read the same variable as two settings. Compared ignoring case: a
/// bridge generated on a case-sensitive host may be loaded on Windows.
fn reject_bridge_gc_collisions(names: &toml::Table) -> Result<(), PolicyError> {
    for (key, value) in names {
        let Some(value) = value.as_str() else {
            continue;
        };
        if let Some(gc) = ["BAML_GC_GROWTH", "BAML_GC_MIN_GROWTH"]
            .into_iter()
            .find(|gc| gc.eq_ignore_ascii_case(value))
        {
            return Err(PolicyError(format!(
                "telemetry.bridge.env_var_names.{key}: `{value}` is the {gc} variable, which generated SDKs read for the heap's collection policy; use another name."
            )));
        }
    }
    Ok(())
}

fn validate_fields(table: &toml::Table, name: &str, fields: &[&str]) -> Result<(), PolicyError> {
    for field in table.keys() {
        if fields.contains(&field.as_str()) {
            continue;
        }
        let mut message = format!("Unknown setting `{name}.{field}` in baml.toml.\n");
        if let Some((distance, suggestion)) = fields
            .iter()
            .map(|candidate| (strsim::levenshtein(field, candidate), candidate))
            .min_by_key(|(distance, _)| *distance)
            && distance <= 2
        {
            writeln!(message, "\n  Did you mean `{name}.{suggestion}`?")
                .expect("writing to a String cannot fail");
        }
        write!(message, "\n  Valid [{name}] settings:").expect("writing to a String cannot fail");
        for field in fields {
            write!(message, "\n    {field}").expect("writing to a String cannot fail");
        }
        return Err(PolicyError(message));
    }
    Ok(())
}

impl ArtifactTelemetry {
    /// Resolve only publisher settings; ambient runtime values are never baked in.
    pub fn from_manifest(manifest: &toml::Value, kind: ArtifactKind) -> Result<Self, PolicyError> {
        validate_manifest_settings(manifest)?;
        let name = kind.table();
        let mut policy = Self {
            recording_level_envvar: Some(crate::mode::ENV_VAR.into()),
            ..Self::default()
        };
        if let Some(boundary) = manifest.get("boundary") {
            if !boundary.is_table() {
                return Err(PolicyError("[boundary] must be a table.".into()));
            }
            for (field, output) in [
                ("project", &mut policy.project),
                ("api_url", &mut policy.api_url),
            ] {
                if let Some(value) = boundary.get(field) {
                    *output = Some(
                        value
                            .as_str()
                            .filter(|value| !value.is_empty())
                            .ok_or_else(|| {
                                PolicyError(format!("boundary.{field} must be a non-empty string."))
                            })?
                            .to_owned(),
                    );
                }
            }
            if let Some(value) = boundary.get("upload_source") {
                policy.omit_source = !value.as_bool().ok_or_else(|| {
                    PolicyError("boundary.upload_source must be true or false.".into())
                })?;
            }
        }
        let Some(table) = telemetry_producer_table(manifest, kind)? else {
            return Ok(policy);
        };
        if let Some(value) = table.get("on_initial_telemetry_failure") {
            policy.initial_failure.action = match value.as_str() {
                Some("abort") => InitialFailureAction::Abort,
                Some("warn") => InitialFailureAction::Warn,
                Some("ignore") => InitialFailureAction::Ignore,
                _ => {
                    return Err(PolicyError(format!(
                        "{name}.on_initial_telemetry_failure must be abort, warn, or ignore."
                    )));
                }
            };
        }
        if let Some(value) = table.get("initial_telemetry_warning_message") {
            policy.initial_failure.warning_message = Some(
                value
                    .as_str()
                    .ok_or_else(|| {
                        PolicyError(format!(
                            "{name}.initial_telemetry_warning_message must be a string."
                        ))
                    })?
                    .to_owned(),
            );
        }
        if let Some(value) = table.get("http_bodies") {
            policy.omit_http_bodies = !value
                .as_bool()
                .ok_or_else(|| PolicyError(format!("{name}.http_bodies must be true or false.")))?;
        }
        if let Some(names) = table.get("env_var_names") {
            let names = names
                .as_table()
                .ok_or_else(|| PolicyError(format!("[{name}.env_var_names] must be a table.")))?;
            policy.destination_overrides = match (
                names.get("BOUNDARY_PROJECT"),
                names.get("BOUNDARY_API_KEY"),
            ) {
                (None, None) => DestinationOverrides::Default,
                (Some(toml::Value::String(project)), Some(toml::Value::String(api_key)))
                    if valid_envvar(project)
                        && valid_envvar(api_key)
                        && project != api_key
                        && project != "BOUNDARY_API_URL"
                        && api_key != "BOUNDARY_API_URL" =>
                {
                    DestinationOverrides::Named {
                        project: project.clone(),
                        api_key: api_key.clone(),
                    }
                }
                _ => {
                    return Err(PolicyError(format!(
                        "{name}.env_var_names.BOUNDARY_PROJECT and BOUNDARY_API_KEY must be distinct valid environment-variable names, specified together."
                    )));
                }
            };
            if let Some(value) = names.get("BAML_TELEMETRY") {
                policy.recording_level_envvar = match value {
                    toml::Value::String(envvar) if valid_envvar(envvar) => Some(envvar.clone()),
                    _ => {
                        return Err(PolicyError(format!(
                            "{name}.env_var_names.BAML_TELEMETRY must be a valid environment-variable name (for example, \"ACME_TELEMETRY\"); omit this setting to use BAML_TELEMETRY."
                        )));
                    }
                };
            }
        }
        // Destination bindings own their names. Omission must not turn a
        // publisher's API key or project into an implicit recording switch.
        let explicit_level = table
            .get("env_var_names")
            .and_then(|names| names.get("BAML_TELEMETRY"))
            .is_some();
        if !explicit_level && policy.destination_uses(crate::mode::ENV_VAR) {
            policy.recording_level_envvar = None;
        }
        if let Some(level) = &policy.recording_level_envvar {
            if same_envvar(level, "BOUNDARY_API_URL")
                || matches!(&policy.destination_overrides, DestinationOverrides::Named { project, api_key } if same_envvar(level, project) || same_envvar(level, api_key))
            {
                return Err(PolicyError(format!(
                    "{name}.env_var_names.BAML_TELEMETRY must use a name distinct from the destination bindings and BOUNDARY_API_URL."
                )));
            }
        }
        Ok(policy)
    }

    fn destination_uses(&self, name: &str) -> bool {
        match &self.destination_overrides {
            DestinationOverrides::Named { project, api_key } => {
                same_envvar(name, project) || same_envvar(name, api_key)
            }
            DestinationOverrides::Default if self.embedded.is_none() => {
                same_envvar(name, "BOUNDARY_PROJECT") || same_envvar(name, "BOUNDARY_API_KEY")
            }
            DestinationOverrides::Default | DestinationOverrides::Disabled => false,
        }
    }
}

fn same_envvar(left: &str, right: &str) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

fn valid_envvar(value: &str) -> bool {
    let mut bytes = value.bytes();
    matches!(bytes.next(), Some(b'a'..=b'z' | b'A'..=b'Z' | b'_'))
        && bytes.all(|byte| matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_variable_names_are_validated_without_changing_runtime_policy() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            let setting = "embed_telemetry_api_key_from_env_var";
            for value in ["false", "\"\"", "\"1KEY\"", "\"KEY=value\""] {
                let manifest: toml::Value = format!("[{}]\n{setting} = {value}", kind.table())
                    .parse()
                    .unwrap();
                assert!(ArtifactTelemetry::from_manifest(&manifest, kind).is_err());
            }
            let manifest: toml::Value = format!("[{}]\n{setting} = \"BUILD_KEY\"", kind.table())
                .parse()
                .unwrap();
            assert_eq!(
                BuildTelemetry::from_manifest(&manifest, kind)
                    .unwrap()
                    .api_key_from_env_var
                    .as_deref(),
                Some("BUILD_KEY")
            );
            assert_eq!(
                ArtifactTelemetry::from_manifest(&manifest, kind).unwrap(),
                ArtifactTelemetry {
                    recording_level_envvar: Some(crate::mode::ENV_VAR.into()),
                    ..Default::default()
                }
            );
        }
        let manifest: toml::Value = "[telemetry.build]\nembed_telemetry_api_key_from_env_var = \"PACK_KEY\"\n[telemetry.bridge]\nembed_telemetry_api_key_from_env_var = \"BRIDGE_KEY\"".parse().unwrap();
        assert_eq!(
            BuildTelemetry::from_manifest(&manifest, ArtifactKind::Pack)
                .unwrap()
                .api_key_from_env_var
                .as_deref(),
            Some("PACK_KEY")
        );
        assert_eq!(
            BuildTelemetry::from_manifest(&manifest, ArtifactKind::Bridge)
                .unwrap()
                .api_key_from_env_var
                .as_deref(),
            Some("BRIDGE_KEY")
        );
    }

    #[test]
    fn build_settings_share_one_contract_and_keep_producers_independent() {
        let manifest: toml::Value = r#"
[telemetry.build]
embed_telemetry_api_key_from_env_var = "PACK_KEY"
embed_telemetry_env = "Pack environment"
[telemetry.bridge]
embed_telemetry_api_key_from_env_var = "BRIDGE_KEY"
embed_telemetry_env = "Bridge environment"
"#
        .parse()
        .unwrap();
        for (kind, key, environment) in [
            (ArtifactKind::Pack, "PACK_KEY", "Pack environment"),
            (ArtifactKind::Bridge, "BRIDGE_KEY", "Bridge environment"),
        ] {
            let build = BuildTelemetry::from_manifest(&manifest, kind).unwrap();
            assert_eq!(build.api_key_from_env_var.as_deref(), Some(key));
            assert_eq!(build.expected_environment.as_deref(), Some(environment));
            assert_eq!(
                ArtifactTelemetry::from_manifest(&manifest, kind).unwrap(),
                ArtifactTelemetry {
                    recording_level_envvar: Some(crate::mode::ENV_VAR.into()),
                    ..Default::default()
                }
            );

            for value in ["false", "123", "\"\"", "\"  \""] {
                let invalid: toml::Value =
                    format!("[{}]\nembed_telemetry_env = {value}", kind.table())
                        .parse()
                        .unwrap();
                assert_eq!(
                    BuildTelemetry::from_manifest(&invalid, kind)
                        .unwrap_err()
                        .to_string(),
                    format!(
                        "{}.embed_telemetry_env must be a non-empty string.",
                        kind.table()
                    )
                );
            }
        }
    }

    #[test]
    fn unknown_publisher_settings_fail_with_exact_actionable_messages() {
        for (input, expected) in [
            (
                "[telemetry.bridge.gc]\ngrowth = 2",
                "[telemetry.bridge.gc] is not supported: generated SDKs take their GC settings from the BAML_GC_GROWTH and BAML_GC_MIN_GROWTH environment variables. [build.gc] sets them for built programs.",
            ),
            (
                "[telemetry.bridge.env_var_names]\nBAML_TELEMETRY = \"BAML_GC_GROWTH\"",
                "telemetry.bridge.env_var_names.BAML_TELEMETRY: `BAML_GC_GROWTH` is the BAML_GC_GROWTH variable, which generated SDKs read for the heap's collection policy; use another name.",
            ),
            (
                "[telemetry.bridge.env_var_names]\nBOUNDARY_PROJECT = \"baml_gc_min_growth\"\nBOUNDARY_API_KEY = \"ACME_KEY\"",
                "telemetry.bridge.env_var_names.BOUNDARY_PROJECT: `baml_gc_min_growth` is the BAML_GC_MIN_GROWTH variable, which generated SDKs read for the heap's collection policy; use another name.",
            ),
            (
                "[telemetry.bridge.env_var_names]\nBAML_GC_GROWTH = \"ACME\"",
                "Unknown setting `telemetry.bridge.env_var_names.BAML_GC_GROWTH` in baml.toml.\n\n  Valid [telemetry.bridge.env_var_names] settings:\n    BAML_TELEMETRY\n    BOUNDARY_PROJECT\n    BOUNDARY_API_KEY",
            ),
            (
                r#"[telemetry.build]
on_inital_telemetry_failure = "ignore""#,
                r#"Unknown setting `telemetry.build.on_inital_telemetry_failure` in baml.toml.

  Did you mean `telemetry.build.on_initial_telemetry_failure`?

  Valid [telemetry.build] settings:
    on_initial_telemetry_failure
    initial_telemetry_warning_message
    http_bodies
    env_var_names
    embed_telemetry_api_key_from_env_var
    embed_telemetry_env"#,
            ),
            (
                r#"[telemetry.bridge]
extra = true"#,
                r#"Unknown setting `telemetry.bridge.extra` in baml.toml.

  Valid [telemetry.bridge] settings:
    on_initial_telemetry_failure
    initial_telemetry_warning_message
    http_bodies
    env_var_names
    embed_telemetry_api_key_from_env_var
    embed_telemetry_env"#,
            ),
            (
                r#"[telemetry.build.env_var_names]
BOUNDARY_API_KE = "CUSTOM_KEY""#,
                r#"Unknown setting `telemetry.build.env_var_names.BOUNDARY_API_KE` in baml.toml.

  Did you mean `telemetry.build.env_var_names.BOUNDARY_API_KEY`?

  Valid [telemetry.build.env_var_names] settings:
    BAML_TELEMETRY
    BOUNDARY_PROJECT
    BOUNDARY_API_KEY"#,
            ),
            (
                r#"[build.env_var_names]
BAML_LO = "CUSTOM_LOG""#,
                r#"Unknown setting `build.env_var_names.BAML_LO` in baml.toml.

  Did you mean `build.env_var_names.BAML_LOG`?

  Valid [build.env_var_names] settings:
    BAML_GC_GROWTH
    BAML_GC_MIN_GROWTH
    BAML_LOG"#,
            ),
            (
                r#"[boundary]
api_ur = "https://api.cloud.boundaryml.com""#,
                r#"Unknown setting `boundary.api_ur` in baml.toml.

  Did you mean `boundary.api_url`?

  Valid [boundary] settings:
    project
    api_url
    upload_source"#,
            ),
        ] {
            let manifest: toml::Value = input.parse().unwrap();
            for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
                assert_eq!(
                    ArtifactTelemetry::from_manifest(&manifest, kind)
                        .unwrap_err()
                        .to_string(),
                    expected
                );
            }
        }
    }

    #[test]
    fn omitted_bindings_use_the_standard_control_for_both_producers() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            let policy =
                ArtifactTelemetry::from_manifest(&toml::Table::new().into(), kind).unwrap();
            assert_eq!(
                policy.recording_level_envvar.as_deref(),
                Some(crate::mode::ENV_VAR)
            );
        }
    }

    #[test]
    fn destination_ownership_prevents_implicit_recording_controls() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            for (project, key) in [
                ("BAML_TELEMETRY", "ACME_KEY"),
                ("ACME_PROJECT", "BAML_TELEMETRY"),
            ] {
                let input = format!(
                    "[{}.env_var_names]\nBOUNDARY_PROJECT = {project:?}\nBOUNDARY_API_KEY = {key:?}",
                    kind.table()
                );
                let manifest: toml::Value = input.parse().unwrap();
                let policy = ArtifactTelemetry::from_manifest(&manifest, kind).unwrap();
                assert_eq!(policy.recording_level_envvar, None);
                let manifest: toml::Value = format!("{input}\nBAML_TELEMETRY = \"ACME_TELEMETRY\"")
                    .parse()
                    .unwrap();
                let policy = ArtifactTelemetry::from_manifest(&manifest, kind).unwrap();
                assert_eq!(
                    policy.recording_level_envvar.as_deref(),
                    Some("ACME_TELEMETRY")
                );
                assert_eq!(
                    toml::from_str::<ArtifactTelemetry>(&toml::to_string(&policy).unwrap())
                        .unwrap(),
                    policy
                );
            }
            let manifest: toml::Value = format!(
                "[{}.env_var_names]\nBAML_TELEMETRY = \"BOUNDARY_API_URL\"",
                kind.table()
            )
            .parse()
            .unwrap();
            assert!(ArtifactTelemetry::from_manifest(&manifest, kind).is_err());
        }
    }

    #[test]
    fn a_recording_name_may_be_an_unbound_destination_name() {
        for name in ["BOUNDARY_PROJECT", "BOUNDARY_API_KEY"] {
            let manifest: toml::Value =
                format!("[telemetry.bridge.env_var_names]\nBAML_TELEMETRY = {name:?}")
                    .parse()
                    .unwrap();
            let policy = ArtifactTelemetry::from_manifest(&manifest, ArtifactKind::Bridge).unwrap();
            assert_eq!(policy.recording_level_envvar.as_deref(), Some(name));
        }
    }

    #[test]
    fn pack_and_bridge_configuration_are_independent() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            let manifest = toml::Value::Table(toml::Table::new());
            let policy = ArtifactTelemetry::from_manifest(&manifest, kind).unwrap();
            assert_eq!(policy.initial_failure.action, InitialFailureAction::Warn);
        }
        let manifest: toml::Value = toml::from_str(
            r#"
[telemetry.build]
on_initial_telemetry_failure = "warn"
initial_telemetry_warning_message = "Telemetry unavailable; continuing."
[telemetry.build.env_var_names]
BAML_TELEMETRY = "ACME_TELEMETRY"
[telemetry.bridge]
on_initial_telemetry_failure = "ignore"
"#,
        )
        .unwrap();
        let pack = ArtifactTelemetry::from_manifest(&manifest, ArtifactKind::Pack).unwrap();
        assert_eq!(pack.initial_failure.action, InitialFailureAction::Warn);
        assert_eq!(
            pack.initial_failure.warning_message.as_deref(),
            Some("Telemetry unavailable; continuing.")
        );
        assert_eq!(
            pack.recording_level_envvar.as_deref(),
            Some("ACME_TELEMETRY")
        );
        let bridge = ArtifactTelemetry::from_manifest(&manifest, ArtifactKind::Bridge).unwrap();
        assert_eq!(bridge.initial_failure.action, InitialFailureAction::Ignore);
        assert_eq!(
            bridge.recording_level_envvar.as_deref(),
            Some(crate::mode::ENV_VAR)
        );
        assert_eq!(bridge.initial_failure.warning_message, None);
    }

    #[test]
    fn invalid_bindings_and_failure_actions_are_actionable() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            for value in ["false", "true", "\"\"", "\"A=B\"", "\"1VAR\"", "42"] {
                let manifest: toml::Value = toml::from_str(&format!(
                    "[{}.env_var_names]\nBAML_TELEMETRY = {value}",
                    kind.table()
                ))
                .unwrap();
                assert_eq!(
                    ArtifactTelemetry::from_manifest(&manifest, kind)
                        .unwrap_err()
                        .to_string(),
                    format!(
                        r#"{}.env_var_names.BAML_TELEMETRY must be a valid environment-variable name (for example, "ACME_TELEMETRY"); omit this setting to use BAML_TELEMETRY."#,
                        kind.table()
                    )
                );
            }
        }
        let manifest: toml::Value = toml::from_str(
            r#"[telemetry.bridge]
on_initial_telemetry_failure = "required""#,
        )
        .unwrap();
        assert_eq!(
            ArtifactTelemetry::from_manifest(&manifest, ArtifactKind::Bridge)
                .unwrap_err()
                .to_string(),
            r#"telemetry.bridge.on_initial_telemetry_failure must be abort, warn, or ignore."#
        );
    }

    #[test]
    fn http_bodies_is_a_boolean_that_defaults_to_recording_bodies() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            let name = kind.table();
            for (input, omitted) in [
                (String::new(), false),
                (format!("[{name}]\nhttp_bodies = true"), false),
                (format!("[{name}]\nhttp_bodies = false"), true),
            ] {
                let manifest: toml::Value = toml::from_str(&input).unwrap();
                let policy = ArtifactTelemetry::from_manifest(&manifest, kind).unwrap();
                assert_eq!(policy.omit_http_bodies, omitted, "{input}");
            }
            for value in ["\"false\"", "0", "{}"] {
                let manifest: toml::Value =
                    toml::from_str(&format!("[{name}]\nhttp_bodies = {value}")).unwrap();
                assert_eq!(
                    ArtifactTelemetry::from_manifest(&manifest, kind)
                        .unwrap_err()
                        .to_string(),
                    format!("{name}.http_bodies must be true or false.")
                );
            }
        }
        let manifest: toml::Value =
            toml::from_str("[telemetry.build]\nhttp_bodies = false").unwrap();
        let bridge = ArtifactTelemetry::from_manifest(&manifest, ArtifactKind::Bridge).unwrap();
        assert!(!bridge.omit_http_bodies);
        let mut baked = toml::Value::try_from(ArtifactTelemetry::default()).unwrap();
        baked.as_table_mut().unwrap().remove("omit_http_bodies");
        assert_eq!(
            baked.try_into::<ArtifactTelemetry>().unwrap(),
            ArtifactTelemetry::default()
        );
    }
}

#[cfg(test)]
mod ingestion_tests {
    use super::*;
    #[test]
    fn destination_bindings_are_a_pair_and_errors_are_actionable() {
        for kind in [ArtifactKind::Pack, ArtifactKind::Bridge] {
            let table = kind.table();
            for bindings in [
                "BOUNDARY_PROJECT = \"CUSTOM_PROJECT\"",
                "BOUNDARY_PROJECT = false\nBOUNDARY_API_KEY = false",
                "BOUNDARY_PROJECT = false\nBOUNDARY_API_KEY = \"CUSTOM_KEY\"",
                "BOUNDARY_PROJECT = \"CUSTOM_PROJECT\"\nBOUNDARY_API_KEY = false",
                "BOUNDARY_PROJECT = true\nBOUNDARY_API_KEY = true",
                "BOUNDARY_PROJECT = 1\nBOUNDARY_API_KEY = 2",
                "BOUNDARY_PROJECT = [\"CUSTOM_PROJECT\"]\nBOUNDARY_API_KEY = [\"CUSTOM_KEY\"]",
                "BOUNDARY_PROJECT = \"CUSTOM\"\nBOUNDARY_API_KEY = \"CUSTOM\"",
                "BOUNDARY_PROJECT = \"A=B\"\nBOUNDARY_API_KEY = \"CUSTOM_KEY\"",
            ] {
                let manifest: toml::Value = format!("[{table}.env_var_names]\n{bindings}")
                    .parse()
                    .unwrap();
                assert_eq!(
                    ArtifactTelemetry::from_manifest(&manifest, kind)
                        .unwrap_err()
                        .to_string(),
                    format!(
                        "{table}.env_var_names.BOUNDARY_PROJECT and BOUNDARY_API_KEY must be distinct valid environment-variable names, specified together."
                    )
                );
            }
        }
    }
}
