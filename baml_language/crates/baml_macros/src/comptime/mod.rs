//! Runs the `comptime` code of a program, after its macros and before anything
//! is compiled.
//!
//! A generic function with `comptime` code gets a copy for every type it is
//! called with, and the calls are changed to call the copies. In a copy, and in
//! any other function, the `comptime` code is replaced by what it computes: a loop
//! by its repeated body, a condition by one of its branches, a value by its code.
//! No later phase of the compiler knows about `comptime`, so each copy is checked
//! like a function that the user wrote.
//!
//! The types of the calls come from the ordinary type checker, and the `comptime`
//! code is run by the ordinary compiler: see `generate` for the program that it
//! becomes, and `evaluate` for how that is run.
//!
//! This happens in rounds. The copies of one round can call functions that need
//! copies in the next.

mod evaluate;
mod generate;
mod io;
mod scan;

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use baml_db::{
    Expansion, ProjectDatabase, Setter as _, SourceFile, SourceRoot, Stage,
    baml_compiler2_hir_ty::render::Viewpoint, marked_variable,
};
use baml_syntax::tree::AnyNodeId;
pub(crate) use scan::{keywords, without_comptime};
use text_size::TextRange;

use crate::{
    Builder,
    comptime::{
        evaluate::{Evaluation, Job, Outcome},
        generate::{Evaluator, Generator, Target, fragment},
        scan::{Argument, CallSite, Files, Function, Owner},
    },
    set_text,
    text::{FileText, Fragment},
};

/// How many copies can need each other: a function that calls itself with an
/// ever bigger type has no last one.
const DEPTH_LIMIT: usize = 16;

/// The body of a function that is only there for its copies.
pub(super) const STUB: &str = "{ baml.comptime._pending() }";

/// Whether the program has code for this stage.
pub(crate) fn is_used(db: &ProjectDatabase, packages: &[SourceRoot]) -> bool {
    packages
        .iter()
        .flat_map(|root| root.files(db))
        .any(|file| mentions(file.text(db)))
}

fn mentions(text: &str) -> bool {
    ["comptime", "reflect.field", "reflect.build"]
        .iter()
        .any(|word| text.contains(word))
}

/// Replaces all `comptime` code in `texts`, which are the files of `packages`.
/// `runs` is the number of the last macro that was run.
pub(crate) fn expand(
    db: &mut ProjectDatabase,
    builder: &dyn Builder,
    texts: &mut HashMap<SourceFile, FileText>,
    packages: &[SourceRoot],
    runs: usize,
) {
    let files: Vec<SourceFile> = packages
        .iter()
        .flat_map(|root| root.files(db).iter().copied())
        .collect();
    // What macros made can have names that a user cannot write.
    for file in &files {
        if let Some(text) = texts.get(file).filter(|text| text.is_changed()) {
            file.set_expansion(db).to(Some(Arc::new(text.expansion())));
        }
    }
    // Nothing runs in a program with a syntax error, which is reported on its own.
    let has_errors = |file: &SourceFile| !baml_parser::typed_parse_errors(db, *file).is_empty();
    if files.iter().any(has_errors) {
        for file in files {
            let errors: Vec<TextRange> = baml_parser::typed_parse_errors(db, file)
                .iter()
                .map(baml_parser::ParseError::range)
                .collect();
            let edits = scan::stubs(&baml_parser::typed_tree(db, file), &errors)
                .into_iter()
                .map(|(range, new)| (range, vec![Fragment::Computed(new.to_string(), range)]))
                .collect();
            if let Some(text) = texts.get_mut(&file) {
                text.edit(edits);
            }
        }
        return;
    }
    let mut expander = Expander {
        builder,
        texts,
        files,
        copies: HashMap::new(),
        wanted: Vec::new(),
        depths: HashMap::new(),
        refused: HashSet::new(),
        next: runs + 1,
    };
    for file in expander.files.clone() {
        allow_copy_names(db, file);
    }
    expander.plain_macros(db);
    while expander.round(db) {}
    expander.remove_originals(db);
    for file in expander.files {
        file.set_expansion(db).to(None);
    }
}

/// Changes the text of a file while this stage runs.
fn set_code(db: &mut ProjectDatabase, file: SourceFile, text: &str) {
    if file.text(db) != text {
        set_text(db, file, text);
        allow_copy_names(db, file);
    }
}

