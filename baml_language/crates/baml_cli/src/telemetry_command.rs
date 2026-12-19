use std::{
    io::{self, Write},
    path::PathBuf,
};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use serde::Serialize;

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style, layout::Fields},
    telemetry,
};

#[derive(Args, Debug)]
pub(crate) struct FlushTelemetryArgs {}

impl FlushTelemetryArgs {
    pub(crate) fn run(&self) -> Result<ExitCode> {
        telemetry::run_flush_child();
        Ok(ExitCode::Success)
    }
}

#[derive(Args, Debug)]
pub(crate) struct TelemetryArgs {
    #[command(subcommand)]
    pub command: Option<TelemetryCommand>,
}

#[derive(Subcommand, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TelemetryCommand {
    #[command(
        about = "Show the current telemetry preference",
        after_long_help = "Examples:\n  Show the current setting:\n    baml telemetry status"
    )]
    Status,
    #[command(
        about = "Enable BAML CLI telemetry",
        after_long_help = "Examples:\n  Opt in:\n    baml telemetry enable"
    )]
    Enable,
    #[command(
        about = "Disable BAML CLI telemetry",
        after_long_help = "Examples:\n  Opt out:\n    baml telemetry disable"
    )]
    Disable,
}

#[derive(Debug, Serialize)]
pub(crate) struct TelemetryStatus {
    pub enabled: bool,
    pub config: PathBuf,
}

impl Report for TelemetryStatus {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let status = if self.enabled {
            style.good("Enabled")
        } else {
            style.bad("Disabled")
        };
        Fields::new(vec![
            ("Status".into(), status),
            ("Config".into(), style.dim(self.config.display())),
        ])
        .heading(style.accent("BAML CLI Telemetry"))
        .write(out, style)?;
        if self.enabled {
            writeln!(
                out,
                "\nBAML telemetry is completely anonymous. Thank you for participating!"
            )?;
        } else {
            writeln!(
                out,
                "\nYou have opted out of BAML's anonymous telemetry program.\n\
                 No data will be collected from your machine."
            )?;
        }
        writeln!(out, "\nLearn more: {}", style.url(telemetry::TELEMETRY_URL))
    }
}

impl Command for TelemetryArgs {
    type Output = TelemetryStatus;

    fn run(&self, _cx: &CommandContext) -> Result<Outcome<TelemetryStatus>> {
        let t = telemetry::Telemetry::load();
        let reporter = crate::reporter::Reporter::new();
        let was_enabled = t.is_enabled();
        let save = |enabled: bool| {
            t.set_enabled(enabled).with_context(|| {
                format!(
                    "could not save the telemetry preference to {}",
                    t.config_path().display()
                )
            })
        };
        match self.command.unwrap_or(TelemetryCommand::Status) {
            TelemetryCommand::Status => {}
            TelemetryCommand::Enable => {
                reporter.status("Saved", save(true)?.display().to_string());
            }
            TelemetryCommand::Disable if was_enabled => {
                reporter.status("Saved", save(false)?.display().to_string());
            }
            TelemetryCommand::Disable => {
                save(false)?;
                reporter.status("Unchanged", "BAML CLI telemetry is already disabled");
            }
        }

        let t = telemetry::Telemetry::load();
        Ok(Outcome::ok(TelemetryStatus {
            enabled: t.is_enabled(),
            config: t.config_path().to_path_buf(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser, Debug)]
    #[command(no_binary_name = true)]
    struct TestCli {
        #[command(flatten)]
        args: TelemetryArgs,
    }

    #[test]
    fn no_subcommand_parses() {
        let cli = TestCli::try_parse_from(Vec::<String>::new()).unwrap();
        assert_eq!(cli.args.command, None);
    }

    #[test]
    fn subcommands_parse() {
        for (name, expected) in [
            ("enable", TelemetryCommand::Enable),
            ("disable", TelemetryCommand::Disable),
            ("status", TelemetryCommand::Status),
        ] {
            let cli = TestCli::try_parse_from([name]).unwrap();
            assert_eq!(cli.args.command, Some(expected));
        }
    }
}
