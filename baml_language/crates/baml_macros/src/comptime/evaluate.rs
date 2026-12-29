//! Compiles and runs the evaluators of `generate`, and reads what is left of the
//! functions from what they print.

use std::{collections::HashSet, fmt::Write as _, path::PathBuf};

use baml_db::{
    ProjectDatabase, SourceFile, SourceRoot, baml_compiler_diagnostics::Severity,
    baml_compiler2_hir::file_package::file_package, baml_compiler2_hir_ty::render::Viewpoint,
};
use serde::Deserialize;
use text_size::{TextRange, TextSize};

use super::{
    CopyKey, STUB, allow_copy_names,
    generate::{self, Code, Evaluator, Target, fragment},
    io::Io,
    scan::{self, CallSite, Files},
    set_code,
};
use crate::{BuildError, Builder, Entry, make_program, run, slice, text::Fragment};

/// A piece of the program to write again without its `comptime` code.
#[derive(Debug)]
pub(super) struct Job {
    /// Where the code is from. The ranges of `evaluator` are in this file.
    pub(super) file: SourceFile,
    pub(super) name: TextRange,
    pub(super) target: Target,
    /// The range of `target.home` that the result replaces.
    pub(super) replaced: TextRange,
    /// What stands there when the code has an error.
    pub(super) stub: Vec<Fragment>,
    pub(super) evaluator: Evaluator,
    /// What a copy is called in messages: `to_map<Order>`.
    pub(super) label: Option<String>,
    pub(super) copy: Option<(CopyKey, String, usize)>,
}

pub(super) enum Outcome {
    Code(Vec<Fragment>),
    /// What is wrong, at places of [`Job::file`].
    Failed(Vec<(TextRange, String)>),
    /// The program has an error somewhere else. One job has the message.
    Blocked(Option<String>),
    /// It calls a function whose own `comptime` code has not run.
    Waiting,
    /// It calls these functions, which have no copy yet.
    Needs(Vec<CallSite>),
}

/// `_Output` of the `baml.comptime` namespace.
#[derive(Debug, Deserialize)]
struct Output {
    pieces: Vec<Piece>,
    failures: Vec<Failure>,
    pending: bool,
}

#[derive(Debug, Deserialize)]
struct Piece {
    same: i64,
    code: String,
    is_value: bool,
    at: usize,
}

#[derive(Debug, Deserialize)]
struct Failure {
    at: usize,
    message: String,
}

pub(super) struct Evaluation<'a> {
    pub(super) builder: &'a dyn Builder,
    pub(super) files: &'a Files,
    pub(super) templates: &'a HashSet<usize>,
    /// The name of the copy that a call needs, if there is one.
    pub(super) copy_of: &'a dyn Fn(&ProjectDatabase, &CallSite) -> Option<String>,
}