/// Lets `file` have the names of copies, which only the compiler can write.
fn allow_copy_names(db: &mut ProjectDatabase, file: SourceFile) {
    let expansion = Expansion::internal(file.text(db));
    file.set_expansion(db).to(Some(Arc::new(expansion)));
}

/// A copy of a function: which one, in which file if not its own, and the types.
type CopyKey = (String, Option<SourceFile>, Vec<String>);

/// A copy to make.
#[derive(Debug, Clone)]
struct Request {
    key: CopyKey,
    /// The function, by its key: its place changes with every round.
    function: String,
    target: Target,
    depth: usize,
}

struct Expander<'a> {
    builder: &'a dyn Builder,
    texts: &'a mut HashMap<SourceFile, FileText>,
    files: Vec<SourceFile>,
    /// The names of the copies that were made.
    copies: HashMap<CopyKey, String>,
    /// The copies that only `comptime` code needs so far.
    wanted: Vec<Request>,
    /// For each copy by its name, how many copies led to it.
    depths: HashMap<String, usize>,
    /// The calls and functions with an error, which are not tried again.
    refused: HashSet<(SourceFile, TextRange)>,
    next: usize,
}

type Edits = HashMap<SourceFile, Vec<(TextRange, Vec<Fragment>)>>;

/// Changes the calls of `sites` that need a copy, once there is one.
struct Redirect {
    file: SourceFile,
    name: TextRange,
    arguments: Option<TextRange>,
    key: CopyKey,
}

