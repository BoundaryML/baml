use std::ffi::OsString;

pub use bex_heap::gc_policy::{GcSettingError, GcSettings, Growth, parse_min_growth};

pub const GROWTH_ENV_VAR: &str = "BAML_GC_GROWTH";
pub const MIN_GROWTH_ENV_VAR: &str = "BAML_GC_MIN_GROWTH";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GcConfig {
    pub growth: Option<Growth>,
    pub min_growth: Option<usize>,
    pub growth_env_var: Option<String>,
    pub min_growth_env_var: Option<String>,
}

impl Default for GcConfig {
    fn default() -> Self {
        Self {
            growth: None,
            min_growth: None,
            growth_env_var: Some(GROWTH_ENV_VAR.to_owned()),
            min_growth_env_var: Some(MIN_GROWTH_ENV_VAR.to_owned()),
        }
    }
}

impl GcConfig {
    pub fn fixed(settings: GcSettings) -> Self {
        Self {
            growth: Some(settings.growth()),
            min_growth: Some(settings.min_growth()),
            growth_env_var: None,
            min_growth_env_var: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GcConfigError {
    #[error("invalid GC setting: {0}")]
    Env(#[from] baml_env::EnvError),
    #[error("invalid GC setting {source_name}: {error}")]
    Value {
        source_name: String,
        error: GcSettingError,
    },
}

impl GcConfig {
    pub fn resolve(&self) -> Result<GcSettings, GcConfigError> {
        self.resolve_with(baml_env::os_var)
    }

    pub fn resolve_with(
        &self,
        mut read: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<GcSettings, GcConfigError> {
        let defaults = GcSettings::default();
        let mut env = |name: Option<&String>| match name {
            Some(name) => baml_env::string_from(name, read(name)),
            None => Ok(None),
        };
        let at = |source_name: &str| {
            let source_name = source_name.to_owned();
            move |error| GcConfigError::Value { source_name, error }
        };

        let growth = match (env(self.growth_env_var.as_ref())?, &self.growth_env_var) {
            (Some(text), Some(name)) => Growth::parse(&text).map_err(at(name))?,
            _ => self.growth.unwrap_or(defaults.growth()),
        };
        let (min_growth, min_source) = match (
            env(self.min_growth_env_var.as_ref())?,
            &self.min_growth_env_var,
        ) {
            (Some(text), Some(name)) => (parse_min_growth(&text).map_err(at(name))?, name.as_str()),
            _ => (
                self.min_growth.unwrap_or(defaults.min_growth()),
                "[pack.gc] min_growth",
            ),
        };
        GcSettings::new(growth, min_growth).map_err(at(min_source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl FnMut(&str) -> Option<OsString> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| OsString::from(value))
        }
    }

    fn growth(text: &str) -> Growth {
        Growth::parse(text).unwrap()
    }

    #[test]
    fn unset_means_todays_policy() {
        let settings = GcConfig::default().resolve_with(env(&[])).unwrap();
        assert_eq!(settings, GcSettings::default());
        assert_eq!(settings.growth(), growth("4"));
        assert_eq!(settings.min_growth(), 8 * MIB);
    }

    #[test]
    fn environment_beats_baked_beats_default_per_setting() {
        let baked = GcConfig {
            growth: Some(growth("2")),
            min_growth: Some(16 * MIB),
            ..GcConfig::default()
        };
        let settings = baked.resolve_with(env(&[])).unwrap();
        assert_eq!(
            (settings.growth(), settings.min_growth()),
            (growth("2"), 16 * MIB)
        );

        let settings = baked.resolve_with(env(&[(GROWTH_ENV_VAR, "0.5")])).unwrap();
        assert_eq!(
            (settings.growth(), settings.min_growth()),
            (growth("0.5"), 16 * MIB)
        );
        let settings = baked
            .resolve_with(env(&[(MIN_GROWTH_ENV_VAR, "2MiB")]))
            .unwrap();
        assert_eq!(
            (settings.growth(), settings.min_growth()),
            (growth("2"), 2 * MIB)
        );

        let half = GcConfig {
            min_growth: Some(4 * MIB),
            ..GcConfig::default()
        };
        let settings = half.resolve_with(env(&[])).unwrap();
        assert_eq!(
            (settings.growth(), settings.min_growth()),
            (growth("4"), 4 * MIB)
        );

        let settings = baked
            .resolve_with(env(&[(GROWTH_ENV_VAR, "  "), (MIN_GROWTH_ENV_VAR, "")]))
            .unwrap();
        assert_eq!(
            (settings.growth(), settings.min_growth()),
            (growth("2"), 16 * MIB)
        );
    }

    #[test]
    fn a_packed_program_reads_only_the_names_it_carries() {
        let renamed = GcConfig {
            growth_env_var: Some("ACME_GC_GROWTH".into()),
            min_growth_env_var: Some("ACME_GC_MIN".into()),
            ..GcConfig::default()
        };
        let settings = renamed
            .resolve_with(env(&[
                (GROWTH_ENV_VAR, "not a number"),
                (MIN_GROWTH_ENV_VAR, "0"),
                ("ACME_GC_GROWTH", "1.5"),
            ]))
            .unwrap();
        assert_eq!(settings.growth(), growth("1.5"));
        assert_eq!(settings.min_growth(), 8 * MIB);
    }

    #[test]
    fn fixed_settings_read_nothing() {
        let settings = GcSettings::new(growth("1.5"), 4 * MIB).unwrap();
        let resolved = GcConfig::fixed(settings)
            .resolve_with(|name| panic!("read {name}"))
            .unwrap();
        assert_eq!(resolved, settings);
        assert_eq!(
            GcConfig::fixed(GcSettings::default())
                .resolve_with(env(&[(GROWTH_ENV_VAR, "fast"), (MIN_GROWTH_ENV_VAR, "0")]))
                .unwrap(),
            GcSettings::default()
        );
    }

    #[test]
    fn a_bad_variable_is_an_error_that_names_it() {
        for (name, value) in [
            (GROWTH_ENV_VAR, "fast"),
            (GROWTH_ENV_VAR, "0.2"),
            (GROWTH_ENV_VAR, "0"),
            (GROWTH_ENV_VAR, "-1"),
            (GROWTH_ENV_VAR, "1001"),
            (GROWTH_ENV_VAR, "2.555"),
            (MIN_GROWTH_ENV_VAR, "0"),
            (MIN_GROWTH_ENV_VAR, "0MiB"),
            (MIN_GROWTH_ENV_VAR, "512KiB"),
            (MIN_GROWTH_ENV_VAR, "32"),
            (MIN_GROWTH_ENV_VAR, "32MB"),
            (MIN_GROWTH_ENV_VAR, "lots"),
            (MIN_GROWTH_ENV_VAR, "99999999999GiB"),
        ] {
            let error = GcConfig::default()
                .resolve_with(env(&[(name, value)]))
                .expect_err(value);
            assert!(
                matches!(&error, GcConfigError::Value { source_name, .. } if source_name == name),
                "{value}: {error:?}"
            );
            let message = error.to_string();
            assert!(message.contains(name), "{message}");
        }
        let message = GcConfig::default()
            .resolve_with(env(&[(MIN_GROWTH_ENV_VAR, "32MB")]))
            .unwrap_err()
            .to_string();
        assert!(message.contains("MiB"), "{message}");
    }
}
