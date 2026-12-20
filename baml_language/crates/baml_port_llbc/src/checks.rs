//! Checks a written port with `baml check`, `baml pack` and rustc.
//!
//! Every emitted file has a unique name, so a diagnostic's file and line
//! identify the item it is in.

use crate::fill::RustLayout;
use anyhow::{Context, Result};
use baml_codegen::Item;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;

struct Placed {
    /// First and last line, from 1.
    lo: usize,
    hi: usize,
    /// The first line of its text, which says what it is.
    head: String,
}

/// The text of one file of the port, and where its items are in it.
pub(crate) struct Page {
    pub text: String,
    /// How many lines `text` has, which counting again for every item
    /// would take the square of.
    lines: usize,
    placed: Vec<Placed>,
}

impl Page {
    /// A page that starts with `text`, which is whole lines.
    pub(crate) fn new(text: String) -> Page {
        Page {
            lines: text.lines().count(),
            text,
            placed: vec![],
        }
    }

    /// Appends `item`.
    pub(crate) fn push(&mut self, item: &Item) {
        let start = self.text.len();
        // Writing to a `String` does not fail.
        let _ = writeln!(self.text, "{item}");
        let rendered = &self.text[start..];
        let lo = self.lines + 1;
        self.lines += rendered.lines().count();
        let hi = self.lines.max(lo);
        let head = rendered.lines().next().unwrap_or_default().to_owned();
        self.placed.push(Placed { lo, hi, head });
    }
}

/// Where each item of the port went, by file.
#[derive(Default)]
pub(crate) struct Layout {
    files: BTreeMap<String, Vec<Placed>>,
}

impl Layout {
    /// Records where the items of the file `name` are, and gives its text.
    pub(crate) fn add(&mut self, name: String, page: Page) -> String {
        self.files.insert(name, page.placed);
        page.text
    }

    /// Each of `diags` with the item it is in, a line for each.
    pub(crate) fn describe(&self, diags: &[Diag]) -> String {
        diags.iter().fold(String::new(), |mut out, d| {
            let item = self
                .files
                .get(&d.file)
                .and_then(|items| items.iter().find(|p| p.lo <= d.line && d.line <= p.hi))
                .map_or("", |p| p.head.trim_end_matches([' ', '{']));
            let _ = writeln!(out, "{d}\n    in {item}");
            out
        })
    }
}

pub(crate) struct Diag {
    file: String,
    line: usize,
    text: String,
}

impl std::fmt::Display for Diag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.text)
    }
}

/// Runs `baml check` on the port in `out`.
pub(crate) fn check(baml_cli: &Path, out: &Path) -> Result<Vec<Diag>> {
    let output = Command::new(baml_cli)
        .current_dir(out)
        .args([
            "check",
            "--agent-skill-check",
            "off",
            "--diagnostic-format",
            "agent",
        ])
        .output()
        .with_context(|| format!("running {}", baml_cli.display()))?;
    let text = String::from_utf8_lossy(&output.stdout).into_owned()
        + &String::from_utf8_lossy(&output.stderr);
    Ok(parse_diags(&text))
}

/// The errors in `baml check`'s agent-format output. Warnings are left out:
/// the port builds with them.
fn parse_diags(text: &str) -> Vec<Diag> {
    let mut diags: Vec<Diag> = Vec::new();
    // Whether the last header line was an error, so its detail lines belong
    // to the last diagnostic.
    let mut in_error = false;
    for l in text.lines() {
        if let Some(detail) = l.strip_prefix("  primary: ") {
            if in_error && let Some(d) = diags.last_mut() {
                write!(d.text, ": {detail}").expect("writing to a String");
            }
            continue;
        }
        if l.starts_with(' ') {
            continue;
        }
        let parsed = parse_diag(l);
        in_error = parsed.is_some();
        diags.extend(parsed);
    }
    diags
}

/// An internal compiler error `baml-cli pack` reports for one function:
/// `error: internal compiler error in `user.f` (baml_src/a/f.baml:12)`.
pub(crate) fn parse_ice(l: &str) -> Option<Diag> {
    let rest = l.strip_prefix("error: internal compiler error in ")?;
    let (_, loc) = rest.rsplit_once(" (")?;
    let (path, line) = loc.strip_suffix(')')?.rsplit_once(':')?;
    Some(Diag {
        file: path.rsplit('/').next()?.to_owned(),
        line: line.parse().ok()?,
        text: "internal compiler error".into(),
    })
}

