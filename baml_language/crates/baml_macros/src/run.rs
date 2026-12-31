//! The program that runs macros: the macros of a package, what they use, and an
//! entry point for each way they are called. A [`Host`] says where it runs.

use std::{collections::BTreeMap, fmt::Write as _, ops::Range, path::Path};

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
    /// entry point into the package that uses the macros.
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
    /// What is wrong with these calls. There is at least one, and without them the
    /// program can be built.
    Calls(BTreeMap<Call, String>),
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

/// `_Request` of the `ast` package.
#[derive(Debug, Serialize)]
pub(crate) struct Request<'a> {
    pub(crate) call: usize,
    pub(crate) item: &'a str,
}

/// `_Ok` or `_Err` of the `ast` package.
pub type Answer = Result<Vec<Output>, String>;

/// `_Output` of the `ast` package: one declaration that a macro returned.
#[derive(Debug, Deserialize)]
pub struct Output {
    pub(crate) kind: String,
    pub(crate) pieces: Vec<Piece>,
}

/// `_Piece` of the `ast` package.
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
            "function {name}({ITEM}: string) -> ast._Output[] {{ \
             ast._print([...{package}.{path}(baml.json.decode<ast.{kind}>({ITEM}){args})]) }}",
        );
        let _ = writeln!(arms, "        {index} => root.{name}(item),");
        ranges.push(start..out.len());
    }
    let _ = write!(
        out,
        "function {MAIN}(requests: string) -> string {{\n    \
         ast._answers(requests, (call, item) -> {{\n      match (call) {{\n{arms}        \
         _ => [],\n      }}\n    }})\n}}\n"
    );
    (out, ranges)
}

/// How far the requests of one run got.
#[derive(Debug)]
pub struct Answers {
    /// One for each request that ran to its end, in order.
    pub answers: Vec<Answer>,
    /// Why the program stopped at the next request.
    pub error: Option<String>,
}

/// Reads what [`MAIN`] returned: the answers, or the error that ended all of it.
pub fn read_answers(text: &str) -> Result<Vec<Answer>, String> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Returned {
        Each(Vec<Answer>),
        All {
            #[serde(rename = "Err")]
            error: String,
        },
    }
    match serde_json::from_str(text) {
        Ok(Returned::Each(answers)) => Ok(answers),
        Ok(Returned::All { error }) => Err(error),
        Err(error) => Err(format!("its answer is broken: {error}")),
    }
}