impl Evaluation<'_> {
    pub(super) fn run(&self, db: &mut ProjectDatabase, jobs: &[Job]) -> Vec<Outcome> {
        let mut outcomes: Vec<Option<Outcome>> = jobs
            .iter()
            .map(|job| {
                if job.evaluator.errors.is_empty() {
                    job.evaluator.constant().map(Outcome::Code)
                } else {
                    Some(Outcome::Failed(job.evaluator.errors.clone()))
                }
            })
            .collect();
        let mut packages: Vec<SourceRoot> = Vec::new();
        for (job, outcome) in jobs.iter().zip(&outcomes) {
            let package = job.target.home.source_root(db);
            if outcome.is_none() && !packages.contains(&package) {
                packages.push(package);
            }
        }
        for package in packages {
            loop {
                let group: Vec<usize> = (0..jobs.len())
                    .filter(|index| {
                        outcomes[*index].is_none()
                            && jobs[*index].target.home.source_root(db) == package
                    })
                    .collect();
                if group.is_empty() {
                    break;
                }
                // What has an error of its own is left out next time.
                for (index, outcome) in self.run_package(db, package, jobs, &group) {
                    outcomes[index] = Some(outcome);
                }
            }
        }
        outcomes
            .into_iter()
            .map(|outcome| outcome.unwrap_or_else(|| unreachable!("each has an outcome")))
            .collect()
    }

    /// Runs `group`, which are jobs for files of `package`. The result has at
    /// least one of them.
    fn run_package(
        &self,
        db: &mut ProjectDatabase,
        package: SourceRoot,
        jobs: &[Job],
        group: &[usize],
    ) -> Vec<(usize, Outcome)> {
        let mut added = Vec::new();
        let texts: Vec<(SourceFile, String)> = self
            .files
            .trees
            .keys()
            .map(|file| (*file, file.text(db).clone()))
            .collect();
        let result = self.run_added(db, package, jobs, group, &mut added);
        for path in added {
            db.remove_file(&path);
        }
        for (file, text) in texts {
            set_code(db, file, &text);
        }
        match result {
            Ok(outcomes) => outcomes,
            // One message is enough for what stops all of them.
            Err(message) => group
                .iter()
                .enumerate()
                .map(|(position, index)| {
                    let message = (position == 0).then(|| message.clone());
                    (*index, Outcome::Blocked(message))
                })
                .collect(),
        }
    }

    fn run_added(
        &self,
        db: &mut ProjectDatabase,
        package: SourceRoot,
        jobs: &[Job],
        group: &[usize],
        added: &mut Vec<PathBuf>,
    ) -> Result<Vec<(usize, Outcome)>, String> {
        let mut own: Vec<(usize, SourceFile, Code)> = Vec::new();
        for (position, &index) in group.iter().enumerate() {
            let home = jobs[index].target.home;
            let folder = db
                .file_location(home)
                .parent()
                .map_or_else(PathBuf::new, PathBuf::from);
            let code = generate::function(
                &format!("_baml_comptime_{position}"),
                &jobs[index].evaluator.body,
            );
            let path = folder.join(format!("__baml_comptime_{position}.baml"));
            let file = db
                .add_or_update_file_in(package, &path, &code.text)
                .map_err(|error| error.to_string())?;
            allow_copy_names(db, file);
            added.push(path);
            own.push((index, file, code));
        }

        // The types are known before the functions are cut out, and the places
        // in the files are still those of `self.files`.
        let mut outcomes = Vec::new();
        for (index, file, code) in &mut own {
            match self.complete(db, *file, code, &jobs[*index]) {
                Ok(edits) => code.edit(edits),
                Err(outcome) => outcomes.push((*index, outcome)),
            }
        }
        if !outcomes.is_empty() {
            return Ok(outcomes);
        }
        for (_, file, code) in &own {
            set_code(db, *file, &code.text);
        }
        for file in self.files.trees.keys() {
            let text = self.without_comptime(db, *file);
            set_code(db, *file, &text);
        }
        let main_path = db.root_directory(package).join("__baml_comptime_main.baml");
        let names: Vec<String> = own
            .iter()
            .enumerate()
            .map(|(position, (_, file, _))| {
                file_package(db, *file)
                    .namespace_path
                    .iter()
                    .map(ToString::to_string)
                    .chain([format!("_baml_comptime_{position}")])
                    .collect::<Vec<_>>()
                    .join(".")
            })
            .collect();
        db.add_or_update_file_in(package, &main_path, &main(&names))
            .map_err(|error| error.to_string())?;
        added.push(main_path);
        let seeds: Vec<SourceFile> = package
            .files(db)
            .iter()
            .copied()
            .filter(|file| !self.files.trees.contains_key(file))
            .collect();
        for (file, text) in slice::needed_by(db, package, &seeds) {
            set_code(db, file, &text);
        }

        let mut failed: Vec<(usize, Vec<(TextRange, String)>)> = Vec::new();
        let mut elsewhere = None;
        for file in crate::written_world(db, package) {
            let job = own.iter().find(|(_, other, _)| *other == file);
            let mut errors = Vec::new();
            for diagnostic in db.check_file(file) {
                if diagnostic.severity != Severity::Error {
                    continue;
                }
                let message = diagnostic.message_with_primary_label().into_owned();
                let Some((index, _, code)) = job else {
                    elsewhere.get_or_insert_with(|| {
                        let path = file.path(db);
                        format!(
                            "this `comptime` code cannot run, since the program has an error in \
                             `{path}`: {message}"
                        )
                    });
                    continue;
                };
                let place = diagnostic
                    .primary_span()
                    .and_then(|span| code.place_of(span.range))
                    .unwrap_or(jobs[*index].name);
                if !errors.contains(&(place, message.clone())) {
                    errors.push((place, message));
                }
            }
            if let Some((index, ..)) = job
                && !errors.is_empty()
            {
                failed.push((*index, errors));
            }
        }
        if failed.is_empty() && elsewhere.is_none() {
            let mut io = Io::default();
            for (index, file, code) in &own {
                let errors: Vec<_> = io
                    .errors(db, *file)
                    .into_iter()
                    .filter_map(|(range, message)| Some((code.place_of(range)?, message)))
                    .collect();
                if !errors.is_empty() {
                    failed.push((*index, errors));
                }
            }
        }
        if !failed.is_empty() {
            return Ok(failed
                .into_iter()
                .map(|(index, errors)| (index, Outcome::Failed(errors)))
                .collect());
        }
        if let Some(message) = elsewhere {
            return Err(message);
        }

        let entry = Entry {
            main: MAIN.to_string(),
            calls: (0..own.len()).map(call_name).collect(),
            what: "`comptime` code",
        };
        let program = match make_program(db, self.builder, package, &entry) {
            Ok(program) => program,
            Err(BuildError::Calls(calls)) => {
                return Ok(calls
                    .into_iter()
                    .map(|(position, message)| {
                        let index = own[position].0;
                        (index, Outcome::Failed(vec![(jobs[index].name, message)]))
                    })
                    .collect());
            }
            Err(BuildError::Other(message)) => return Err(message),
        };
        let folder = db.root_directory(package).to_path_buf();
        let run = |positions: &[usize]| -> Result<Vec<Output>, String> {
            let outputs: Vec<Output> = run::run(program.path(), &folder, positions)?;
            if outputs.len() == positions.len() {
                Ok(outputs)
            } else {
                Err("its answer is broken".to_string())
            }
        };
        let all: Vec<usize> = (0..own.len()).collect();
        let outputs: Vec<Result<Output, String>> = match run(&all) {
            Ok(outputs) => outputs.into_iter().map(Ok).collect(),
            Err(error) if all.len() == 1 => vec![Err(error)],
            // Which one stopped the program is found by running each alone.
            Err(_) => all
                .iter()
                .map(|position| run(&[*position]).map(|mut outputs| outputs.remove(0)))
                .collect(),
        };
        Ok(own
            .iter()
            .zip(outputs)
            .map(|((index, ..), output)| {
                let job = &jobs[*index];
                let outcome = match output {
                    Ok(output) => outcome(db, job, output),
                    Err(error) => Outcome::Failed(vec![(
                        job.name,
                        format!("the `comptime` code stopped: {error}"),
                    )]),
                };
                (*index, outcome)
            })
            .collect())
    }

    /// What the types say about the evaluator in `file`: the types of the values
    /// that it writes, and the copies that it calls.
    fn complete(
        &self,
        db: &ProjectDatabase,
        file: SourceFile,
        code: &Code,
        job: &Job,
    ) -> Result<Vec<(TextRange, String)>, Outcome> {
        let mut edits = Vec::new();
        let viewpoint = Viewpoint::for_file(db, file);
        for (call, ty) in scan::value_types(db, file) {
            let at = code.types.iter().find(|at| {
                call.contains(**at)
                    && !code
                        .types
                        .iter()
                        .any(|other| other < *at && call.contains(*other))
            });
            if let (Some(at), Ok(text)) = (at, viewpoint.source_text(&ty)) {
                let inside = TextRange::empty(*at + TextSize::from(1));
                edits.push((inside, text.replace('\\', "\\\\").replace('"', "\\\"")));
            }
        }
        let mut needs = Vec::new();
        let mut errors = Vec::new();
        for call in scan::calls(db, self.files, &[file]) {
            let place = code.place_of(call.name).unwrap_or(job.name);
            if let Some(message) = scan::misuse(self.files, &call, self.templates) {
                errors.push((place, message));
                continue;
            }
            if !self.templates.contains(&call.callee) {
                continue;
            }
            match (self.copy_of)(db, &call) {
                Some(name) => {
                    edits.push((call.name, name));
                    edits.extend(call.arguments.map(|range| (range, String::new())));
                }
                None => needs.push(CallSite {
                    file: job.target.home,
                    owner: None,
                    name: place,
                    ..call
                }),
            }
        }
        if !errors.is_empty() {
            return Err(Outcome::Failed(errors));
        }
        if !needs.is_empty() {
            return Err(Outcome::Needs(needs));
        }
        Ok(edits)
    }

    /// The text of `file` for a program that runs before all `comptime` code did.
    /// A function that has some stops with a message that says so.
    fn without_comptime(&self, db: &ProjectDatabase, file: SourceFile) -> String {
        let mut text = file.text(db).clone();
        let mut edits: Vec<(TextRange, &str)> = self
            .files
            .functions
            .iter()
            .filter(|function| function.file == file && function.has_comptime)
            .filter_map(|function| Some((function.body?, STUB)))
            .collect();
        for item in self.files.others.iter().filter(|item| item.file == file) {
            edits.extend(item.without_comptime());
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start()));
        for (range, new) in edits {
            text.replace_range(std::ops::Range::<usize>::from(range), new);
        }
        text
    }
}

