//! Unified CLI output policy.
//!
//! A preset produces a concrete output policy. Explicit CLI flags override
//! individual fields afterward.

use std::{io::IsTerminal, path::Path, sync::RwLock};

use baml_db::{
    baml_compiler_diagnostics::render::{DiagnosticFormat, RenderConfig},
    workspace::{self, NativeFiles},
};
use clap::{Args, ValueEnum};

pub(crate) mod layout;
mod report;

#[cfg(test)]
pub(crate) use report::text_of;
pub(crate) use report::{
    Command, CommandContext, Outcome, OutputFormat, RawCommand, Report, Style, jsonl_unsupported,
    run_command, run_raw, write,
};

#[derive(Args, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputArgs {
    #[arg(
        long = "output-format",
        value_enum,
        value_name = "FORMAT",
        help = "What goes to stdout [default: text] [possible values: text, json, jsonl]",
        hide_default_value = true,
        hide_possible_values = true,
        default_value_t = OutputFormat::Text,
        global = true,
        help_heading = "Global options",
        display_order = 25
    )]
    pub format: OutputFormat,

    #[arg(
        long = "output-preset",
        value_enum,
        value_name = "PRESET",
        help = "Select output defaults [default: auto] [possible values: auto, human, agent]",
        hide_default_value = true,
        hide_possible_values = true,
        default_value_t = OutputPreset::Auto,
        global = true,
        help_heading = "Global options",
        display_order = 70
    )]
    pub preset: OutputPreset,

    #[arg(
        long,
        value_enum,
        value_name = "WHEN",
        help = "Control ANSI colors [possible values: auto, always, never]",
        hide_possible_values = true,
        global = true,
        help_heading = "Global options",
        display_order = 30
    )]
    pub color: Option<When>,

    #[arg(
        long,
        value_enum,
        value_name = "WHEN",
        help = "Control terminal hyperlinks [possible values: auto, always, never]",
        hide_possible_values = true,
        global = true,
        help_heading = "Global options",
        display_order = 80
    )]
    pub hyperlinks: Option<When>,

    #[arg(
        long = "diagnostic-format",
        value_enum,
        value_name = "FORMAT",
        help = "Select the diagnostic format [possible values: human, agent, concise]",
        hide_possible_values = true,
        global = true,
        help_heading = "Global options",
        display_order = 90
    )]
    pub diagnostic_format: Option<DiagnosticFormatChoice>,
}

#[derive(ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum OutputPreset {
    /// Detect a known coding agent; otherwise use human defaults.
    #[default]
    Auto,
    /// Human-readable output with terminal decorations when supported.
    Human,
    /// Compact agent-readable output without terminal decorations.
    Agent,
}

/// When to use a terminal feature.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    /// Independently for each interactive terminal stream.
    Auto,
    Always,
    Never,
}

