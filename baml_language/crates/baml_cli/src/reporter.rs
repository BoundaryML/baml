//! Cargo-style status reporter.
//!
//! Provides a [`Reporter`] that emits cargo-shaped status lines
//! (`   Compiling 552 files`), styled by stderr's own output policy.
//!
//! Verb formatting matches cargo: 12-char right-aligned, bold green for
//! normal phases.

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

/// Print a plain status line on stderr, unless `-q` was given.
pub(crate) fn print_note(message: impl std::fmt::Display) {
    if !quiet() {
        eprintln!("{message}");
    }
}

/// [`print_warning`], unless the same warning was printed before. For what is
/// found again each time a package is loaded.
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

/// Brand-purple clap help-text styling for `baml-cli`.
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

/// Cargo-style status reporter.
pub struct Reporter {
    started: Instant,
    quiet: bool,
}

impl Reporter {
    /// Construct a reporter.
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            quiet: false,
        }
    }

    /// Construct a silent reporter that suppresses all status and finish lines.
    pub fn quiet() -> Self {
        Self {
            started: Instant::now(),
            quiet: true,
        }
    }

    fn is_quiet(&self) -> bool {
        self.quiet || quiet()
    }

    /// Print a one-shot status line that stays in the scrollback —
    /// cargo's `   Compiling foo v0.1.0` shape.
    pub fn status(&self, verb: &str, msg: impl AsRef<str>) {
        if !self.is_quiet() {
            eprintln!("{}", format_status(verb, msg.as_ref()));
        }
    }

    /// Mark a new phase with a persistent cargo-style line.
    pub fn spin(&self, verb: &str, msg: impl AsRef<str>) {
        if crate::output::progress() {
            self.status(verb, msg);
        }
    }

    /// Print a final cargo-style "Finished" line with elapsed wall-clock time.
    pub fn finish(&self, verb: &str, msg: impl AsRef<str>) {
        // `{:#}` is `HumanDuration`'s alternate form — the compact
        // `5s` / `2m` / `1h` shape, matching cargo's `Finished` line.
        // The default `{}` form spells out `5 seconds`, which is too
        // wordy for a one-line status.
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

/// Format a single status line as cargo does it: 12-char right-aligned
/// bold BAML-purple verb, then a space, then the
/// payload. Padding is computed on the *unstyled* verb so ANSI escape
/// bytes don't blow up column counts.
fn format_status(verb: &str, msg: &str) -> String {
    let styled = Painter::stderr().accent(format!("{verb:>12}"));
    format!("{styled} {msg}")
}

/// Print a single-line error with a bold-red `error:` header to stderr.
pub fn print_error(msg: impl std::fmt::Display) {
    eprintln!("{}: {msg}", Painter::stderr().bad("error"));
}

/// Print a one-line warning with a bold-yellow `warning:` header to stderr.
pub fn print_warning(msg: impl std::fmt::Display) {
    eprintln!("{}: {msg}", Painter::stderr().warn("warning"));
}

/// Print actionable Boundary diagnostics once, retaining their typed transport source.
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

    /// Status lines pad to cargo's 12-char column, putting the verb
    /// flush against where cargo prints `Compiling`. Counting on unstyled
    /// text keeps ANSI codes from breaking the alignment.
    #[test]
    fn format_status_pads_verb_to_column_12() {
        let line = format_status("Compiling", "foo");
        // Strip ANSI to inspect the underlying spacing.
        let stripped = console::strip_ansi_codes(&line);
        assert!(
            stripped.starts_with("   Compiling foo"),
            "got: {stripped:?}"
        );
        // Sanity: longer verb shifts the leading padding.
        let line = format_status("Loading", "bar");
        let stripped = console::strip_ansi_codes(&line);
        assert!(
            stripped.starts_with("     Loading bar"),
            "got: {stripped:?}"
        );
    }
}
