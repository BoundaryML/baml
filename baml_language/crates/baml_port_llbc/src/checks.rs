//! Checks a written port with `baml check`.
//!
//! Every emitted file has a unique name, so a diagnostic's file and line
//! identify the item it is in.

use crate::fill::RustLayout;
use anyhow::{Context, Result};
use baml_codegen::Item;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;
use std::process::{Command, Output};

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

/// Installs the skill of `baml_cli` in the BAML project `project`, which its
/// other commands ask for.
pub(crate) fn add_skill(baml_cli: &Path, project: &Path) -> Result<()> {
    let output = Command::new(baml_cli)
        .current_dir(project)
        .args(["skill", "add"])
        .output()
        .with_context(|| format!("running {}", baml_cli.display()))?;
    anyhow::ensure!(
        output.status.success(),
        "`baml skill add` failed in {}:\n{}",
        project.display(),
        said(&output)
    );
    Ok(())
}

/// `baml check` of the BAML project `project`.
pub(crate) fn baml_check(baml_cli: &Path, project: &Path) -> Command {
    let mut check = Command::new(baml_cli);
    check
        .current_dir(project)
        .args(["check", "--diagnostic-format", "agent"]);
    check
}

fn said(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

/// Runs `baml check` on the project `project`, which writes the starter code
/// of its Rust where there is none.
pub(crate) fn check(baml_cli: &Path, project: &Path) -> Result<Vec<Diag>> {
    let output = baml_check(baml_cli, project)
        .output()
        .with_context(|| format!("running {}", baml_cli.display()))?;
    let text = said(&output);
    let diags = parse_diags(&text);
    anyhow::ensure!(
        output.status.success() || !diags.is_empty(),
        "`baml check` failed in {}:\n{text}",
        project.display()
    );
    Ok(diags)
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

/// An error of `cargo check` in the Rust of a port.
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

/// Where baml has Cargo build the Rust of a project.
pub(crate) const TARGET: &str = ".baml/rust/target";

/// Has baml check the Rust of the port in `out`, as it compiles it for a
/// program.
pub(crate) fn rust_check(baml_cli: &Path, out: &Path) -> Result<Vec<RustDiag>> {
    let output = baml_check(baml_cli, out)
        .arg("--rust")
        .output()
        .with_context(|| format!("running {}", baml_cli.display()))?;
    let text = said(&output);
    let diags = parse_rust_diags(&text);
    anyhow::ensure!(
        output.status.success() || !diags.is_empty(),
        "`baml check --rust` failed in {}:\n{text}",
        out.display()
    );
    Ok(diags)
}

/// The errors among the messages of rustc in `text`: each a line that says
/// what is wrong, one that says where, and the source.
fn parse_rust_diags(text: &str) -> Vec<RustDiag> {
    let mut diags: Vec<RustDiag> = vec![];
    let mut error = None;
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("error") {
            let message = rest.split_once(": ").map(|(_, message)| message);
            error = message.map(str::to_owned);
        } else if let Some(at) = l.trim_start().strip_prefix("--> ") {
            let mut at = at.rsplitn(3, ':');
            if let (Some(_), Some(line), Some(file)) = (at.next(), at.next(), at.next())
                && let Some(text) = error.take()
            {
                diags.push(RustDiag {
                    file: file.to_owned(),
                    line: line.parse().unwrap_or_default(),
                    text,
                });
            }
        } else if l.starts_with("warning") {
            error = None;
        } else if let Some((mark, label)) = l.split_once('^')
            && mark.trim_start().starts_with('|')
            && let Some(d) = diags.last_mut()
        {
            let label = label.trim_start_matches('^').trim();
            if !label.is_empty() && !d.text.contains(label) {
                d.text = format!("{}: {label}", d.text);
            }
        }
    }
    diags
}

/// Each of `diags` with the binding it is in, a line for each.
pub(crate) fn describe_rust(layout: &RustLayout, diags: &[RustDiag]) -> String {
    diags.iter().fold(String::new(), |mut out, d| {
        let file = Path::new(&d.file);
        let in_lib = file.ends_with(crate::fill::LIB) || layout.lib.ends_with(file);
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
x/a.b.baml:12:5-12:9 error[E0001]: mismatched types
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
    fn rust_errors_parse() {
        let ds = parse_rust_diags(
            "warning: unused variable: `x`
 --> baml_src/lib.rs:3:9
  |
error[E0308]: mismatched types
  --> baml_src/lib.rs:12:5
   |
12 |     b\"^\"
   |     ^^^^ expected `i64`, found `&[u8; 1]`

error: aborting due to 1 previous error",
        );
        assert_eq!(ds.len(), 1);
        assert_eq!((ds[0].file.as_str(), ds[0].line), ("baml_src/lib.rs", 12));
        assert_eq!(
            ds[0].text,
            "mismatched types: expected `i64`, found `&[u8; 1]`"
        );
    }
}
