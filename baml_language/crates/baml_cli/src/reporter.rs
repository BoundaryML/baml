// Status reporting is intrinsically `print*!` to stderr — that's the
// whole job of this module. The workspace clippy ban exists to flag
// stray dev-prints elsewhere, not the deliberate non-TTY fallbacks
// inside `Reporter::status` / `spin` / `finish` / `warning`.
#![allow(clippy::print_stderr)]

use std::{
    collections::BTreeSet,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use console::{Color, Style};
use indicatif::HumanDuration;

const VERB_COLOR: Color = Color::TrueColor(0xA8, 0x55, 0xF7);

static QUIET: AtomicBool = AtomicBool::new(false);

pub(crate) fn init(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

pub(crate) fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

#[allow(clippy::print_stderr)]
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

pub(crate) fn accent_style() -> Style {
    Style::new().fg(VERB_COLOR).bold()
}

pub(crate) fn secondary_style() -> Style {
    Style::new().dim()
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

    pub fn status(&self, verb: &str, msg: impl AsRef<str>) {
        if self.quiet || QUIET.load(Ordering::Relaxed) {
            return;
        }
        let line = format_status(verb, msg.as_ref());
        eprintln!("{line}");
    }

    pub fn spin(&self, verb: &str, msg: impl AsRef<str>) {
        if self.quiet || QUIET.load(Ordering::Relaxed) || !crate::output::progress() {
            return;
        }
        eprintln!("{}", format_status(verb, msg.as_ref()));
    }

    pub fn finish(&self, verb: &str, msg: impl AsRef<str>) {
        if self.quiet || QUIET.load(Ordering::Relaxed) {
            return;
        }
        let elapsed = HumanDuration(self.started.elapsed());
        let line = format!("{} in {elapsed:#}", format_status(verb, msg.as_ref()));
        eprintln!("{line}");
    }
}

impl Default for Reporter {
    fn default() -> Self {
        Self::new()
    }
}

impl baml_build::native_build::BuildReporter for Reporter {
    fn spin(&self, verb: &str, detail: String) {
        Reporter::spin(self, verb, detail);
    }
}

fn format_status(verb: &str, msg: &str) -> String {
    let padded = format!("{verb:>12}");
    let styled = accent_style().apply_to(padded);
    format!("{styled} {msg}")
}

fn error_prefix() -> impl std::fmt::Display {
    Style::new().red().bold().apply_to("error")
}

fn warning_prefix() -> impl std::fmt::Display {
    Style::new().yellow().bold().apply_to("warning")
}

pub fn print_error(msg: impl std::fmt::Display) {
    eprintln!("{}: {msg}", error_prefix());
}

pub fn print_warning(msg: impl std::fmt::Display) {
    eprintln!("{}: {msg}", warning_prefix());
}

pub fn print_anyhow_error(error: &anyhow::Error) {
    if let Some(reported) = error.downcast_ref::<bcs_api::diagnostics::ReportedError>() {
        print_error(&reported.diagnostic);
    } else {
        eprintln!("{}: {error}", error_prefix());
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

impl Reporter {
    pub fn warning(&self, msg: impl std::fmt::Display) {
        let line = format!(
            "{}: {msg}",
            Style::new().yellow().bold().apply_to("warning")
        );
        eprintln!("{line}");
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

    #[test]
    fn shared_styles_use_brand_accent_and_default_secondary_text() {
        let accent = accent_style()
            .force_styling(true)
            .apply_to("accent")
            .to_string();
        assert!(accent.contains("\x1b[38;2;168;85;247m"), "{accent:?}");
        assert!(!accent.contains("\x1b[38;5;"), "{accent:?}");

        let secondary = secondary_style()
            .force_styling(true)
            .apply_to("secondary")
            .to_string();
        assert!(secondary.contains("\x1b[2m"), "{secondary:?}");
        assert!(!secondary.contains("\x1b[38;"), "{secondary:?}");
    }
}
