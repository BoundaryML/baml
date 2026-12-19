use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

pub mod agent {

    use std::ffi::OsString;

    use super::EnvError;

    pub const DISABLE_AGENT_DETECTION_ENV: &str = "DEV_BAML_CLI_DISABLE_AGENT_DETECTION";

    const AGENT_ENV_VARS: &[(&str, &str)] = &[
        ("CLAUDECODE", "claude"),
        ("CODEX_SANDBOX", "codex"),
        ("PI_CODING_AGENT", "pi"),
        ("OPENCODE_CLIENT", "opencode"),
        ("CURSOR_TRACE_ID", "cursor"),
        ("REPL_ID", "replit"),
        ("ANTIGRAVITY_AGENT", "antigravity"),
    ];

    pub fn detect() -> Result<Option<String>, EnvError> {
        detect_with(super::os_var)
    }

    pub fn detect_with(
        mut read: impl FnMut(&str) -> Option<OsString>,
    ) -> Result<Option<String>, EnvError> {
        if super::bool_from(
            DISABLE_AGENT_DETECTION_ENV,
            read(DISABLE_AGENT_DETECTION_ENV),
        )? == Some(true)
        {
            return Ok(None);
        }
        if let Some(name) = read("AI_AGENT")
            .and_then(|value| value.into_string().ok())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty() && value != "0")
        {
            return Ok(Some(name));
        }

        for &(variable, harness) in AGENT_ENV_VARS {
            if read(variable).is_some_and(|value| !value.is_empty() && value != "0") {
                return Ok(Some(harness.to_owned()));
            }
        }

