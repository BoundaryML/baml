// Status reporting is intrinsically `print*!` to stderr — that's the
// whole job of this module. The workspace clippy ban exists to flag
// stray dev-prints elsewhere, not the deliberate non-TTY fallbacks
// here.
#![allow(clippy::print_stderr)]

use std::{
    collections::BTreeSet,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use indicatif::HumanDuration;

use crate::paint::Painter;

static QUIET: AtomicBool = AtomicBool::new(false);

pub(crate) fn init(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

pub(crate) fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

pub(crate) fn print_note(message: impl std::fmt::Display) {
    if !quiet() {
        eprintln!("{message}");
    }
}

pub(crate) fn print_warning_once(message: impl std::fmt::Display) {
    static PRINTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let message = message.to_string();
    let is_new = PRINTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(message.clone());
    if is_new {
        print_warning(message);
    }
}

pub const CLAP_STYLING: clap::builder::styling::Styles = {
    use clap::builder::styling::{AnsiColor, Color, Effects, RgbColor, Style, Styles};
    const ACCENT: Color = Color::Rgb(RgbColor(0xA8, 0x55, 0xF7));
    const PLACEHOLDER: Color = Color::Ansi(AnsiColor::Magenta);
    Styles::styled()
        .header(Style::new().fg_color(Some(ACCENT)).effects(Effects::BOLD))
        .usage(Style::new().fg_color(Some(ACCENT)).effects(Effects::BOLD))
        .literal(Style::new().effects(Effects::BOLD))
        .placeholder(Style::new().fg_color(Some(PLACEHOLDER)))
        .error(
            Style::new()
                .fg_color(Some(Color::Ansi(AnsiColor::Red)))
                .effects(Effects::BOLD),
        )
        .valid(
            Style::new()
                .fg_color(Some(Color::Ansi(AnsiColor::Green)))
                .effects(Effects::BOLD),
        )
        .invalid(
            Style::new()
                .fg_color(Some(Color::Ansi(AnsiColor::Yellow)))
                .effects(Effects::BOLD),
        )
};

pub struct Reporter {
    started: Instant,
    quiet: bool,
}

impl Reporter {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            quiet: false,
        }
    }

    pub fn quiet() -> Self {
        Self {
            started: Instant::now(),
            quiet: true,
        }
    }

    fn is_quiet(&self) -> bool {
        self.quiet || quiet()
    }

    pub fn status(&self, verb: &str, msg: impl AsRef<str>) {
        if !self.is_quiet() {
            eprintln!("{}", format_status(verb, msg.as_ref()));
        }
    }

    pub fn spin(&self, verb: &str, msg: impl AsRef<str>) {
        if crate::output::progress() {
            self.status(verb, msg);
        }
    }

    pub fn finish(&self, verb: &str, msg: impl AsRef<str>) {
        let elapsed = HumanDuration(self.started.elapsed());
        self.status(verb, format!("{} in {elapsed:#}", msg.as_ref()));
    }

    /// Print a warning, even when quiet.
    pub fn warning(&self, msg: impl std::fmt::Display) {
        print_warning(msg);
    }
}

impl Default for Reporter {
    fn default() -> Self {
        Self::new()
    }
}

fn format_status(verb: &str, msg: &str) -> String {
    let styled = Painter::stderr().accent(format!("{verb:>12}"));
    format!("{styled} {msg}")
}

pub fn print_error(msg: impl std::fmt::Display) {
    eprintln!("{}: {msg}", Painter::stderr().bad("error"));
}

pub fn print_warning(msg: impl std::fmt::Display) {
    eprintln!("{}: {msg}", Painter::stderr().warn("warning"));
}

pub fn print_anyhow_error(error: &anyhow::Error) {
    if let Some(reported) = error.downcast_ref::<bcs_api::diagnostics::ReportedError>() {
        print_error(&reported.diagnostic);
    } else {
        print_error(error);
        let causes: Vec<_> = error.chain().skip(1).collect();
        if !causes.is_empty() {
            eprintln!();
            eprintln!("caused by:");
            for (i, cause) in causes.iter().enumerate() {
                eprintln!("    {i}: {cause}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_status_pads_verb_to_column_12() {
        let line = format_status("Compiling", "foo");
        let stripped = console::strip_ansi_codes(&line);
        assert!(
            stripped.starts_with("   Compiling foo"),
            "got: {stripped:?}"
        );
        let line = format_status("Loading", "bar");
        let stripped = console::strip_ansi_codes(&line);
        assert!(
            stripped.starts_with("     Loading bar"),
            "got: {stripped:?}"
        );
    }
}