impl When {
    fn resolve(self, auto: bool) -> bool {
        match self {
            Self::Auto => auto,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiagnosticFormatChoice {
    /// Source snippets and labels intended for terminal users.
    Human,
    /// Compact locations and messages intended for coding agents.
    Agent,
    /// One diagnostic per line without secondary locations.
    Concise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OutputPolicy {
    pub stdout: StreamPolicy,
    pub stderr: StreamPolicy,
    pub diagnostics: DiagnosticFormat,
    pub progress: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StreamPolicy {
    pub color: bool,
    pub hyperlinks: bool,
}

#[derive(Clone, Copy)]
struct OutputSignals {
    running_in_agent: bool,
    color_forced: bool,
    stdout_auto_color: bool,
    stderr_auto_color: bool,
    stdout_is_terminal: bool,
    stderr_is_terminal: bool,
}

const DEFAULT_POLICY: OutputPolicy = OutputPolicy {
    stdout: StreamPolicy {
        color: false,
        hyperlinks: false,
    },
    stderr: StreamPolicy {
        color: false,
        hyperlinks: false,
    },
    diagnostics: DiagnosticFormat::Human,
    progress: true,
};

static OUTPUT_POLICY: RwLock<OutputPolicy> = RwLock::new(DEFAULT_POLICY);

/// Resolve and install the process-wide output policy before a command writes.
pub(crate) fn init(args: OutputArgs) -> Result<(), baml_env::EnvError> {
    let policy = resolve(args, output_signals()?);
    console::set_colors_enabled_stderr(policy.stderr.color);
    *OUTPUT_POLICY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = policy;
    Ok(())
}

/// Private: stdout styling reaches commands only as the [`Style`] handed to
/// [`Report::text`], so no command can render stdout differently for agents.
fn policy() -> OutputPolicy {
    *OUTPUT_POLICY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The dispatcher's view of the resolved policy for one command.
pub(crate) fn context(
    format: OutputFormat,
    project_dir: Option<std::path::PathBuf>,
) -> CommandContext {
    CommandContext {
        project_dir,
        format,
    }
}

/// Resolved when the result is written, so a command that re-resolves the
/// policy (`test` profiles) styles its result with the final one.
fn stdout_style() -> Style {
    let stdout = policy().stdout;
    Style::new(stdout.color, stdout.hyperlinks)
}

/// Styling for stderr-bound text: status, warnings, diagnostics.
pub(crate) fn stderr_painter() -> crate::paint::Painter {
    let stderr = policy().stderr;
    crate::paint::Painter::new(stderr.color, stderr.hyperlinks)
}

pub(crate) fn progress() -> bool {
    policy().progress
}

/// How to render diagnostics about `files`. In a workspace, where most packages
/// have a `main.baml`, paths are from its top.
pub(crate) fn diagnostic_render_config<'a>(
    files: impl IntoIterator<Item = &'a Path>,
) -> RenderConfig {
    let policy = policy();
    RenderConfig {
        format: policy.diagnostics,
        color: policy.stderr.color,
        paths_from: files
            .into_iter()
            .find_map(|file| workspace::locate(&NativeFiles, file).workspace),
    }
}

fn resolve(args: OutputArgs, signals: OutputSignals) -> OutputPolicy {
    let for_agent = match args.preset {
        OutputPreset::Auto => signals.running_in_agent,
        OutputPreset::Human => false,
        OutputPreset::Agent => true,
    };
    let stream = |auto_color: bool, is_terminal: bool| {
        let default_color = if for_agent {
            signals.color_forced
        } else {
            auto_color
        };
        StreamPolicy {
            color: args
                .color
                .map_or(default_color, |when| when.resolve(auto_color)),
            hyperlinks: args
                .hyperlinks
                .map_or(is_terminal && !for_agent, |when| when.resolve(is_terminal)),
        }
    };
    OutputPolicy {
        stdout: stream(signals.stdout_auto_color, signals.stdout_is_terminal),
        stderr: stream(signals.stderr_auto_color, signals.stderr_is_terminal),
        diagnostics: match args.diagnostic_format {
            Some(DiagnosticFormatChoice::Human) => DiagnosticFormat::Human,
            Some(DiagnosticFormatChoice::Agent) => DiagnosticFormat::Agent,
            Some(DiagnosticFormatChoice::Concise) => DiagnosticFormat::Concise,
            None if for_agent => DiagnosticFormat::Agent,
            None => DiagnosticFormat::Human,
        },
        progress: !for_agent,
    }
}

/// Whether an agent is running this, and what each stream's terminal can do.
fn output_signals() -> Result<OutputSignals, baml_env::EnvError> {
    Ok(OutputSignals {
        running_in_agent: baml_env::agent::detect()?.is_some(),
        color_forced: env_truthy("CLICOLOR_FORCE"),
        stdout_auto_color: auto_color(&console::Term::stdout()),
        stderr_auto_color: auto_color(&console::Term::stderr()),
        stdout_is_terminal: std::io::stdout().is_terminal(),
        stderr_is_terminal: std::io::stderr().is_terminal(),
    })
}

fn auto_color(term: &console::Term) -> bool {
    (term.features().colors_supported() && !env_equals("CLICOLOR", "0"))
        || env_truthy("CLICOLOR_FORCE")
}

fn env_equals(var: &str, expected: &str) -> bool {
    baml_env::raw_var(var).is_some_and(|value| value == expected)
}

fn env_truthy(var: &str) -> bool {
    baml_env::raw_var(var).is_some_and(|value| !value.is_empty() && value != "0")
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERACTIVE: OutputSignals = OutputSignals {
        running_in_agent: false,
        color_forced: false,
        stdout_auto_color: true,
        stderr_auto_color: true,
        stdout_is_terminal: true,
        stderr_is_terminal: true,
    };

    fn args(preset: OutputPreset) -> OutputArgs {
        OutputArgs {
            preset,
            format: OutputFormat::Text,
            color: None,
            hyperlinks: None,
            diagnostic_format: None,
        }
    }

    #[test]
    fn auto_selects_agent_defaults_when_agent_is_detected() {
        let policy = resolve(
            args(OutputPreset::Auto),
            OutputSignals {
                running_in_agent: true,
                ..INTERACTIVE
            },
        );

        assert!(!policy.stdout.color);
        assert!(!policy.stderr.color);
        assert!(!policy.stdout.hyperlinks);
        assert!(!policy.stderr.hyperlinks);
        assert_eq!(policy.diagnostics, DiagnosticFormat::Agent);
        assert!(!policy.progress);
    }

    #[test]
    fn human_preset_uses_per_stream_terminal_capabilities() {
        let policy = resolve(
            args(OutputPreset::Human),
            OutputSignals {
                stdout_auto_color: false,
                stderr_auto_color: true,
                stdout_is_terminal: false,
                stderr_is_terminal: true,
                ..INTERACTIVE
            },
        );

        assert!(!policy.stdout.color);
        assert!(policy.stderr.color);
        assert!(!policy.stdout.hyperlinks);
        assert!(policy.stderr.hyperlinks);
        assert_eq!(policy.diagnostics, DiagnosticFormat::Human);
        assert!(policy.progress);
    }

    #[test]
    fn granular_settings_override_agent_preset() {
        let mut output_args = args(OutputPreset::Agent);
        output_args.color = Some(When::Always);
        output_args.hyperlinks = Some(When::Always);
        output_args.diagnostic_format = Some(DiagnosticFormatChoice::Human);

        let policy = resolve(output_args, INTERACTIVE);

        assert!(policy.stdout.color);
        assert!(policy.stderr.color);
        assert!(policy.stdout.hyperlinks);
        assert!(policy.stderr.hyperlinks);
        assert_eq!(policy.diagnostics, DiagnosticFormat::Human);
        assert!(!policy.progress);
    }

    #[test]
    fn conventional_force_color_overrides_agent_preset() {
        let policy = resolve(
            args(OutputPreset::Agent),
            OutputSignals {
                color_forced: true,
                ..INTERACTIVE
            },
        );

        assert!(policy.stdout.color);
        assert!(policy.stderr.color);
        assert!(!policy.stdout.hyperlinks);
        assert!(!policy.stderr.hyperlinks);
        assert_eq!(policy.diagnostics, DiagnosticFormat::Agent);
    }
}
