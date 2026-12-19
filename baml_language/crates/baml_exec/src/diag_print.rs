#![allow(clippy::print_stderr)]

use console::Style;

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

pub fn print_anyhow_error(err: &anyhow::Error) {
    eprintln!("{}: {err}", error_prefix());
    let causes: Vec<_> = err.chain().skip(1).collect();
    if !causes.is_empty() {
        eprintln!();
        eprintln!("caused by:");
        for (i, cause) in causes.iter().enumerate() {
            eprintln!("    {i}: {cause}");
        }
    }
}
