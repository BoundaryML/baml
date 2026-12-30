//! The program that runs macros: the macros of a package, what they use, and an
//! entry point for each way they are called. A [`Host`] says where it runs.

use std::{fmt::Write as _, ops::Range, path::Path};

use baml_db::{CheckedWorld, ProjectDatabase, SourceRoot};
use serde::{Deserialize, Serialize};

/// The function of a program that runs macros. It takes requests and returns the
/// answers, both as JSON.
pub const MAIN: &str = "_baml_macro_main";

/// Compiles programs that run macros, and runs them.
pub trait Host {
    /// A compiled program.
    type Program;

    /// The folder of a package for the entry point of the programs for `package`,
    /// which depends on that, and more code for the entry point. `None` puts the
    /// entry point into `package` itself.
    fn entry(&self, db: &ProjectDatabase, package: SourceRoot) -> Option<Entry>;

    /// The program that was made before from what `key` stands for.
    fn kept(&mut self, key: &str) -> Option<Self::Program>;

    /// Compiles the program whose entry point is in `package`.
    fn build(
        &mut self,
        db: &ProjectDatabase,
        package: SourceRoot,
        world: &CheckedWorld<'_>,
        key: &str,
    ) -> Result<Self::Program, String>;

    /// Runs `program` on `requests`. A path in a macro starts at `folder`, if the
    /// host has folders. An `Err` is the error of all of them.
    fn run(
        &mut self,
        program: &Self::Program,
        folder: &Path,
        requests: &str,
    ) -> Result<Answers, String>;

    /// Whether nothing more can run. The database is then not fit to be used.
    fn is_stopped(&self) -> bool;
}

/// See [`Host::entry`].
#[derive(Debug, Clone)]
pub struct Entry {
    pub folder: std::path::PathBuf,
    pub code: String,
}

/// Why there is no program, as messages for the user.
#[derive(Debug, Clone)]
pub(crate) enum BuildError {
    /// What is wrong with these calls, by their index. There is at least one, and
    /// without them the program can be built.
    Calls(Vec<(usize, String)>),
    /// The host could not make the program.
    Host(String),
    /// The package of the macros has an error.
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
pub type Answer = Result<Vec<Output>, String>;

/// `_Output` of the `baml.ast` namespace: one declaration that a macro returned.
#[derive(Debug, Deserialize)]
pub struct Output {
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

/// The parameter of the function for a call. No package has this name.
const ITEM: &str = "_baml_macro_item";

/// The source of the entry point, and where in it the function for each call is.
/// `package` is what the entry point calls the package of the macros.
pub(crate) fn entry_point(package: &str, calls: &[Call]) -> (String, Vec<Range<usize>>) {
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
            "function {name}({ITEM}: string) -> baml.ast._Output[] {{ \
             baml.ast._print([...{package}.{path}(baml.json.decode<baml.ast.{kind}>({ITEM}){args})]) }}",
        );
        let _ = writeln!(arms, "        {index} => root.{name}(item),");
        ranges.push(start..out.len());
    }
    let _ = write!(
        out,
        "function {MAIN}(requests: string) -> string {{\n    \
         baml.ast._answers(requests, (call, item) -> {{\n      match (call) {{\n{arms}        \
         _ => [],\n      }}\n    }})\n}}\n"
    );
    (out, ranges)
}

/// What [`MAIN`] returned.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Answers {
    /// One for each request.
    Each(Vec<Answer>),
    /// The error that ended all of it.
    All {
        #[serde(rename = "Err")]
        error: String,
    },
    /// One for each request up to the one that ended the program, and its error.
    #[serde(skip)]
    Stopped { answers: Vec<Answer>, error: String },
}

impl Answers {
    pub fn read(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|error| format!("its answer is broken: {error}"))
    }
}
