//! The program that runs macros: an executable made of the macros of a package,
//! what they use, and an entry point for each way they are called.

use std::{
    fmt::Write as _,
    io::{Read as _, Write as _},
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use baml_db::{ProjectDatabase, SourceRoot};
use serde::{Deserialize, Serialize};

/// How long the macros of one package may run.
const TIME_LIMIT: Duration = Duration::from_secs(10);

/// What the program prints before its answer. A macro can print too.
const MARKER: &str = "@@baml-macro-answer@@";

const DRIVER_ENTRY: &str = "_baml_macro_main";

pub(crate) fn entry(calls: &[Call]) -> Entry {
    Entry {
        main: DRIVER_ENTRY.to_string(),
        calls: (0..calls.len()).map(call_name).collect(),
    }
}

fn call_name(index: usize) -> String {
    format!("_baml_macro_call_{index}")
}

/// Makes executables: the part of running a macro that needs a native toolchain.
pub trait Builder {
    /// Compiles the function `entry` of `root`, which takes nothing and returns a
    /// string, to an executable at `output` that prints the string.
    ///
    /// # Errors
    ///
    /// Why there is no executable, as a message for the user.
    fn build(
        &self,
        db: &ProjectDatabase,
        root: SourceRoot,
        entry: &Entry,
        output: &Path,
    ) -> Result<Built, BuildError>;

    /// The folder that executables are kept in, or `None` to keep none.
    fn cache(&self) -> Option<PathBuf>;
}

/// What an executable was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Built {
    /// Only the files of the database, so the same files make it again.
    FromBaml,
    /// Rust code too, which the database does not have.
    WithRust,
}

/// The functions of a program that runs macros.
#[derive(Debug, Clone)]
pub struct Entry {
    pub main: String,
    /// The functions that `main` calls, one for each way a macro is called.
    pub calls: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum BuildError {
    /// These calls, by their index, use what a macro cannot be built with, and
    /// each has a message that says what. Without them the program can be built.
    Calls(Vec<(usize, String)>),
    Other(String),
}

/// One way a macro is called: its path from the root of its package, the class
/// of what it is given, and the text of its other arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Call {
    pub(crate) path: String,
    pub(crate) kind: &'static str,
    pub(crate) args: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct Request {
    pub(crate) call: usize,
    pub(crate) item: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Answer {
    pub(crate) output: Option<Vec<Output>>,
    pub(crate) error: Option<String>,
}

/// One declaration that a macro returned.
#[derive(Debug, Deserialize)]
pub(crate) struct Output {
    pub(crate) kind: String,
    pub(crate) pieces: Vec<Piece>,
}

/// `_Piece` of the `baml.ast` namespace.
#[derive(Debug, Deserialize)]
pub(crate) struct Piece {
    pub(crate) text: String,
    pub(crate) quoted: bool,
    pub(crate) file: String,
    pub(crate) hash: String,
    pub(crate) at: i64,
}

/// The source of the entry point, and where in it the function for each call is.
pub(crate) fn driver(calls: &[Call]) -> (String, Vec<Range<usize>>) {
    let mut out = String::new();
    let mut ranges = Vec::new();
    for (i, call) in calls.iter().enumerate() {
        let Call { path, kind, args } = call;
        let args = if args.is_empty() {
            String::new()
        } else {
            // The arguments are as they were written, so that a string with a
            // line break keeps it, and they can end with a comment.
            format!(", {args}\n")
        };
        let start = out.len();
        writeln!(
            out,
            "function {}(item: string) -> baml.ast._Output[] {{ \
             baml.ast._print([...root.{path}(baml.json.decode<baml.ast.{kind}>(item){args})]) }}",
            call_name(i)
        )
        .unwrap_or_else(|_| unreachable!("a string takes any text"));
        ranges.push(start..out.len());
    }
    let arms: Vec<String> = (0..calls.len())
        .map(|i| {
            format!(
                "                {i} => root.{}(request.item),",
                call_name(i)
            )
        })
        .collect();
    let arms = arms.join("\n");
    write!(
        out,
        r#"class _BamlMacroRequest {{ call: int, item: string }}
class _BamlMacroAnswer {{ output: baml.ast._Output[]?, error: string? }}
function {DRIVER_ENTRY}() -> string {{
    let requests = baml.json.decode<_BamlMacroRequest[]>(baml.io.input(null));
    let answers = requests.map((request) -> {{
        {{
            let output = match (request.call) {{
{arms}
                _ => [],
            }};
            _BamlMacroAnswer {{ output: output, error: null }}
        }} catch_all_panics (e) {{
            let panic: baml.panics.UserPanic => _BamlMacroAnswer {{ output: null, error: panic.message }},
            _ => _BamlMacroAnswer {{ output: null, error: `${{e}}` }},
        }}
    }});
    `{MARKER}${{baml.json.stringify(answers)}}`
}}
"#
    )
    .unwrap_or_else(|_| unreachable!("a string takes any text"));
    (out, ranges)
}

/// Runs the program at `program` on `requests`, in `folder`.
pub(crate) fn run(
    program: &Path,
    folder: &Path,
    requests: &[Request],
) -> Result<Vec<Answer>, String> {
    let mut input = serde_json::to_string(requests).map_err(|error| error.to_string())?;
    input.push('\n');
    let mut command = Command::new(program);
    // The files of a database do not have to be on disk.
    if folder.is_dir() {
        command.current_dir(folder);
    }
    let mut child = command
        .env("BAML_LOG_STREAM", "stderr")
        .env("BAML_TELEMETRY", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot start it: {error}"))?;
    let (Some(mut stdin), Some(mut stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("all three are piped");
    };
    let (sender, output) = mpsc::channel();
    // A pipe holds little, so each has a thread. The threads end with the child.
    std::thread::spawn(move || {
        // A child that ends early closes the pipe, and its exit says why.
        let _ = stdin.write_all(input.as_bytes());
    });
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.read_to_end(&mut text);
        let _ = sender.send(String::from_utf8_lossy(&text).into_owned());
    });
    let started = Instant::now();
    let Ok(output) = output.recv_timeout(TIME_LIMIT) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!(
            "it did not finish in {} seconds",
            TIME_LIMIT.as_secs()
        ));
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < TIME_LIMIT => {
                std::thread::sleep(Duration::from_millis(1));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not exit".to_string());
            }
        }
    };
    let errors = errors.join().unwrap_or_default();
    let Some((printed, answer)) = output.rsplit_once(MARKER) else {
        let errors = errors.trim();
        return Err(if errors.is_empty() {
            format!("it stopped ({status})")
        } else {
            errors.to_string()
        });
    };
    for text in [printed, &errors] {
        if !text.trim().is_empty() {
            #[allow(clippy::print_stderr)]
            {
                eprintln!("{}", text.trim_end());
            }
        }
    }
    serde_json::from_str(answer.trim()).map_err(|error| format!("its answer is broken: {error}"))
}
