//! The program that runs macros: an executable made of the macros of a package,
//! what they use, and an entry point for each way they are called.

use std::{
    fmt::Write as _,
    io::{BufRead as _, BufReader, Read as _, Write as _},
    ops::Range,
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use baml_db::{CheckedWorld, ProjectDatabase, SourceRoot};
use serde::{Deserialize, Serialize};

use crate::tree;

/// The function that the program runs.
pub(crate) const MAIN: &str = "_baml_macro_main";

/// What the program calls the package of the macros, which it depends on.
pub(crate) const PACKAGE: &str = "macros";

/// The line that the program prints before its answer. A macro can print too.
const MARKER: &str = "\n@@baml-macro-answer@@\n";

/// Compiles the function with the name of a package, which takes nothing and
/// returns a string, to an executable at the path that prints the string. The
/// package has a folder to keep files in, which may not exist yet.
pub type Build<'a> = &'a dyn Fn(
    &ProjectDatabase,
    SourceRoot,
    &CheckedWorld<'_>,
    &str,
    &Path,
) -> Result<Built, String>;

/// What an executable was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Built {
    /// Only the files of the database, so the same files make it again.
    FromBaml,
    /// Rust code too, which the database does not have.
    WithRust,
}

/// Why there is no program, as messages for the user.
#[derive(Debug, Clone)]
pub(crate) enum BuildError {
    /// What is wrong with these calls, by their index. There is at least one, and
    /// without them the program can be built.
    Calls(Vec<(usize, String)>),
    Other(String),
}

/// One way a macro is called: its path from the root of its package, the class
/// of what it is given, and the text of its other arguments.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Call {
    pub(crate) path: String,
    pub(crate) kind: &'static str,
    pub(crate) args: String,
}

/// `_Request` of the `baml.ast` namespace.
#[derive(Debug, Serialize)]
pub(crate) struct Request<'a> {
    pub(crate) call: usize,
    pub(crate) item: &'a str,
}

/// `_Ok` or `_Err` of the `baml.ast` namespace.
pub(crate) type Answer = Result<Vec<Output>, String>;

/// `_Output` of the `baml.ast` namespace: one declaration that a macro returned.
#[derive(Debug, Deserialize)]
pub(crate) struct Output {
    pub(crate) kind: String,
    pub(crate) pieces: Vec<Piece>,
}

/// `_Piece` of the `baml.ast` namespace.
#[derive(Debug, Deserialize)]
pub(crate) struct Piece {
    pub(crate) text: String,
    pub(crate) file: String,
    pub(crate) hash: String,
    pub(crate) at: i64,
}

/// The source of the entry point, and where in it the function for each call is.
pub(crate) fn driver(calls: &[Call]) -> (String, Vec<Range<usize>>) {
    let mut out = String::new();
    let mut arms = String::new();
    let mut ranges = Vec::new();
    for (index, Call { path, kind, args }) in calls.iter().enumerate() {
        let name = format!("_baml_macro_call_{index}");
        let start = out.len();
        // The arguments are as they were written, so that a string with a line
        // break keeps it, and they can end with a comment.
        let args = if args.is_empty() {
            String::new()
        } else {
            format!(", {args}\n")
        };
        let _ = writeln!(
            out,
            "function {name}(item: string) -> baml.ast._Output[] {{ \
             baml.ast._print([...{PACKAGE}.{path}(baml.json.decode<baml.ast.{kind}>(item){args})]) }}",
        );
        let _ = writeln!(arms, "        {index} => root.{name}(item),");
        ranges.push(start..out.len());
    }
    let _ = write!(
        out,
        "function {MAIN}() -> string {{\n    let answers = baml.ast._answers((call, item) -> \
         {{\n      match (call) {{\n{arms}        _ => [],\n      }}\n    }});\n    \
         {MARKER:?} + answers\n}}\n"
    );
    (out, ranges)
}

/// Runs the program at `program` on `requests`, in `folder`, until it ends or
/// `is_cancelled`.
pub(crate) fn run(
    program: &Path,
    folder: &Path,
    requests: &[Request<'_>],
    is_cancelled: &AtomicBool,
) -> Result<Vec<Answer>, String> {
    let mut input = serde_json::to_string(requests).map_err(|error| error.to_string())?;
    input.push('\n');
    // The path is looked up in `folder` otherwise.
    let program = std::path::absolute(program).map_err(|error| error.to_string())?;
    let mut command = Command::new(&program);
    // The files of a database do not have to be on disk.
    if folder.is_dir() {
        command.current_dir(dunce::simplified(folder));
    }
    let mut child = command
        .env("BAML_LOG_STREAM", "stderr")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_MACRO", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", program.display()))?;
    let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        unreachable!("all three are piped");
    };
    // A pipe holds little, so each has a thread. The threads end with the child.
    // The input is closed when nothing can ask any more.
    let (to_child, lines) = mpsc::channel::<String>();
    let _ = to_child.send(input);
    std::thread::spawn(move || {
        for line in lines {
            // A child that ends early closes the pipe, and its exit says why.
            if stdin.write_all(line.as_bytes()).is_err() {
                break;
            }
        }
    });
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stderr.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let (done, output) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stdout = BufReader::new(stdout);
        let mut text = Vec::new();
        let mut next_id = 1;
        loop {
            let start = text.len();
            if !matches!(stdout.read_until(b'\n', &mut text), Ok(1..)) {
                break;
            }
            if let Some(answer) = tree::answer(&text[start..], &mut next_id) {
                // With the line break that the program puts before it.
                text.truncate(start.saturating_sub(1));
                let _ = to_child.send(answer);
            }
        }
        let _ = done.send(String::from_utf8_lossy(&text).into_owned());
    });
    // A macro can take as long as it needs, as in Rust.
    let output = loop {
        match output.recv_timeout(Duration::from_millis(50)) {
            Ok(output) => break output,
            Err(RecvTimeoutError::Timeout) if !is_cancelled.load(Ordering::Relaxed) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("it was stopped".to_string());
            }
        }
    };
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for it: {error}"))?;
    let errors = errors.join().unwrap_or_default();
    // JSON has no line break in a string, so the last one is not in the answer.
    let Some((printed, answer)) = output.rsplit_once(MARKER) else {
        let errors = errors.trim();
        return Err(if errors.is_empty() {
            format!("it stopped ({status})")
        } else {
            format!("it stopped ({status}): {errors}")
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
    serde_json::Deserializer::from_str(answer)
        .into_iter()
        .next()
        .unwrap_or_else(|| Ok(vec![]))
        .map_err(|error| format!("its answer is broken: {error}"))
}
