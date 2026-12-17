//! Cargo-style status reporter.
//!
//! Provides a [`Reporter`] that emits cargo-shaped status lines
//! (`   Compiling 552 files`). `console::style` auto-strips ANSI when
//! stderr is not a TTY, so piped output stays plain.
//!
//! Verb formatting matches cargo: 12-char right-aligned, bold green for
//! normal phases.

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
    time::{Duration, Instant},
};

use console::{Color, Style};

/// BAML purple for bold status verbs and section headers.
const VERB_COLOR: Color = Color::TrueColor(0xA8, 0x55, 0xF7);

static QUIET: AtomicBool = AtomicBool::new(false);

pub(crate) fn init(quiet: bool) {
    QUIET.store(quiet, Ordering::Relaxed);
}

pub(crate) fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}

/// Print a plain status line on stderr, unless `-q` was given.
#[allow(clippy::print_stderr)]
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

pub(crate) fn accent_style() -> Style {
    Style::new().fg(VERB_COLOR).bold()
}

pub(crate) fn secondary_style() -> Style {
    Style::new().dim()
}

/// Clap help-text styling re-exported from `baml_exec`. Lives there so
/// the packed-binary host — which can't depend on `baml_cli` — gets the
/// same brand-purple look as `baml run`, `baml pack`, etc. Everything
/// in this crate that wants the styled `--help` palette pulls it from
/// here for the shorter import path.
pub use baml_exec::CLAP_STYLING;

/// Cargo-style status reporter.
pub struct Reporter {
    started: Instant,
}

impl Reporter {
    /// Construct a reporter.
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
        }
    }

    /// Print a one-shot status line that stays in the scrollback —
    /// cargo's `   Compiling foo v0.1.0` shape.
    pub fn status(&self, verb: &str, msg: impl AsRef<str>) {
        if QUIET.load(Ordering::Relaxed) {
            return;
        }
        let line = format_status(verb, msg.as_ref());
        eprintln!("{line}");
    }

    /// Mark a new phase with a persistent cargo-style line.
    pub fn spin(&self, verb: &str, msg: impl AsRef<str>) {
        if QUIET.load(Ordering::Relaxed) || !crate::output::progress() {
            return;
        }
        eprintln!("{}", format_status(verb, msg.as_ref()));
    }

    /// Print a final cargo-style "Finished" line with elapsed wall-clock time.
    pub fn finish(&self, verb: &str, msg: impl AsRef<str>) {
        if QUIET.load(Ordering::Relaxed) {
            return;
        }
        let elapsed = compact_duration(self.started.elapsed());
        let line = format!("{} in {elapsed}", format_status(verb, msg.as_ref()));
        eprintln!("{line}");
    }
}

/// `duration` rounded to one unit in the compact `5s` / `2m` / `1h` shape.
///
/// Rounds rather than truncates, and never shows `1` of a unit above
/// seconds: from about 1.5 of a unit it shows the next smaller one (`89s`,
/// not `1m`), so the precision stays roughly uniform.
fn compact_duration(duration: Duration) -> String {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    const WEEK: u64 = 7 * DAY;
    const YEAR: u64 = 365 * DAY;
    const UNITS: [(u64, &str); 6] = [
        (YEAR, "y"),
        (WEEK, "w"),
        (DAY, "d"),
        (HOUR, "h"),
        (MINUTE, "m"),
        (1, "s"),
    ];
    let millis = duration.as_millis();
    // A unit shows from `1.5 units - half the next unit`, compared in
    // milliseconds doubled so both halves stay exact.
    let index = UNITS
        .windows(2)
        .position(|pair| {
            let [(unit, _), (next, _)] = pair else {
                unreachable!("windows(2) yields pairs")
            };
            2 * millis + 1000 * u128::from(*next) >= 3000 * u128::from(*unit)
        })
        .unwrap_or(UNITS.len() - 1);
    let (unit, name) = UNITS[index];
    let unit_millis = 1000 * u128::from(unit);
    let mut count = (millis + unit_millis / 2) / unit_millis;
    if index < UNITS.len() - 1 {
        count = count.max(2);
    }
    format!("{count}{name}")
}

impl Default for Reporter {
    fn default() -> Self {
        Self::new()
    }
}

/// Format a single status line as cargo does it: 12-char right-aligned
/// bold BAML-purple verb, then a space, then the
/// payload. Padding is computed on the *unstyled* verb so ANSI escape
/// bytes don't blow up column counts. `console::Style` strips the escape
/// when stderr isn't a TTY, so piped output stays plain.
fn format_status(verb: &str, msg: &str) -> String {
    let padded = format!("{verb:>12}");
    let styled = accent_style().apply_to(padded);
    format!("{styled} {msg}")
}

/// Re-exports of the shared `error:` / `warning:` printers (defined in
/// `baml_exec::diag_print`). Lives in this module so callers across
/// `baml_cli` keep importing `crate::reporter::print_error` etc., while
/// the pack host — which can't depend on `baml_cli` — pulls the same
/// functions from `baml_exec` directly.
pub use baml_exec::{print_error, print_warning};

/// Print actionable Boundary diagnostics once, retaining their typed transport source.
pub fn print_anyhow_error(error: &anyhow::Error) {
    if let Some(reported) = error.downcast_ref::<bcs_api::diagnostics::ReportedError>() {
        print_error(&reported.diagnostic);
    } else if let Some(bex_engine::EngineError::CloudAuthorization(diagnostic)) =
        error.downcast_ref::<bex_engine::EngineError>()
    {
        print_error(diagnostic);
    } else {
        baml_exec::print_anyhow_error(error);
    }
}

impl Reporter {
    /// Print an error through this reporter.
    pub fn error(&self, msg: impl std::fmt::Display) {
        print_error(msg);
    }

    /// Print a fatal error and hand back the terminal exit code, so
    /// command handlers can `return Ok(reporter.fatal(...))` instead of
    /// printing through `eprintln!` and constructing the code by hand.
    #[must_use]
    pub fn fatal(&self, msg: impl std::fmt::Display) -> crate::ExitCode {
        self.error(msg);
        crate::ExitCode::Failure
    }

    /// Print a warning. Mirrors the formatting of [`print_warning`].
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
    fn compact_duration_rounds_to_one_unit() {
        let at = |seconds: f64| compact_duration(Duration::from_secs_f64(seconds));
        assert_eq!(at(0.0), "0s");
        assert_eq!(at(0.4), "0s");
        assert_eq!(at(1.0), "1s");
        assert_eq!(at(5.4), "5s");
        assert_eq!(at(89.0), "89s");
        assert_eq!(at(89.5), "2m");
        assert_eq!(at(90.0), "2m");
        assert_eq!(at(149.0), "2m");
        assert_eq!(at(151.0), "3m");
        assert_eq!(at(5_369.0), "89m");
        assert_eq!(at(5_370.0), "2h");
        assert_eq!(at(3.0 * 86_400.0), "3d");
    }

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