impl Expander<'_> {
    /// All of a macro runs at compile time, so `comptime` says nothing new there.
    /// The macros that ran are gone, and the others are checked.
    fn plain_macros(&mut self, db: &mut ProjectDatabase) {
        for file in self.files.clone() {
            if !file.text(db).contains("macro") || !mentions(file.text(db)) {
                continue;
            }
            let tree = baml_parser::typed_tree(db, file);
            let edits: Vec<_> = crate::slice::macro_ids(&tree)
                .into_iter()
                .flat_map(|id| keywords(&tree, AnyNodeId::of(id)))
                .map(|range| (range, vec![Fragment::Blank(range)]))
                .collect();
            if let Some(text) = self.texts.get_mut(&file) {
                text.edit(edits);
                set_code(db, file, text.text());
            }
        }
    }

    fn fail(&mut self, file: SourceFile, range: TextRange, message: impl Into<String>) {
        if let Some(text) = self.texts.get_mut(&file) {
            let written = text.written_range(range);
            text.fail_in(Stage::Comptime, range, message);
            self.refused.insert((file, written));
        }
    }

    fn is_refused(&self, file: SourceFile, range: TextRange) -> bool {
        self.refused
            .contains(&(file, self.texts[&file].written_range(range)))
    }

    /// Makes what the program needs now, and says whether there can be more.
    fn round(&mut self, db: &mut ProjectDatabase) -> bool {
        let files = scan::scan(db, &self.files);
        let calls = scan::calls(db, &files, &self.files);
        let templates = templates(&files, &calls);
        for call in &calls {
            if let Some(message) = scan::misuse(&files, call, &templates)
                && !self.is_refused(call.file, call.name)
            {
                self.fail(call.file, call.name, message);
            }
        }

        let mut requests: Vec<Request> = std::mem::take(&mut self.wanted);
        let mut redirects: Vec<Redirect> = Vec::new();
        for call in &calls {
            if !templates.contains(&call.callee)
                || call.owner.is_some_and(|owner| templates.contains(&owner))
                || self.is_refused(call.file, call.name)
            {
                continue;
            }
            match self.request(db, &files, call) {
                Ok(request) => {
                    redirects.push(Redirect {
                        file: call.file,
                        name: call.name,
                        arguments: call.arguments,
                        key: request.key.clone(),
                    });
                    requests.push(request);
                }
                Err(message) => {
                    // Without a message something else is reported there.
                    if let Some(message) = message {
                        self.fail(call.file, call.name, message);
                    }
                }
            }
        }

        let mut jobs: Vec<Job> = Vec::new();
        let mut made: HashSet<CopyKey> = HashSet::new();
        for request in requests {
            if self.copies.contains_key(&request.key) || !made.insert(request.key.clone()) {
                continue;
            }
            if let Some(job) = self.copy_job(db, &files, request) {
                jobs.push(job);
            }
        }
        jobs.extend(self.method_jobs(db, &files));
        jobs.extend(in_place_jobs(db, &files, &templates));

        let mut edits: Edits = HashMap::new();
        let this = &*self;
        let outcomes = Evaluation {
            builder: this.builder,
            files: &files,
            templates: &templates,
            copy_of: &|db, call| {
                let request = this.request(db, &files, call).ok()?;
                this.copies.get(&request.key).cloned()
            },
        }
        .run(db, &jobs);
        let mut has_progress = false;
        let mut waiting: Vec<usize> = Vec::new();
        for (index, (job, outcome)) in jobs.iter().zip(outcomes).enumerate() {
            let fragments = match outcome {
                Outcome::Code(fragments) => fragments,
                Outcome::Failed(errors) => {
                    for (range, message) in errors {
                        let message = match &job.label {
                            Some(label) => format!("{message} (in `{label}`)"),
                            None => message,
                        };
                        self.fail(job.file, range, message);
                    }
                    job.stub.clone()
                }
                Outcome::Blocked(message) => {
                    if let Some(message) = message {
                        self.fail(job.file, job.name, message);
                    }
                    job.stub.clone()
                }
                Outcome::Waiting => {
                    waiting.push(index);
                    continue;
                }
                Outcome::Needs(sites) => {
                    waiting.push(index);
                    for site in &sites {
                        match self.request(db, &files, site) {
                            Ok(request) => {
                                has_progress = true;
                                self.wanted.push(request);
                            }
                            Err(message) => {
                                let message = message.unwrap_or_else(|| {
                                    "the type of this call is not known at compile time".to_string()
                                });
                                self.fail(job.file, site.name, message);
                                edits
                                    .entry(job.target.home)
                                    .or_default()
                                    .push((job.replaced, job.stub.clone()));
                                waiting.retain(|other| *other != index);
                                has_progress = true;
                                break;
                            }
                        }
                    }
                    continue;
                }
            };
            has_progress = true;
            edits
                .entry(job.target.home)
                .or_default()
                .push((job.replaced, fragments));
            if let Some((key, name, depth)) = &job.copy {
                self.copies.insert(key.clone(), name.clone());
                self.depths.insert(name.clone(), *depth);
            }
        }
        if !has_progress {
            for index in waiting {
                let job = &jobs[index];
                self.fail(
                    job.file,
                    job.name,
                    "this function needs its own result at compile time",
                );
                edits
                    .entry(job.target.home)
                    .or_default()
                    .push((job.replaced, job.stub.clone()));
                has_progress = true;
            }
        }
        for redirect in redirects {
            let Some(name) = self.copies.get(&redirect.key) else {
                continue;
            };
            has_progress = true;
            let edits = edits.entry(redirect.file).or_default();
            // The name of a copy in the file of the call has no package.
            let whole = match redirect.key.1 {
                Some(_) => scan::whole_path(&files, redirect.file, redirect.name),
                None => redirect.name,
            };
            edits.push((whole, vec![Fragment::Computed(name.clone(), redirect.name)]));
            if let Some(arguments) = redirect.arguments {
                edits.push((arguments, vec![]));
            }
        }
        for (file, mut edits) in edits {
            edits.sort_by_key(|(range, _)| (range.start(), range.end()));
            let text = self
                .texts
                .get_mut(&file)
                .unwrap_or_else(|| unreachable!("every file of the packages has a text"));
            text.edit(edits);
            set_code(db, file, text.text());
        }
        has_progress
    }

    /// The copy that `call` needs. The error is a message, or `None` when the
    /// type checker reports what is wrong.
    fn request(
        &self,
        db: &ProjectDatabase,
        files: &Files,
        call: &CallSite,
    ) -> Result<Request, Option<String>> {
        let function = &files.functions[call.callee];
        let name = &function.name;
        let mut types = Vec::new();
        for (param, argument) in function.generics.iter().zip(&call.types) {
            match argument {
                Argument::Type(ty) => types.push((param.clone(), ty)),
                Argument::Unknown => {
                    return Err(Some(format!(
                        "`{param}` is `unknown` here, and `{name}` has to know it at compile time"
                    )));
                }
                Argument::Open(open) => {
                    return Err(Some(format!(
                        "`{name}` has to know `{param}` at compile time, and `{open}` can be any \
                         type here"
                    )));
                }
                Argument::Error => return Err(None),
            }
        }
        if types.len() != function.generics.len() {
            return Err(None);
        }
        let spell = |file: SourceFile| {
            let viewpoint = Viewpoint::for_file(db, file);
            types
                .iter()
                .map(|(param, ty)| Some((param.clone(), viewpoint.source_text(ty).ok()?)))
                .collect::<Option<Vec<(String, String)>>>()
        };
        let (home, types) = if let Some(types) = spell(function.file) {
            (function.file, types)
        } else {
            if function.owner != Owner::File {
                return Err(Some(format!(
                    "`{name}` is a method of another package, which cannot use a type of this one \
                     at compile time yet"
                )));
            }
            let types = spell(call.file).ok_or_else(|| {
                Some(format!(
                    "`{name}` needs a type here that this file has no name for"
                ))
            })?;
            (call.file, types)
        };
        let depth = 1 + call
            .owner
            .and_then(|owner| self.depths.get(&files.functions[owner].name))
            .copied()
            .unwrap_or_default();
        if depth > DEPTH_LIMIT {
            return Err(Some(format!(
                "`{name}` needs a copy of itself for ever more types: it is still not done after \
                 {DEPTH_LIMIT} of them"
            )));
        }
        let is_elsewhere = home != function.file;
        Ok(Request {
            key: (
                function.key.clone(),
                is_elsewhere.then_some(home),
                types.iter().map(|(_, text)| text.clone()).collect(),
            ),
            function: function.key.clone(),
            target: Target {
                home,
                by: is_elsewhere.then(|| self.texts[&call.file].written_range(call.name)),
                types: types.into_iter().collect(),
                self_type: function.self_type.clone(),
            },
            depth,
        })
    }

    fn copy_job(&mut self, db: &ProjectDatabase, files: &Files, request: Request) -> Option<Job> {
        let function = files
            .functions
            .iter()
            .find(|function| function.key == request.function)?;
        let name = marked_variable(&function.name, self.next);
        self.next += 1;
        let mut replace = vec![(function.name_range, name.clone())];
        replace.extend(function.generics_range.map(|range| (range, String::new())));
        let label = format!("{}<{}>", function.name, request.key.2.join(", "));
        let at = if request.target.by.is_some() {
            files.trees[&request.target.home]
                .0
                .text()
                .len()
                .try_into()
                .unwrap_or_default()
        } else {
            function.range.end()
        };
        let copy = Some((request.key, name, request.depth));
        Some(job(
            db,
            files,
            function,
            &request.target,
            replace,
            Place::After(at),
            Some(label),
            copy,
        ))
    }

    /// The copies of interface methods with `comptime` code, for the types that
    /// implement the interface and have no such method.
    fn method_jobs(&self, db: &ProjectDatabase, files: &Files) -> Vec<Job> {
        let mut jobs = Vec::new();
        for implementation in &files.implementations {
            for function in &files.functions {
                if function.owner != Owner::Interface(implementation.interface.clone())
                    || !function.has_comptime
                    || implementation.methods.contains(&function.name)
                {
                    continue;
                }
                let is_elsewhere = implementation.file != function.file;
                let target = Target {
                    home: implementation.file,
                    by: is_elsewhere.then(|| {
                        self.texts[&implementation.file].written_range(implementation.target)
                    }),
                    types: implementation.types.clone(),
                    self_type: implementation.self_type.clone(),
                };
                jobs.push(job(
                    db,
                    files,
                    function,
                    &target,
                    vec![],
                    Place::After(implementation.end),
                    implementation
                        .self_type
                        .as_ref()
                        .map(|name| format!("{name}.{}", function.name)),
                    None,
                ));
            }
        }
        jobs
    }

    /// Takes the bodies of the functions that only have copies out of the
    /// program: their `comptime` code has no meaning without a type.
    fn remove_originals(&mut self, db: &mut ProjectDatabase) {
        let files = scan::scan(db, &self.files);
        let mut edits: Edits = HashMap::new();
        for function in &files.functions {
            if function.has_comptime
                && let Some(body) = function.body
            {
                edits
                    .entry(function.file)
                    .or_default()
                    .push((body, vec![Fragment::Computed(STUB.to_string(), body)]));
            }
        }
        for (file, mut edits) in edits {
            edits.sort_by_key(|(range, _)| range.start());
            if let Some(text) = self.texts.get_mut(&file) {
                text.edit(edits);
            }
        }
    }
}

