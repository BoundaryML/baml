//! The heap collection policy a publisher bakes into a packed program.
//!
//! ```toml
//! [build.gc]
//! growth = 2          # a multiple of the data that survived; 0.25 to 1000
//! min_growth = "4MiB" # B, KiB, MiB or GiB; at least 1MiB
//!
//! [build.env_var_names]  # optional: the names the program reads instead
//! BAML_GC_GROWTH = "ACME_GC_GROWTH"
//! BAML_GC_MIN_GROWTH = "ACME_GC_MIN_GROWTH"
//! ```
//!
//! Values stay unset when the manifest omits them, so the runtime's default
//! (or a future default derived from the deployment's memory limit) applies.
//! The program always reads the two variables it carries, standard or
//! renamed: an operator can override the publisher, as with `BAML_TELEMETRY`.
use bex_engine::gc_settings::{
    GROWTH_ENV_VAR, GcConfig, GcSettings, Growth, MIN_GROWTH_ENV_VAR, parse_min_growth,
};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::pack_env::{taken_names, valid_env_var};

/// Serialized in [`crate::PackEnvelope`]. Raw numbers, validated again when the
/// host turns them into an engine config, since a decoded artifact can bypass
/// [`PackGc::from_manifest`].
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct PackGc {
    /// `growth` in hundredths (`2.5` is 250); `None` when not set.
    pub growth_hundredths: Option<u32>,
    /// `min_growth` in bytes; `None` when not set.
    pub min_growth_bytes: Option<u64>,
    /// The variable that overrides `growth` at startup.
    pub growth_env_var: String,
    /// The variable that overrides `min_growth` at startup.
    pub min_growth_env_var: String,
}