        Ok(read("AGENT")
            .filter(|value| !value.is_empty() && value != "0")
            .map(|_| "unknown".to_owned()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn every_existing_marker_has_a_bounded_label() {
            for &(marker, label) in AGENT_ENV_VARS {
                assert_eq!(
                    detect_with(|name| (name == marker).then(|| "private-session-value".into()))
                        .unwrap()
                        .as_deref(),
                    Some(label)
                );
                for value in ["", "0"] {
                    assert_eq!(
                        detect_with(|name| (name == marker).then(|| value.into())),
                        Ok(None)
                    );
                }
            }
            assert_eq!(detect_with(|_| None), Ok(None));
            assert_eq!(
                detect_with(|name| (name == "AGENT").then(|| "false".into()))
                    .unwrap()
                    .as_deref(),
                Some("unknown")
            );
        }

        #[test]
        fn explicit_harness_wins_over_named_markers() {
            assert_eq!(
                detect_with(|name| match name {
                    "AI_AGENT" => Some(" custom-harness ".into()),
                    "CURSOR_TRACE_ID" => Some("private-session-value".into()),
                    _ => None,
                })
                .unwrap()
                .as_deref(),
                Some("custom-harness")
            );
            assert_eq!(
                detect_with(
                    |name| matches!(name, "CLAUDECODE" | "CODEX_SANDBOX").then(|| "1".into())
                )
                .unwrap()
                .as_deref(),
                Some("claude")
            );
        }

        #[test]
        fn empty_explicit_names_fall_back_to_markers() {
            for value in ["", "  ", "0", " 0 "] {
                assert_eq!(
                    detect_with(|name| match name {
                        "AI_AGENT" => Some(value.into()),
                        "CODEX_SANDBOX" | "AGENT" => Some("1".into()),
                        _ => None,
                    })
                    .unwrap()
                    .as_deref(),
                    Some("codex")
                );
            }
        }

        #[test]
        fn escape_hatch_retains_strict_cli_validation() {
            for value in ["true", "1", "on", "YES"] {
                assert_eq!(
                    detect_with(|name| Some(if name == DISABLE_AGENT_DETECTION_ENV {
                        value.into()
                    } else {
                        "1".into()
                    })),
                    Ok(None)
                );
            }
            assert!(detect_with(|_| Some("invalid".into())).is_err());
        }

        #[cfg(unix)]
        #[test]
        fn non_unicode_named_markers_still_detect_harness() {
            use std::os::unix::ffi::OsStringExt as _;
            assert_eq!(
                detect_with(|name| matches!(name, "AI_AGENT" | "CODEX_SANDBOX")
                    .then(|| OsString::from_vec(vec![0xff])))
                .unwrap()
                .as_deref(),
                Some("codex")
            );
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnvError {
    #[error("{name} is not valid unicode")]
    NotUnicode { name: String },
    #[error("{name} must be a boolean (1/true/yes/on or 0/false/no/off), got {value:?}")]
    InvalidBool { name: String, value: String },
    #[error("{name} must be one of {expected}, got {value:?}")]
    InvalidChoice {
        name: String,
        expected: String,
        value: String,
    },
    #[error("{name} must be an absolute path, got {value:?}")]
    NotAbsolute { name: String, value: String },
}

static HOTSWAP: AtomicBool = AtomicBool::new(false);

pub fn set_hotswap_enabled() {
    HOTSWAP.store(true, Ordering::Relaxed);
}

pub fn hotswap_enabled() -> bool {
    HOTSWAP.load(Ordering::Relaxed)
}

static UNSAFE_COMPILATION: LazyLock<AtomicBool> = LazyLock::new(|| {
    let asked = matches!(bool_var("BAML_UNSAFE_COMPILATION"), Ok(Some(true)));
    AtomicBool::new(asked)
});

pub fn set_unsafe_compilation() {
    UNSAFE_COMPILATION.store(true, Ordering::Relaxed);
}

pub fn unsafe_compilation() -> bool {
    UNSAFE_COMPILATION.load(Ordering::Relaxed)
}

pub fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn parse_choice<T: Copy>(value: &str, choices: &[(&str, T)]) -> Option<T> {
    let value = value.trim();
    choices
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(value))
        .map(|(_, parsed)| *parsed)
}

pub fn os_var(name: &str) -> Option<OsString> {
    env::var_os(name)
}

pub fn raw_var(name: &str) -> Option<String> {
    env::var(name).ok()
}

pub fn has_var(name: &str) -> bool {
    env::var_os(name).is_some()
}

pub fn string_var(name: &str) -> Result<Option<String>, EnvError> {
    string_from(name, env::var_os(name))
}

pub fn bool_var(name: &str) -> Result<Option<bool>, EnvError> {
    bool_from(name, env::var_os(name))
}

pub fn choice_var<T: Copy>(name: &str, choices: &[(&str, T)]) -> Result<Option<T>, EnvError> {
    choice_from(name, env::var_os(name), choices)
}

pub fn path_var(name: &str) -> Result<Option<PathBuf>, EnvError> {
    path_from(name, env::var_os(name))
}

pub fn string_from(name: &str, raw: Option<OsString>) -> Result<Option<String>, EnvError> {
    let Some(raw) = raw else { return Ok(None) };
    let value = raw.into_string().map_err(|_| EnvError::NotUnicode {
        name: name.to_string(),
    })?;
    let value = value.trim();
    Ok((!value.is_empty()).then(|| value.to_string()))
}

pub fn bool_from(name: &str, raw: Option<OsString>) -> Result<Option<bool>, EnvError> {
    let Some(value) = string_from(name, raw)? else {
        return Ok(None);
    };
    match parse_bool(&value) {
        Some(parsed) => Ok(Some(parsed)),
        None => Err(EnvError::InvalidBool {
            name: name.to_string(),
            value,
        }),
    }
}

fn choice_from<T: Copy>(
    name: &str,
    raw: Option<OsString>,
    choices: &[(&str, T)],
) -> Result<Option<T>, EnvError> {
    let Some(value) = string_from(name, raw)? else {
        return Ok(None);
    };
    match parse_choice(&value, choices) {
        Some(parsed) => Ok(Some(parsed)),
        None => Err(EnvError::InvalidChoice {
            name: name.to_string(),
            expected: choices
                .iter()
                .map(|(choice, _)| *choice)
                .collect::<Vec<_>>()
                .join(", "),
            value,
        }),
    }
}

pub fn path_from(name: &str, raw: Option<OsString>) -> Result<Option<PathBuf>, EnvError> {
    let Some(value) = string_from(name, raw)? else {
        return Ok(None);
    };
    if Path::new(&value).is_absolute() {
        Ok(Some(PathBuf::from(value)))
    } else {
        Err(EnvError::NotAbsolute {
            name: name.to_string(),
            value,
        })
    }
}

pub fn baml_home_from(baml_home: Option<OsString>, home_dir: Option<PathBuf>) -> PathBuf {
    baml_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir.map(|home| home.join(".baml")))
        .unwrap_or_else(|| PathBuf::from(".baml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[expect(
        clippy::unnecessary_wraps,
        reason = "mirrors `env::var_os`, which the parsers take"
    )]
    fn os(value: &str) -> Option<OsString> {
        Some(OsString::from(value))
    }

    #[test]
    fn bool_words_are_case_insensitive() {
        for word in ["1", "true", "TRUE", "Yes", "on", " ON "] {
            assert_eq!(parse_bool(word), Some(true), "{word}");
        }
        for word in ["0", "false", "False", "NO", "off"] {
            assert_eq!(parse_bool(word), Some(false), "{word}");
        }
        for word in ["", "2", "enabled", "t"] {
            assert_eq!(parse_bool(word), None, "{word}");
        }
    }

    #[test]
    fn unset_and_empty_are_none() {
        assert_eq!(bool_from("X", None), Ok(None));
        assert_eq!(bool_from("X", os("")), Ok(None));
        assert_eq!(bool_from("X", os("  ")), Ok(None));
        assert_eq!(string_from("X", os("  ")), Ok(None));
    }

    #[test]
    fn invalid_bool_is_an_error() {
        assert_eq!(
            bool_from("X", os("maybe")),
            Err(EnvError::InvalidBool {
                name: "X".into(),
                value: "maybe".into()
            })
        );
    }

    #[test]
    fn choices_match_case_insensitively_and_reject_unknowns() {
        let choices = [("low", 1), ("high", 2)];
        assert_eq!(choice_from("X", os("HIGH"), &choices), Ok(Some(2)));
        assert_eq!(choice_from("X", None, &choices), Ok(None));
        assert!(matches!(
            choice_from("X", os("medium"), &choices),
            Err(EnvError::InvalidChoice { .. })
        ));
    }

    #[test]
    fn paths_must_be_absolute() {
        #[cfg(unix)]
        assert_eq!(
            path_from("X", os("/tmp/x")),
            Ok(Some(PathBuf::from("/tmp/x")))
        );
        assert!(matches!(
            path_from("X", os("relative/dir")),
            Err(EnvError::NotAbsolute { .. })
        ));
        assert_eq!(path_from("X", os("")), Ok(None));
    }

    #[test]
    fn raw_accessors_report_set_and_unset() {
        assert!(has_var("CARGO_MANIFEST_DIR"));
        assert!(os_var("CARGO_MANIFEST_DIR").is_some());
        assert!(raw_var("CARGO_MANIFEST_DIR").is_some());
        assert!(!has_var("BAML_ENV_TEST_NEVER_SET"));
        assert_eq!(raw_var("BAML_ENV_TEST_NEVER_SET"), None);
    }
}
