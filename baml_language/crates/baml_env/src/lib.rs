//! Shared rules for reading BAML-owned environment variables.
//!
//! - Unset, empty and whitespace-only all mean "unset": the typed accessors
//!   return `Ok(None)`.
//! - Booleans are `1/true/yes/on` or `0/false/no/off`, case-insensitive.
//!   Anything else is an error, never a silent fallback.
//! - Enums match case-insensitively; an unknown value is an error.
//! - Paths must be absolute.
//!
//! This crate only parses. Callers decide how an [`EnvError`] surfaces (CLI
//! exit, loader error, engine construction failure).

use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        LazyLock,
        atomic::{AtomicBool, Ordering},
    },
};

// Inline because the published Rust bridge compiles this file through a symlink.
pub mod caller {
    //! Who is running this process: a person, CI, or a coding agent.
    //!
    //! The only reader of the variables agents set. To support another agent,
    //! add one entry to [`KnownAgent`].

    use std::{ffi::OsString, fmt};

    use super::EnvError;

    /// Dev escape hatch used by hooks and task runners launched inside an agent.
    pub const DISABLE_AGENT_DETECTION_ENV: &str = "DEV_BAML_CLI_DISABLE_AGENT_DETECTION";
    /// Names the agent, as in `AI_AGENT=opencode`. A convention several agents
    /// follow: <https://github.com/vercel/vercel/tree/main/packages/detect-agent>.
    const AGENT_NAME_ENV: &str = "AI_AGENT";
    /// Says only that there is an agent (`AGENT=1`), or names it.
    const ANY_AGENT_ENV: &str = "AGENT";
    const CI_ENV: &str = "CI";

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Caller {
        /// No agent and no CI was detected.
        Person,
        Ci,
        Agent(Agent),
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Agent {
        pub identity: AgentIdentity,
        /// The variable that gave it away.
        pub detected_by: &'static str,
        /// Every known agent whose variables are set. Several when one agent
        /// runs another, which inherits the first one's variables.
        pub present: Vec<PresentAgent>,
        pub in_ci: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum AgentIdentity {
        Known(KnownAgent),
        /// An agent BAML has no entry for, by the name it gives itself.
        SelfNamed(String),
        Unnamed,
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct PresentAgent {
        pub agent: KnownAgent,
        pub ids: AgentIds,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct AgentIds {
        pub thread: Option<ThreadId>,
        pub session: Option<SessionId>,
    }

    /// One conversation with a memory of its own. A subagent is a new thread.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ThreadId(SecretId);

    /// A whole piece of work, including its subagents.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct SessionId(SecretId);

    impl ThreadId {
        /// Only for hashing: the ID itself must not be stored, shown or sent.
        pub fn bytes_to_hash(&self) -> &[u8] {
            self.0.0.as_encoded_bytes()
        }
    }

    impl SessionId {
        /// Only for hashing: the ID itself must not be stored, shown or sent.
        pub fn bytes_to_hash(&self) -> &[u8] {
            self.0.0.as_encoded_bytes()
        }
    }

    #[derive(Clone, PartialEq, Eq)]
    struct SecretId(OsString);

    impl fmt::Debug for SecretId {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("<hidden>")
        }
    }

    /// How to recognize one agent.
    #[derive(Debug)]
    pub struct AgentSpec {
        /// What telemetry calls it.
        pub label: &'static str,
        /// Set only in commands the agent runs, never in a person's terminal.
        /// Only their presence is used: they can hold paths or credentials.
        pub detected_by: &'static [&'static str],
        pub thread_id: Option<&'static str>,
        /// Also where an ID goes when it's unknown whether subagents share it.
        pub session_id: Option<&'static str>,
    }

    macro_rules! known_agents {
        ($($agent:ident => $spec:expr,)*) => {
            /// Agents with variables of their own. When several are present,
            /// the first one names the caller.
            #[derive(Clone, Copy, Debug, PartialEq, Eq)]
            pub enum KnownAgent {
                $($agent,)*
            }

            impl KnownAgent {
                pub const ALL: &'static [Self] = &[$(Self::$agent,)*];

                pub const fn spec(self) -> &'static AgentSpec {
                    match self {
                        $(Self::$agent => const { &$spec },)*
                    }
                }
            }
        };
    }

    known_agents! {
        // Subagents share the ID.
        Claude => AgentSpec {
            label: "claude",
            detected_by: &["CLAUDECODE"],
            thread_id: None,
            session_id: Some("CLAUDE_CODE_SESSION_ID"),
        },
        // `CODEX_SANDBOX` is missing when the sandbox is off.
        Codex => AgentSpec {
            label: "codex",
            detected_by: &["CODEX_SANDBOX", "CODEX_CI", "CODEX_THREAD_ID"],
            thread_id: Some("CODEX_THREAD_ID"),
            session_id: Some("CODEX_SESSION_ID"),
        },
        Antigravity => AgentSpec {
            label: "antigravity",
            detected_by: &["ANTIGRAVITY_AGENT"],
            thread_id: Some("ANTIGRAVITY_CONVERSATION_ID"),
            session_id: Some("ANTIGRAVITY_ROOT_CONVERSATION_ID"),
        },
        Opencode => AgentSpec {
            label: "opencode",
            detected_by: &["OPENCODE", "OPENCODE_CLIENT"],
            thread_id: Some("OPENCODE_SESSION_ID"),
            session_id: None,
        },
        // `COPILOT_CLI` is the command line agent, `COPILOT_AGENT` VS Code's.
        Copilot => AgentSpec {
            label: "copilot",
            detected_by: &["COPILOT_CLI", "COPILOT_AGENT"],
            thread_id: None,
            session_id: Some("COPILOT_AGENT_SESSION_ID"),
        },
        // Not `CURSOR_TRACE_ID`, which a person's terminal in Cursor has too.
        Cursor => AgentSpec {
            label: "cursor",
            detected_by: &["CURSOR_AGENT"],
            thread_id: None,
            session_id: Some("CURSOR_CONVERSATION_ID"),
        },
        Pi => AgentSpec {
            label: "pi",
            detected_by: &["PI_CODING_AGENT"],
            thread_id: None,
            session_id: Some("PI_SESSION_ID"),
        },
        Gemini => AgentSpec {
            label: "gemini",
            detected_by: &["GEMINI_CLI"],
            thread_id: None,
            session_id: None,
        },
    }

    impl Caller {
        pub fn detect() -> Result<Self, EnvError> {
            Self::detect_with(super::os_var)
        }

        /// Injectable form of [`Self::detect`].
        pub fn detect_with(
            mut read: impl FnMut(&str) -> Option<OsString>,
        ) -> Result<Self, EnvError> {
            let disabled = super::bool_from(
                DISABLE_AGENT_DETECTION_ENV,
                read(DISABLE_AGENT_DETECTION_ENV),
            )? == Some(true);
            let without_agent = Self::ignoring_agents(&mut read);
            if disabled {
                return Ok(without_agent);
            }

            let mut detected_by = None;
            let mut present = Vec::new();
            for &agent in KnownAgent::ALL {
                let spec = agent.spec();
                let Some(&variable) = spec
                    .detected_by
                    .iter()
                    .find(|variable| read(variable).is_some_and(|value| is_on(&value)))
                else {
                    continue;
                };
                detected_by.get_or_insert(variable);
                let mut id = |variable: Option<&str>| {
                    read(variable?)
                        .filter(|value| !value.is_empty())
                        .map(SecretId)
                };
                present.push(PresentAgent {
                    agent,
                    ids: AgentIds {
                        thread: id(spec.thread_id).map(ThreadId),
                        session: id(spec.session_id).map(SessionId),
                    },
                });
            }

            let found = match (present.first(), detected_by) {
                (Some(first), Some(variable)) => {
                    Some((AgentIdentity::Known(first.agent), variable))
                }
                _ => [AGENT_NAME_ENV, ANY_AGENT_ENV]
                    .into_iter()
                    .find_map(|variable| {
                        let value = read(variable).filter(is_on)?;
                        Some((AgentIdentity::from_value(&value), variable))
                    }),
            };
            Ok(match found {
                Some((identity, detected_by)) => Self::Agent(Agent {
                    identity,
                    detected_by,
                    present,
                    in_ci: without_agent.is_ci(),
                }),
                None => without_agent,
            })
        }

        /// The caller when no agent is looked for.
        pub fn ignoring_agents(mut read: impl FnMut(&str) -> Option<OsString>) -> Self {
            let is_ci = read(CI_ENV)
                .and_then(|value| value.into_string().ok())
                .is_some_and(|value| {
                    !matches!(
                        value.trim().to_ascii_lowercase().as_str(),
                        "" | "0" | "false" | "no" | "off"
                    )
                });
            if is_ci { Self::Ci } else { Self::Person }
        }

        pub fn agent(&self) -> Option<&Agent> {
            match self {
                Self::Agent(agent) => Some(agent),
                Self::Person | Self::Ci => None,
            }
        }

        pub fn is_ci(&self) -> bool {
            match self {
                Self::Person => false,
                Self::Ci => true,
                Self::Agent(agent) => agent.in_ci,
            }
        }
    }

    impl AgentIdentity {
        /// What telemetry calls it.
        pub fn label(&self) -> &str {
            match self {
                Self::Known(agent) => agent.spec().label,
                Self::SelfNamed(name) => name,
                Self::Unnamed => "unknown",
            }
        }

        /// The name in `AI_AGENT` or `AGENT`. Anything that isn't plainly a
        /// name, such as a path, is not kept: names reach telemetry.
        fn from_value(value: &OsString) -> Self {
            let name = value.to_str().map(str::trim).unwrap_or_default();
            let is_name = name.len() <= 64
                && name.starts_with(|first: char| first.is_ascii_alphabetic())
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && !matches!(name.to_ascii_lowercase().as_str(), "true" | "yes" | "on");
            if is_name {
                Self::SelfNamed(name.to_owned())
            } else {
                Self::Unnamed
            }
        }
    }

    /// Whether a marker is set. Its value needs no Unicode.
    fn is_on(value: &OsString) -> bool {
        value.to_str().is_none_or(|value| {
            !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "no" | "off"
            )
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn caller(variables: &[(&str, &str)]) -> Caller {
            Caller::detect_with(|name| {
                variables
                    .iter()
                    .find(|(variable, _)| *variable == name)
                    .map(|(_, value)| OsString::from(value))
            })
            .unwrap()
        }

        fn agent(variables: &[(&str, &str)]) -> Agent {
            caller(variables).agent().expect("an agent").clone()
        }

        #[test]
        fn every_marker_identifies_its_agent() {
            for &known in KnownAgent::ALL {
                for marker in known.spec().detected_by {
                    let found = agent(&[(marker, "private-value")]);
                    assert_eq!(found.identity, AgentIdentity::Known(known));
                    assert_eq!(found.detected_by, *marker);
                    assert!(!found.in_ci);
                    for off in ["", "0", "false"] {
                        assert_eq!(caller(&[(marker, off)]), Caller::Person);
                    }
                }
            }
        }

        #[test]
        fn variables_of_a_persons_terminal_are_not_an_agent() {
            assert_eq!(caller(&[]), Caller::Person);
            for variable in ["CURSOR_TRACE_ID", "REPL_ID", "CLAUDE_CODE_SESSION_ID"] {
                assert_eq!(caller(&[(variable, "some-id")]), Caller::Person);
            }
        }

        #[test]
        fn ci_is_separate_from_agents() {
            assert_eq!(caller(&[("CI", "true")]), Caller::Ci);
            assert_eq!(caller(&[("CI", "GitHub Actions")]), Caller::Ci);
            for off in ["", "  ", "0", " FALSE ", "no", "off"] {
                assert_eq!(caller(&[("CI", off)]), Caller::Person);
            }
            let in_ci = caller(&[("CI", "true"), ("CLAUDECODE", "1")]);
            assert!(in_ci.agent().is_some());
            assert!(in_ci.is_ci());
        }

        #[test]
        fn an_agents_own_variable_names_it_before_ai_agent_does() {
            let found = agent(&[
                ("CLAUDECODE", "1"),
                ("AI_AGENT", "claude-code_2-1-353_agent"),
            ]);
            assert_eq!(found.identity.label(), "claude");
        }

        #[test]
        fn unlisted_agents_are_called_what_they_call_themselves() {
            for variable in [AGENT_NAME_ENV, ANY_AGENT_ENV] {
                assert_eq!(
                    agent(&[(variable, " custom-harness ")]).identity,
                    AgentIdentity::SelfNamed("custom-harness".into())
                );
                for nameless in ["1", "true", "/Users/ann/agent", "two words"] {
                    assert_eq!(
                        agent(&[(variable, nameless)]).identity,
                        AgentIdentity::Unnamed,
                        "{nameless}"
                    );
                }
            }
            assert_eq!(
                agent(&[("AI_AGENT", "named"), ("AGENT", "1")]).detected_by,
                "AI_AGENT"
            );
        }

        #[test]
        fn ids_are_read_by_kind_and_never_printed() {
            let found = agent(&[
                ("CODEX_CI", "1"),
                ("CODEX_THREAD_ID", "secret-thread"),
                ("CODEX_SESSION_ID", "secret-session"),
            ]);
            let ids = &found.present[0].ids;
            assert_eq!(
                ids.thread.as_ref().unwrap().bytes_to_hash(),
                b"secret-thread"
            );
            assert_eq!(
                ids.session.as_ref().unwrap().bytes_to_hash(),
                b"secret-session"
            );
            assert!(!format!("{found:?}").contains("secret"));
        }

        #[test]
        fn an_agent_run_by_another_keeps_both() {
            let found = agent(&[
                ("CLAUDECODE", "1"),
                ("CLAUDE_CODE_SESSION_ID", "outer"),
                ("CODEX_THREAD_ID", "inner"),
            ]);
            let present: Vec<_> = found.present.iter().map(|present| present.agent).collect();
            assert_eq!(present, [KnownAgent::Claude, KnownAgent::Codex]);
        }

        #[test]
        fn escape_hatch_hides_agents_and_rejects_bad_values() {
            for value in ["true", "1", "on", "YES"] {
                assert_eq!(
                    caller(&[(DISABLE_AGENT_DETECTION_ENV, value), ("CLAUDECODE", "1")]),
                    Caller::Person
                );
            }
            assert!(Caller::detect_with(|_| Some("invalid".into())).is_err());
        }

        #[cfg(unix)]
        #[test]
        fn markers_need_no_unicode() {
            use std::os::unix::ffi::OsStringExt as _;
            let caller = Caller::detect_with(|name| {
                (name == "CODEX_SANDBOX").then(|| OsString::from_vec(vec![0xff]))
            })
            .unwrap();
            assert_eq!(
                caller.agent().unwrap().identity,
                AgentIdentity::Known(KnownAgent::Codex)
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

/// Turn function hot swapping on for this process (BEP-087), as `baml run
/// --hot` does. Set once, before anything compiles, so escape analysis and the
/// engine agree for the life of the process.
pub fn set_hotswap_enabled() {
    HOTSWAP.store(true, Ordering::Relaxed);
}

/// Whether [`set_hotswap_enabled`] was called.
pub fn hotswap_enabled() -> bool {
    HOTSWAP.load(Ordering::Relaxed)
}

static UNSAFE_COMPILATION: LazyLock<AtomicBool> = LazyLock::new(|| {
    // Any other value, a misspelled one included, keeps the check.
    let asked = matches!(bool_var("BAML_UNSAFE_COMPILATION"), Ok(Some(true)));
    AtomicBool::new(asked)
});

/// Go on compiling after wrong MIR is reported, as `baml mir` does to print it.
pub fn set_unsafe_compilation() {
    UNSAFE_COMPILATION.store(true, Ordering::Relaxed);
}

/// Whether a compile goes on after its MIR breaks a rule of the verifier:
/// [`set_unsafe_compilation`] was called or `BAML_UNSAFE_COMPILATION` is set.
pub fn unsafe_compilation() -> bool {
    UNSAFE_COMPILATION.load(Ordering::Relaxed)
}

/// Parse the shared boolean spelling; `None` for any other word.
pub fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Case-insensitive lookup of `value` in `choices`.
pub fn parse_choice<T: Copy>(value: &str, choices: &[(&str, T)]) -> Option<T> {
    let value = value.trim();
    choices
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(value))
        .map(|(_, parsed)| *parsed)
}

/// The value exactly as the process received it. For paths and standard
/// variables (`HOME`, `PATH`, ...) that must not be trimmed or validated.
pub fn os_var(name: &str) -> Option<OsString> {
    env::var_os(name)
}

/// Like [`os_var`] but as a `String`; `None` when unset or not unicode.
pub fn raw_var(name: &str) -> Option<String> {
    env::var(name).ok()
}

/// Whether the variable is set at all, even to an empty value.
pub fn has_var(name: &str) -> bool {
    env::var_os(name).is_some()
}

/// Trimmed string value; `None` when unset or empty.
pub fn string_var(name: &str) -> Result<Option<String>, EnvError> {
    string_from(name, env::var_os(name))
}

/// Boolean variable; `None` when unset or empty.
pub fn bool_var(name: &str) -> Result<Option<bool>, EnvError> {
    bool_from(name, env::var_os(name))
}

/// Enum variable matched case-insensitively against `choices`.
pub fn choice_var<T: Copy>(name: &str, choices: &[(&str, T)]) -> Result<Option<T>, EnvError> {
    choice_from(name, env::var_os(name), choices)
}

/// Absolute-path variable; `None` when unset or empty.
pub fn path_var(name: &str) -> Result<Option<PathBuf>, EnvError> {
    path_from(name, env::var_os(name))
}

/// Like the `*_var` accessor, over an already-read value (for callers with an
/// injectable environment).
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

/// The BAML root: `baml_home` when non-empty, else `<home_dir>/.baml`, else a
/// relative `.baml`. The one definition of the rule; the Go and C++ bridge
/// loaders keep copies because they run before the native library is
/// available, so change them together with this. The Rust bridge loader
/// compiles this file through a symlink.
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
        // Cargo sets this for every test process.
        assert!(has_var("CARGO_MANIFEST_DIR"));
        assert!(os_var("CARGO_MANIFEST_DIR").is_some());
        assert!(raw_var("CARGO_MANIFEST_DIR").is_some());
        assert!(!has_var("BAML_ENV_TEST_NEVER_SET"));
        assert_eq!(raw_var("BAML_ENV_TEST_NEVER_SET"), None);
    }
}