/// The functions that are copied: those with type parameters and `comptime` code,
/// and those that call one with a type parameter of their own.
fn templates(files: &Files, calls: &[CallSite]) -> HashSet<usize> {
    let mut templates: HashSet<usize> = files
        .functions
        .iter()
        .enumerate()
        .filter(|(_, function)| function.has_comptime && !function.generics.is_empty())
        .map(|(index, _)| index)
        .collect();
    loop {
        let more: Vec<usize> = calls
            .iter()
            .filter(|call| templates.contains(&call.callee))
            .filter_map(|call| {
                let owner = call.owner?;
                let generics = &files.functions[owner].generics;
                let is_own = |argument: &Argument| {
                    matches!(argument, Argument::Open(name) if generics.contains(name))
                };
                (!templates.contains(&owner) && call.types.iter().any(is_own)).then_some(owner)
            })
            .collect();
        if more.is_empty() {
            return templates;
        }
        templates.extend(more);
    }
}

/// The code that is not copied: its `comptime` code runs once.
fn in_place_jobs(db: &ProjectDatabase, files: &Files, templates: &HashSet<usize>) -> Vec<Job> {
    let mut jobs = Vec::new();
    for (index, function) in files.functions.iter().enumerate() {
        if !function.has_comptime
            || templates.contains(&index)
            || matches!(function.owner, Owner::Interface(_))
        {
            continue;
        }
        let target = Target {
            home: function.file,
            by: None,
            types: HashMap::new(),
            self_type: function.self_type.clone(),
        };
        jobs.push(job(
            db,
            files,
            function,
            &target,
            vec![],
            Place::Instead,
            None,
            None,
        ));
    }
    for item in &files.others {
        let target = Target {
            home: item.file,
            by: None,
            types: HashMap::new(),
            self_type: None,
        };
        let (tree, index) = &files.trees[&item.file];
        let evaluator = Generator::new(db, item.file, tree, index, &target, &[]).generate(
            item.node,
            item.range,
            vec![],
        );
        let mut stub = Vec::new();
        let mut done = item.range.start();
        for (range, new) in item.without_comptime() {
            stub.push(Fragment::Same(TextRange::new(done, range.start())));
            stub.push(fragment(&target, new.to_string(), range));
            done = range.end();
        }
        stub.push(Fragment::Same(TextRange::new(done, item.range.end())));
        jobs.push(Job {
            file: item.file,
            target,
            name: item.range,
            replaced: item.range,
            stub,
            evaluator,
            label: None,
            copy: None,
        });
    }
    jobs
}