/// `file.baml:12:5-12:9 error[E0001]: message`, errors only.
fn parse_diag(l: &str) -> Option<Diag> {
    let (loc, rest) = l.split_once(' ')?;
    let rest = rest.strip_prefix("error[")?;
    let (code, message) = rest.split_once("]: ")?;
    let start = loc.split_once('-').map_or(loc, |(start, _)| start);
    let mut parts = start.rsplitn(3, ':');
    let _col = parts.next()?;
    let line = parts.next()?.parse().ok()?;
    let path = parts.next()?;
    let file = path.rsplit('/').next()?.to_owned();
    Some(Diag {
        file,
        line,
        text: format!("[{code}] {message}"),
    })
}

/// An error of `cargo check` in the filled shim crate.
pub(crate) struct RustDiag {
    file: String,
    line: usize,
    text: String,
}

impl std::fmt::Display for RustDiag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.text)
    }
}

/// The directory, in the BEP-092 workspace of a port, that the workspace is
/// built in. Ports share crate names, so one target directory for several
/// would mix them up. This is the one `baml pack` builds in.
pub(crate) const TARGET: &str = "target";

/// A `cargo check` of the BEP-092 workspace in `native`, which builds in
/// `target`.
pub(crate) fn cargo_check(native: &Path, target: &Path) -> Command {
    let mut check = Command::new("cargo");
    check
        .args(["check", "--workspace", "--message-format", "json"])
        // The workspace has a configuration of its own, which Cargo reads
        // from where it runs.
        .current_dir(native)
        .env("CARGO_TARGET_DIR", target);
    check
}

/// Runs `cargo check` on the BEP-092 workspace in `native`.
pub(crate) fn rust_check(native: &Path) -> Result<Vec<RustDiag>> {
    let output = cargo_check(native, Path::new(TARGET))
        .output()
        .context("running cargo check")?;
    let mut diags = vec![];
    for l in String::from_utf8_lossy(&output.stdout).lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else {
            continue;
        };
        if v["reason"] != "compiler-message" || v["message"]["level"] != "error" {
            continue;
        }
        let msg = &v["message"];
        let Some(span) = msg["spans"]
            .as_array()
            .and_then(|s| s.iter().find(|s| s["is_primary"] == true))
        else {
            continue;
        };
        diags.push(RustDiag {
            file: span["file_name"].as_str().unwrap_or_default().to_owned(),
            line: span["line_start"]
                .as_u64()
                .and_then(|l| usize::try_from(l).ok())
                .unwrap_or_default(),
            text: [&msg["message"], &span["label"], &span["text"][0]["text"]]
                .iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(": "),
        });
    }
    if diags.is_empty() && !output.status.success() {
        anyhow::bail!(
            "cargo check failed without diagnostics:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(diags)
}

/// Each of `diags` with the binding it is in, a line for each.
pub(crate) fn describe_rust(layout: &RustLayout, diags: &[RustDiag]) -> String {
    diags.iter().fold(String::new(), |mut out, d| {
        let file = Path::new(&d.file);
        let in_lib = file.ends_with("crates/default/src/lib.rs") || layout.lib.ends_with(&d.file);
        let item = if in_lib {
            layout.function_at(d.line).or(layout.type_at(d.line))
        } else {
            layout.outline_at(file, d.line)
        };
        let _ = writeln!(out, "{d}\n    in {}", item.unwrap_or("no binding"));
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_diagnostics_parse() {
        let ds = parse_diags(
            "a.baml:6:7-6:8 warning[E0167]: this condition is always falsy
  secondary a.baml:6:10-6:15: this branch is unreachable
  primary: not this one
ns_x/a.b.baml:12:5-12:9 error[E0001]: mismatched types
  primary: expected `int`, found `\"x\"`
    Finished checked 2 file(s) in 0s",
        );
        assert_eq!(ds.len(), 1);
        assert_eq!((ds[0].file.as_str(), ds[0].line), ("a.b.baml", 12));
        assert_eq!(
            ds[0].text,
            "[E0001] mismatched types: expected `int`, found `\"x\"`"
        );
    }

    #[test]
    fn compiler_errors_parse() {
        let d = parse_ice("error: internal compiler error in `user.a.f` (baml_src/ns_a/a.baml:56)")
            .unwrap();
        assert_eq!((d.file.as_str(), d.line), ("a.baml", 56));
        assert!(parse_ice("error: cannot run").is_none());
    }
}