impl Default for PackGc {
    fn default() -> Self {
        Self {
            growth_hundredths: None,
            min_growth_bytes: None,
            growth_env_var: GROWTH_ENV_VAR.to_owned(),
            min_growth_env_var: MIN_GROWTH_ENV_VAR.to_owned(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct PackGcError(pub String);

const GC_FIELDS: &[&str] = &["growth", "min_growth"];

impl PackGc {
    /// Read `[build.gc]` and the GC entries of `[build.env_var_names]`.
    pub fn from_manifest(manifest: &toml::Value) -> Result<Self, PackGcError> {
        if let Some(pack) = manifest.get("pack").and_then(toml::Value::as_table) {
            if pack.contains_key("gc") {
                return Err(PackGcError(
                    "`[pack.gc]` in baml.toml was renamed to `[build.gc]`; move your GC settings under `[build.gc]`."
                        .into(),
                ));
            }
            if let Some(names) = pack.get("env_var_names").and_then(toml::Value::as_table) {
                for key in [GROWTH_ENV_VAR, MIN_GROWTH_ENV_VAR] {
                    if names.contains_key(key) {
                        return Err(PackGcError(format!(
                            "`[pack.env_var_names].{key}` in baml.toml was renamed to `[build.env_var_names].{key}`; move it under `[build.env_var_names]`."
                        )));
                    }
                }
            }
        }
        let mut gc = Self::default();
        if let Some(build) = manifest.get("build").and_then(toml::Value::as_table) {
            if let Some(table) = build.get("gc") {
                let table = table
                    .as_table()
                    .ok_or_else(|| PackGcError("[build.gc] must be a table.".into()))?;
                if let Some(field) = table.keys().find(|key| !GC_FIELDS.contains(&key.as_str())) {
                    return Err(PackGcError(format!(
                        "Unknown setting `build.gc.{field}` in baml.toml.\n\n  Valid [build.gc] settings:\n    growth      a multiple of the data that survived, 0.25 to 1000 (default 4)\n    min_growth  a size such as \"4MiB\", at least 1MiB (default 8MiB)"
                    )));
                }
                let fail = |key: &str, error: &dyn std::fmt::Display| {
                    PackGcError(format!("build.gc.{key}: {error}"))
                };
                if let Some(toml::Value::String(text)) = table.get("growth") {
                    let example = Growth::parse(text)
                        .map_or_else(|_| "2.5".to_owned(), |growth| growth.to_string());
                    return Err(PackGcError(format!(
                        "build.gc.growth: growth is a number, not a string; write `growth = {example}` without quotes."
                    )));
                }
                let growth = table
                    .get("growth")
                    .map(|value| match value {
                        toml::Value::Integer(whole) => u32::try_from(*whole)
                            .ok()
                            .and_then(|whole| whole.checked_mul(100))
                            .map_or_else(
                                || Growth::parse(&whole.to_string()),
                                Growth::from_hundredths,
                            ),
                        toml::Value::Float(value) => Growth::from_f64(*value),
                        _ => Err(bex_engine::gc_settings::GcSettingError::InvalidGrowth {
                            text: value.to_string(),
                        }),
                    })
                    .transpose()
                    .map_err(|error| fail("growth", &error))?;
                let min_growth = table
                    .get("min_growth")
                    .map(|value| match value {
                        toml::Value::String(text) => parse_min_growth(text),
                        toml::Value::Integer(bytes) => parse_min_growth(&bytes.to_string()),
                        _ => parse_min_growth(&value.to_string()),
                    })
                    .transpose()
                    .map_err(|error| fail("min_growth", &error))?;
                if let Some(min_growth) = min_growth {
                    GcSettings::new(growth.unwrap_or(Growth::DEFAULT), min_growth)
                        .map_err(|error| fail("min_growth", &error))?;
                }
                gc.growth_hundredths = growth.map(Growth::hundredths);
                gc.min_growth_bytes = min_growth.map(|bytes| bytes as u64);
            }
            if let Some(names) = build.get("env_var_names").and_then(toml::Value::as_table) {
                for (key, output) in [
                    (GROWTH_ENV_VAR, &mut gc.growth_env_var),
                    (MIN_GROWTH_ENV_VAR, &mut gc.min_growth_env_var),
                ] {
                    let Some(value) = names.get(key) else {
                        continue;
                    };
                    let name = value
                        .as_str()
                        .filter(|name| valid_env_var(name))
                        .ok_or_else(|| {
                            PackGcError(format!(
                                "build.env_var_names.{key} must be a valid environment-variable name (for example, \"ACME_GC\"); omit it to use {key}."
                            ))
                        })?;
                    name.clone_into(output);
                }
                // A GC variable renamed to the other one's standard name would read
                // a value meant for the other setting (a swap of the two included).
                for (key, name, other) in [
                    (GROWTH_ENV_VAR, &gc.growth_env_var, MIN_GROWTH_ENV_VAR),
                    (MIN_GROWTH_ENV_VAR, &gc.min_growth_env_var, GROWTH_ENV_VAR),
                ] {
                    if name.eq_ignore_ascii_case(other) {
                        return Err(PackGcError(format!(
                            "build.env_var_names.{key}: `{name}` is the standard name of the other GC variable; use a name of its own (for example, \"ACME_{}\").",
                            &key["BAML_".len()..]
                        )));
                    }
                }
                if gc
                    .growth_env_var
                    .eq_ignore_ascii_case(&gc.min_growth_env_var)
                {
                    return Err(PackGcError(format!(
                        "build.env_var_names: BAML_GC_GROWTH and BAML_GC_MIN_GROWTH both map to `{}`; use distinct names.",
                        gc.growth_env_var
                    )));
                }
            }
        }
        // Always check collisions against `[telemetry.build.env_var_names]` and
        // other bindings, even when `[build]` or `[build.env_var_names]` is
        // absent and GC vars use their defaults.
        let taken = taken_names(manifest, &[GROWTH_ENV_VAR, MIN_GROWTH_ENV_VAR]);
        for name in [&gc.growth_env_var, &gc.min_growth_env_var] {
            if taken.iter().any(|other| other.eq_ignore_ascii_case(name)) {
                return Err(PackGcError(format!(
                    "build.env_var_names: `{name}` is already used by another binding; the GC variables need names of their own."
                )));
            }
        }
        Ok(gc)
    }

    /// The engine input for this program. Fails on values no manifest could
    /// have produced.
    pub fn engine_config(&self) -> Result<GcConfig, PackGcError> {
        let corrupt = |error: &dyn std::fmt::Display| {
            PackGcError(format!("packed program has an invalid GC setting: {error}"))
        };
        let growth = self
            .growth_hundredths
            .map(Growth::from_hundredths)
            .transpose()
            .map_err(|error| corrupt(&error))?;
        let min_growth = self
            .min_growth_bytes
            .map(|bytes| {
                let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
                GcSettings::new(growth.unwrap_or(Growth::DEFAULT), bytes).map(|_| bytes)
            })
            .transpose()
            .map_err(|error| corrupt(&error))?;
        for name in [&self.growth_env_var, &self.min_growth_env_var] {
            if !valid_env_var(name) {
                return Err(corrupt(&format_args!("`{name}` is not a variable name")));
            }
        }
        Ok(GcConfig {
            growth,
            min_growth,
            growth_env_var: Some(self.growth_env_var.clone()),
            min_growth_env_var: Some(self.min_growth_env_var.clone()),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    const MIB: u64 = 1024 * 1024;

    fn parse(text: &str) -> Result<PackGc, PackGcError> {
        PackGc::from_manifest(&text.parse::<toml::Value>().unwrap())
    }

    #[test]
    fn omitted_settings_stay_unset() {
        for manifest in [
            "",
            "[package]\nname = \"x\"",
            "[telemetry.build]\nhttp_bodies = false",
        ] {
            assert_eq!(parse(manifest).unwrap(), PackGc::default());
        }
    }

    #[test]
    fn values_and_formats() {
        for (growth, hundredths) in [("4", 400), ("2.5", 250), ("0.25", 25), ("1000", 100_000)] {
            let gc = parse(&format!("[build.gc]\ngrowth = {growth}")).unwrap();
            assert_eq!(gc.growth_hundredths, Some(hundredths), "{growth}");
            assert_eq!(gc.min_growth_bytes, None);
        }
        for (size, bytes) in [
            ("\"32MiB\"", 32 * MIB),
            ("\"8 mib\"", 8 * MIB),
            ("\"1024KiB\"", MIB),
            ("\"2GiB\"", 2048 * MIB),
            ("\"1048576B\"", MIB),
            ("1048576", MIB),
        ] {
            let gc = parse(&format!("[build.gc]\nmin_growth = {size}")).unwrap();
            assert_eq!(gc.min_growth_bytes, Some(bytes), "{size}");
        }
    }

    #[test]
    fn values_that_cannot_work_fail_the_pack() {
        for (setting, expect) in [
            ("growth = 0.2", "0.25 to 1000"),
            ("growth = 0", "0.25 to 1000"),
            ("growth = -1", "growth"),
            ("growth = 1001", "0.25 to 1000"),
            ("growth = 2.555", "two decimals"),
            ("growth = \"2\"", "growth"),
            ("growth = nan", "growth"),
            ("min_growth = 0", "1 MiB"),
            ("min_growth = 32", "add a unit"),
            ("min_growth = \"0MiB\"", "at least 1 MiB"),
            ("min_growth = \"512KiB\"", "at least 1 MiB"),
            ("min_growth = \"32MB\"", "MiB"),
            ("min_growth = \"32 megs\"", "not a size"),
            ("min_growth = 1.5", "not a size"),
            (
                "min_budget = \"32MiB\"",
                "Unknown setting `build.gc.min_budget`",
            ),
        ] {
            let error = parse(&format!("[build.gc]\n{setting}"))
                .expect_err(setting)
                .0;
            assert!(error.contains(expect), "{setting}: {error}");
        }
        assert!(parse("[build]\ngc = 4").unwrap_err().0.contains("table"));
    }

    #[test]
    fn variables_can_be_renamed_but_not_shared() {
        let gc = parse(
            "[build.env_var_names]\nBAML_GC_GROWTH = \"ACME_GC_GROWTH\"\nBAML_GC_MIN_GROWTH = \"ACME_GC_MIN\"",
        )
        .unwrap();
        assert_eq!(gc.growth_env_var, "ACME_GC_GROWTH");
        assert_eq!(gc.min_growth_env_var, "ACME_GC_MIN");
        for names in [
            "[build.env_var_names]\nBAML_GC_GROWTH = \"1BAD\"",
            "[build.env_var_names]\nBAML_GC_GROWTH = false",
            "[build.env_var_names]\nBAML_GC_GROWTH = \"BAML_TELEMETRY\"",
            "[build.env_var_names]\nBAML_GC_GROWTH = \"BAML_GC_MIN_GROWTH\"",
            "[build.env_var_names]\nBAML_GC_MIN_GROWTH = \"BOUNDARY_API_KEY\"",
            "[build.env_var_names]\nBAML_GC_MIN_GROWTH = \"BAML_CONTEXT\"",
            "[telemetry.build.env_var_names]\nBAML_TELEMETRY = \"ACME\"\n[build.env_var_names]\nBAML_GC_GROWTH = \"ACME\"",
        ] {
            assert!(parse(names).is_err(), "{names}");
        }
    }

    #[test]
    fn exact_messages_for_a_quoted_growth_and_a_swapped_name() {
        assert_eq!(
            parse("[build.gc]\ngrowth = \"2.5\"").unwrap_err().0,
            "build.gc.growth: growth is a number, not a string; write `growth = 2.5` without quotes."
        );
        assert_eq!(
            parse("[build.gc]\ngrowth = \"3\"").unwrap_err().0,
            "build.gc.growth: growth is a number, not a string; write `growth = 3` without quotes."
        );
        assert_eq!(
            parse("[build.gc]\ngrowth = \"fast\"").unwrap_err().0,
            "build.gc.growth: growth is a number, not a string; write `growth = 2.5` without quotes."
        );
        // Exact values with trailing zeros are fine.
        assert_eq!(
            parse("[build.gc]\ngrowth = 2.500")
                .unwrap()
                .growth_hundredths,
            Some(250)
        );
        assert!(parse("[build.gc]\ngrowth = 2.675").is_err());

        let swap = "[build.env_var_names]\nBAML_GC_GROWTH = \"BAML_GC_MIN_GROWTH\"\nBAML_GC_MIN_GROWTH = \"BAML_GC_GROWTH\"";
        assert_eq!(
            parse(swap).unwrap_err().0,
            "build.env_var_names.BAML_GC_GROWTH: `BAML_GC_MIN_GROWTH` is the standard name of the other GC variable; use a name of its own (for example, \"ACME_GC_GROWTH\")."
        );
        assert_eq!(
            parse("[build.env_var_names]\nBAML_GC_MIN_GROWTH = \"BAML_GC_GROWTH\"")
                .unwrap_err()
                .0,
            "build.env_var_names.BAML_GC_MIN_GROWTH: `BAML_GC_GROWTH` is the standard name of the other GC variable; use a name of its own (for example, \"ACME_GC_MIN_GROWTH\")."
        );
        // Like telemetry's renames, any well-formed name is accepted, `PATH`
        // included: names are checked for shape and collisions only.
        assert_eq!(
            parse("[build.env_var_names]\nBAML_GC_GROWTH = \"PATH\"")
                .unwrap()
                .growth_env_var,
            "PATH"
        );
    }

    /// What the host does with the envelope: the baked values reach the heap's
    /// settings, the carried names override them, and anything else is ignored.
    #[test]
    fn the_host_reads_baked_values_under_the_carried_names() {
        let gc = parse(
            "[build.gc]\ngrowth = 1.5\nmin_growth = \"16MiB\"\n[build.env_var_names]\nBAML_GC_GROWTH = \"ACME_GC_GROWTH\"",
        )
        .unwrap();
        let decoded = borsh::from_slice::<PackGc>(&borsh::to_vec(&gc).unwrap()).unwrap();
        assert_eq!(decoded, gc);
        let config = decoded.engine_config().unwrap();
        let resolve = |vars: &[(&str, &str)]| {
            let vars: Vec<(String, String)> = vars
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            config.resolve_with(|name| {
                vars.iter()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| OsString::from(value))
            })
        };
        let settings = resolve(&[("BAML_GC_GROWTH", "nonsense")]).unwrap();
        assert_eq!(settings.growth(), Growth::parse("1.5").unwrap());
        assert_eq!(settings.min_growth(), 16 * 1024 * 1024);
        let settings = resolve(&[("ACME_GC_GROWTH", "3"), ("BAML_GC_MIN_GROWTH", "2MiB")]).unwrap();
        assert_eq!(settings.growth(), Growth::parse("3").unwrap());
        assert_eq!(settings.min_growth(), 2 * 1024 * 1024);
        assert!(resolve(&[("ACME_GC_GROWTH", "0.1")]).is_err());
    }

    #[test]
    fn a_corrupt_envelope_is_refused() {
        for gc in [
            PackGc {
                growth_hundredths: Some(10),
                ..PackGc::default()
            },
            PackGc {
                min_growth_bytes: Some(0),
                ..PackGc::default()
            },
            PackGc {
                growth_env_var: "NOT A NAME".into(),
                ..PackGc::default()
            },
        ] {
            assert!(gc.engine_config().is_err(), "{gc:?}");
        }
    }

    #[test]
    fn telemetry_rename_colliding_with_default_gc_var_is_rejected_without_build_table() {
        let manifest: toml::Value = toml::from_str(
            r#"
[telemetry.build.env_var_names]
BAML_TELEMETRY = "BAML_GC_GROWTH"
"#,
        )
        .unwrap();
        let err = PackGc::from_manifest(&manifest).unwrap_err();
        assert!(
            err.0.contains("BAML_GC_GROWTH"),
            "expected GC collision error, got: {}",
            err.0
        );
    }
}