#[derive(Clone, Copy)]
enum Place {
    Instead,
    After(text_size::TextSize),
}

#[allow(clippy::too_many_arguments)]
fn job(
    db: &ProjectDatabase,
    files: &Files,
    function: &Function,
    target: &Target,
    replace: Vec<(TextRange, String)>,
    place: Place,
    label: Option<String>,
    copy: Option<(CopyKey, String, usize)>,
) -> Job {
    let (tree, index) = &files.trees[&function.file];
    let generate = |range: TextRange, replace| -> Evaluator {
        Generator::new(db, function.file, tree, index, target, &function.open_types).generate(
            AnyNodeId::of(function.id),
            range,
            replace,
        )
    };
    let mut evaluator = generate(function.range, replace.clone());
    // The signature alone has no `comptime` code, or its default values fail too.
    let body = function.body.unwrap_or(function.range);
    let signature = generate(
        TextRange::new(function.range.start(), body.start()),
        replace,
    );
    let mut stub = signature.constant().unwrap_or_default();
    stub.push(fragment(target, STUB.to_string(), body));
    let replaced = match place {
        Place::Instead => function.range,
        Place::After(at) => {
            let line = || fragment(target, "\n".to_string(), function.name_range);
            stub.insert(0, line());
            stub.push(line());
            evaluator.surround(&line());
            TextRange::empty(at)
        }
    };
    Job {
        file: function.file,
        target: target.clone(),
        name: function.name_range,
        replaced,
        stub,
        evaluator,
        label,
        copy,
    }
}