fn outcome(db: &ProjectDatabase, job: &Job, output: Output) -> Outcome {
    if output.pending {
        return Outcome::Waiting;
    }
    let place = |at: usize| job.evaluator.places.get(at).copied().unwrap_or(job.name);
    if !output.failures.is_empty() {
        return Outcome::Failed(
            output
                .failures
                .into_iter()
                .map(|failure| (place(failure.at), failure.message))
                .collect(),
        );
    }
    let mut fragments = Vec::new();
    for piece in output.pieces {
        match usize::try_from(piece.same) {
            Ok(segment) => fragments.extend(job.evaluator.segments[segment].iter().cloned()),
            Err(_) => {
                let code = if piece.is_value {
                    scan::with_package(db, job.target.home, &piece.code)
                } else {
                    piece.code
                };
                fragments.push(fragment(&job.target, code, place(piece.at)));
            }
        }
    }
    Outcome::Code(fragments)
}

const MAIN: &str = "_baml_comptime_main";

fn call_name(position: usize) -> String {
    format!("_baml_comptime_call_{position}")
}

/// The entry point, which runs the evaluators that its input has the numbers of.
fn main(names: &[String]) -> String {
    let mut out = String::new();
    let mut arms = String::new();
    for (position, name) in names.iter().enumerate() {
        let call = call_name(position);
        writeln!(
            out,
            "function {call}() -> baml.comptime._Output {{ root.{name}() }}"
        )
        .unwrap_or_else(|_| unreachable!("a string takes any text"));
        writeln!(arms, "            {position} => root.{call}(),")
            .unwrap_or_else(|_| unreachable!("a string takes any text"));
    }
    write!(
        out,
        r#"function {MAIN}() -> string {{
    let wanted = baml.json.decode<int[]>(baml.io.input(null));
    let outputs = wanted.map((number) -> {{
        match (number) {{
{arms}            _ => baml.comptime._Output.new(),
        }}
    }});
    `{marker}${{baml.json.stringify(outputs)}}`
}}
"#,
        marker = run::MARKER
    )
    .unwrap_or_else(|_| unreachable!("a string takes any text"));
    out
}
