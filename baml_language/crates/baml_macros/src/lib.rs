//! Runs the macros of a BAML program (BEP-10010).
//!
//! A `macro function` takes a declaration and returns the declarations that
//! stand in its place. [`expand`] does that for every `#[...]` of the packages in
//! a database, before anything is compiled: afterwards their files have the text
//! that the macros made, and a macro is only a function that nobody can export.
//! [`baml_db::Expansion`] leads from that text back to what the user wrote.
//!
//! Macros are BAML code that runs while a program is compiled. They are compiled
//! to a program, which gets the declarations as JSON and returns the text of the
//! new ones. See `slice` for what is in it, and `hygiene` for what the names in the
//! new text mean. A [`Host`] compiles and runs it: the `baml` command as an
//! executable of its own, and `reflect.Package.compile` ([`dynamic`]) in the
//! program that called that.

pub mod dynamic;
mod hygiene;
mod place;
mod read;
mod run;
mod slice;
mod text;
mod tree;

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    ops::Range,
    path::Path,
    rc::Rc,
    sync::Arc,
};

use baml_db::{
    CheckedWorld, Dependency, Name, ProjectDatabase, Setter as _, SourceFile, SourceRoot,
    SourceRootKind, SourceRootSpec,
    baml_compiler_diagnostics::DiagnosticId,
    baml_compiler2_hir::{
        file_package::{artifact_source_path, file_package},
        package::{
            edge_table, is_served_from_interface, path_package, visible_packages, world_files,
        },
    },
    baml_compiler2_hir_ty::package_interface::mounted_quote_files,
    collect_compiler2_diagnostics_narrowed,
};
use baml_parser::ParseError;
use baml_syntax::{
    nodes::{FileTree, MacroAttribute},
    tree::{Id, NodeUnion},
};
use sha2::{Digest as _, Sha256};
use text_size::{TextRange, TextSize};

use crate::{
    place::Place,
    read::{Annotated, Reader},
    run::{BuildError, Call, Request},
    slice::{ItemPath, Macros, Stage},
    text::{Edit, FileText, Fragment, Quoted},
};
pub use crate::{
    run::{Answer, Answers, Entry, Host, MAIN, Output},
    tree::answer as answer_question,
};

/// How often the result of a macro can have another macro on it.
const DEPTH_LIMIT: usize = 64;

/// What a program calls the package of its macros, when that is another one than
/// that of its entry point.
const PACKAGE: &str = "macros";

/// Runs every macro of the program. What goes wrong is in the diagnostics of the
/// files. When `host` stops, the database is not fit to be used.
pub fn expand<H: Host>(db: &mut ProjectDatabase, host: &mut H) {
    let uses_macros = |file: &SourceFile| {
        let text = file.text(db);
        text.contains("#[") || text.contains("macro")
    };
    let packages = in_dependency_order(db);
    if !(packages.iter()).any(|root| root.files(db).iter().any(uses_macros)) {
        return;
    }
    let mut expander = Expander {
        host,
        macros: HashMap::new(),
        rust_macros: HashMap::new(),
        texts: HashMap::new(),
        broken: HashSet::new(),
        programs: HashMap::new(),
        runs: 0,
    };
    for root in db.source_roots() {
        // The macros of the standard library would be expanded when it is built.
        if root.kind(db) != SourceRootKind::Stdlib
            && let Some(macros) = slice::macros_of_mounted(db, root)
        {
            expander.macros.insert(root, macros);
        }
    }
    for root in packages {
        let macros = slice::macros_of(db, root, Stage::WithoutRust);
        for file in root.files(db) {
            let text = FileText::new(*file, file.text(db).clone());
            expander.texts.insert(*file, text);
        }
        expander.report(&macros);
        if !macros.errors.is_empty() {
            expander.broken.insert(root);
        }
        expander.macros.insert(root, macros);
        expander.expand_package(db, root);
    }
    for (file, text) in expander.texts {
        set_text(db, file, text.text());
        if let Some(expansion) = text.into_expansion() {
            file.set_expansion(db).to(Some(Arc::new(expansion)));
        }
    }
}

/// The packages with source that a user wrote, each after those it uses.
fn in_dependency_order(db: &ProjectDatabase) -> Vec<SourceRoot> {
    fn add(db: &ProjectDatabase, root: SourceRoot, out: &mut Vec<SourceRoot>) {
        let is_users = matches!(
            root.kind(db),
            SourceRootKind::Workspace | SourceRootKind::Dependency
        );
        if !is_users || out.contains(&root) {
            return;
        }
        for edge in root.dependencies(db) {
            add(db, edge.root, out);
        }
        out.push(root);
    }
    let mut out = Vec::new();
    for root in db.source_roots() {
        add(db, root, &mut out);
    }
    out
}

type CallsAndProgram<H> = (Vec<Call>, Rc<<H as Host>::Program>);

struct Expander<'a, H: Host> {
    host: &'a mut H,
    macros: HashMap<SourceRoot, Macros>,
    /// The macros that need the Rust of their package, once one is used.
    rust_macros: HashMap<SourceRoot, Macros>,
    texts: HashMap<SourceFile, FileText>,
    /// The packages whose macros cannot run. Why is reported once.
    broken: HashSet<SourceRoot>,
    /// The last program of each package, without its Rust and with it, and what it
    /// can call.
    programs: HashMap<(SourceRoot, bool), CallsAndProgram<H>>,
    /// How many `#[...]` of this package have been run.
    runs: usize,
}

/// One `#[...]` to run.
struct Use {
    file: SourceFile,
    /// The declaration with its `#[...]`.
    target: TextRange,
    /// Whether it is in another declaration.
    is_member: bool,
    attribute: TextRange,
    /// The name of the macro as it is written.
    name: String,
    package: SourceRoot,
    /// Whether the macro needs the Rust of its package.
    with_rust: bool,
    call: Call,
    /// The calls of the macros below it on the declaration, as far as they are of
    /// the same package. One program can then run all of them.
    later: Vec<Call>,
    /// The declaration as JSON.
    item: String,
}

/// Why a macro has no result. `None` when that is reported somewhere else.
type Failure = Option<String>;

impl<H: Host> Expander<'_, H> {
    fn text(&mut self, file: SourceFile) -> &mut FileText {
        self.texts
            .get_mut(&file)
            .unwrap_or_else(|| unreachable!("every file of the package was added"))
    }

    fn expand_package(&mut self, db: &mut ProjectDatabase, root: SourceRoot) {
        let files: Vec<SourceFile> = root.files(db).clone();
        // The text that is made must not depend on what else is expanded.
        self.runs = 0;
        for depth in 0.. {
            let mut uses = Vec::new();
            for file in &files {
                if self.texts[file].text().contains("#[") {
                    uses.extend(self.uses_in(db, *file));
                }
            }
            let is_done = uses.is_empty() || depth == DEPTH_LIMIT;
            if is_done {
                for file in &files {
                    self.blank_attributes(*file, depth);
                }
            }
            // `run` reads the names of the texts.
            for file in &files {
                set_text(db, *file, self.texts[file].text());
            }
            if is_done || self.host.is_stopped() {
                return;
            }
            // The Rust of this package can use what the other macros make.
            let is_late = |one: &Use| one.package == root && one.with_rust;
            if !uses.iter().all(is_late) {
                uses.retain(|one| !is_late(one));
            }
            self.run(db, &uses);
        }
    }

    fn report(&mut self, macros: &Macros) {
        for (file, range, message) in &macros.errors {
            self.text(*file).fail(*range, message);
        }
    }

    /// The macros that `one` is among.
    fn macros_with(&self, one: &Use) -> &Macros {
        if one.with_rust {
            &self.rust_macros[&one.package]
        } else {
            &self.macros[&one.package]
        }
    }

    /// Takes away every `#[...]` that is left in `file`.
    fn blank_attributes(&mut self, file: SourceFile, depth: usize) {
        let message = if depth == DEPTH_LIMIT {
            format!("there are more than {DEPTH_LIMIT} macros on this, or on what they make")
        } else {
            "a macro cannot go here".to_string()
        };
        let text = self.text(file);
        let parsed = baml_parser::parse(text.text());
        let tree = parsed.tree;
        for id in tree.arenas().ids::<MacroAttribute>() {
            let range = Reader::new(&tree).range_of(id);
            // A syntax error can be why it is not on a declaration.
            if !fail_syntax(text, &parsed.errors, range) && parsed.errors.is_empty() {
                text.fail(range, message.as_str());
            }
            text.blank(range);
        }
    }

    /// The macros of `file` to run next: the first of each declaration that is
    /// not in another one with a macro. One that cannot run is taken away, and the
    /// next one on its declaration takes its place.
    fn uses_in(&mut self, db: &ProjectDatabase, file: SourceFile) -> Vec<Use> {
        loop {
            let parsed = baml_parser::parse(self.texts[&file].text());
            let tree = parsed.tree;
            let reader = Reader::new(&tree);
            let mut uses = Vec::new();
            let mut is_changed = false;
            for one in reader.annotated(tree.root_id()) {
                // A syntax error is all that there is to report about a declaration.
                let is_broken = (parsed.errors.iter())
                    .any(|error| one.range.contains_inclusive(error.range().start()));
                let read = if is_broken {
                    Err(None)
                } else {
                    self.read_use(db, file, &tree, &one)
                };
                match read {
                    Ok(one) => uses.push(one),
                    Err(message) => {
                        let range = reader.range_of(one.attribute);
                        let text = self.text(file);
                        fail_syntax(text, &parsed.errors, range);
                        if let Some(message) = message {
                            text.fail(range, message);
                        }
                        text.blank(range);
                        is_changed = true;
                    }
                }
            }
            if !is_changed {
                return uses;
            }
        }
    }

    fn read_use(
        &self,
        db: &ProjectDatabase,
        file: SourceFile,
        tree: &FileTree,
        one: &Annotated,
    ) -> Result<Use, Failure> {
        let reader = Reader::new(tree);
        let (name, package, with_rust, call) =
            self.read_call(db, file, tree, one.attribute, one.kind)?;
        let later = (one.others.iter())
            .filter_map(|attribute| self.read_call(db, file, tree, *attribute, one.kind).ok())
            .filter(|(_, other, other_rust, _)| (*other, *other_rust) == (package, with_rust))
            .map(|(.., call)| call)
            .collect();
        let items = tree.list(tree.get(tree.root()).items);
        Ok(Use {
            file,
            target: one.range,
            is_member: !items.iter().any(|item| item.node_id() == one.node),
            attribute: reader.range_of(one.attribute),
            name,
            package,
            with_rust,
            call,
            later,
            item: reader.json(one.node, one.attribute)?.to_string(),
        })
    }

    /// The name of the macro of a `#[...]`, its package, whether it needs the Rust
    /// of that, and how it is called with a declaration of the class `kind`.
    fn read_call(
        &self,
        db: &ProjectDatabase,
        file: SourceFile,
        tree: &FileTree,
        attribute: Id<MacroAttribute>,
        kind: &'static str,
    ) -> Result<(String, SourceRoot, bool, Call), Failure> {
        let reader = Reader::new(tree);
        let node = tree.get(attribute);
        let syntax_error = || "this macro has a syntax error".to_string();
        let path = node.path.map_err(|_| syntax_error())?;
        let name = reader.text(reader.range_of(path)).to_string();
        let (package, (namespace, item)) = self.find_macro(db, file, &name)?;
        if self.broken.contains(&package) {
            return Err(None);
        }
        let args = match node.args {
            None => String::new(),
            Some(args) if slice::are_constants(tree, args) => {
                let inner = &reader.text(reader.range_of(args))[1..];
                let inner = inner.strip_suffix(')').ok_or_else(syntax_error)?;
                inner.trim().to_string()
            }
            Some(_) => {
                return Err(Some(format!(
                    "the arguments of `{name}` must be constants: strings, numbers, booleans, \
                     null, or lists and maps of them"
                )));
            }
        };
        let with_rust =
            (self.macros[&package].with_rust).contains(&(namespace.clone(), item.clone()));
        let path: Vec<&str> = namespace.iter().chain([&item]).map(Name::as_str).collect();
        let call = Call {
            path: path.join("."),
            kind,
            args,
        };
        Ok((name, package, with_rust, call))
    }

    /// The macro that `written` names in `file`: `logged` in its namespace,
    /// `root.debug.logged`, or `tools.logged` in a dependency.
    fn find_macro(
        &self,
        db: &ProjectDatabase,
        file: SourceFile,
        written: &str,
    ) -> Result<(SourceRoot, ItemPath), Failure> {
        let here = file_package(db, file);
        let segments: Vec<Name> = (written.split('.'))
            .map(|part| Name::new(part.trim()))
            .collect();
        let (package, path) = match segments.as_slice() {
            [first, namespace @ .., name] => {
                let package = path_package(db, here.root, first).ok_or_else(|| {
                    format!(
                        "there is no package `{first}` here. A macro in another namespace of \
                         this package is `root.{written}`"
                    )
                })?;
                (package, (namespace.to_vec(), name.clone()))
            }
            [name] => (here.root, (here.namespace_path, name.clone())),
            [] => unreachable!("a path has a name"),
        };
        let macros = self.macros.get(&package);
        if macros.is_some_and(|macros| macros.paths.contains(&path)) {
            return Ok((package, path));
        }
        let place = Place {
            root: package,
            namespace: path.0,
        };
        Err(if !place.declares_function(db, &path.1) {
            Some(format!("there is no macro `{written}`"))
        } else if self.broken.contains(&package) {
            None
        } else {
            Some(format!(
                "`{written}` is not a macro: declare it as `macro function`"
            ))
        })
    }

    /// Runs `uses` and puts the results in their place.
    fn run(&mut self, db: &mut ProjectDatabase, uses: &[Use]) {
        let mut edits: HashMap<SourceFile, Vec<(&Use, Edit)>> = HashMap::new();
        let programs: BTreeSet<_> = (uses.iter().map(|one| (one.package, one.with_rust))).collect();
        for (package, with_rust) in programs {
            let own: Vec<&Use> = uses
                .iter()
                .filter(|one| (one.package, one.with_rust) == (package, with_rust))
                .collect();
            if with_rust && !self.rust_macros.contains_key(&package) {
                let macros = slice::macros_of(db, package, Stage::WithRust);
                self.report(&macros);
                self.rust_macros.insert(package, macros);
            }
            if with_rust && !self.rust_macros[&package].errors.is_empty() {
                for one in own {
                    self.fail(one, None);
                }
                continue;
            }
            for (one, result) in own.iter().zip(self.run_macros_of(db, package, &own)) {
                match result.and_then(|output| Ok(self.fragments(db, one, output)?)) {
                    Ok(fragments) => {
                        let edit = (one.target, fragments);
                        edits.entry(one.file).or_default().push((*one, edit));
                    }
                    Err(message) => self.fail(one, message),
                }
            }
        }
        let mut changed = Vec::new();
        for (file, mut edits) in edits {
            let errors_before = baml_parser::parse(self.texts[&file].text()).errors.len();
            let is_broken = |edits: &[(&Use, Edit)]| {
                let mut text = self.texts[&file].clone();
                text.edit(edits.iter().map(|(_, edit)| edit.clone()).collect());
                let parsed = baml_parser::parse(text.text());
                let is_new = parsed.errors.len() > errors_before;
                let made = |error: &&ParseError| {
                    let at = error.range().start();
                    (edits.iter()).any(|(one, _)| {
                        one.attribute
                            .contains(text.written_range(TextRange::empty(at)).start())
                    })
                };
                let error = (parsed.errors.iter().find(made)).or(parsed.errors.first());
                error.filter(|_| is_new).map(ToString::to_string)
            };
            // The parser reports a missing `}` at the code after it, which can be
            // the user's.
            if is_broken(&edits).is_some() {
                let mut failures = Vec::new();
                edits.retain(|edit| {
                    let error = is_broken(std::slice::from_ref(edit));
                    let is_good = error.is_none();
                    failures.extend(error.map(|error| (edit.0, error)));
                    is_good
                });
                for (one, error) in failures {
                    let message = format!("the code it made has a syntax error: {error}");
                    self.fail(one, Some(message));
                }
            }
            let text = self.text(file);
            text.edit(edits.into_iter().map(|(_, edit)| edit).collect());
            if text.has_quoted() {
                hygiene::mark_variables(text);
                changed.push(file);
            }
        }
        for one in uses {
            set_text(db, one.file, self.texts[&one.file].text());
        }
        for file in changed {
            let text = self.text(file);
            hygiene::resolve_names(db, text);
            text.forget_quotes();
        }
    }

    /// Leaves the declaration as it is, without the macro.
    fn fail(&mut self, one: &Use, message: Failure) {
        let text = self.text(one.file);
        if let Some(message) = message {
            text.fail(one.attribute, format!("`{}` failed: {message}", one.name));
        }
        text.blank(one.attribute);
    }

    /// What stands in the place of `one`.
    fn fragments(
        &mut self,
        db: &ProjectDatabase,
        one: &Use,
        output: Vec<Output>,
    ) -> Result<Vec<Fragment>, String> {
        self.runs += 1;
        let run = self.runs;
        let text = &self.texts[&one.file];
        let by = text.written_range(one.attribute);
        let made = |text: String, quoted| Fragment::Made { text, by, quoted };
        let mut fragments = Vec::new();
        for item in output {
            if one.is_member && item.kind != one.call.kind {
                return Err(format!(
                    "it returned `baml.ast.{}`. In another declaration it can only return \
                     `baml.ast.{}`",
                    item.kind, one.call.kind
                ));
            }
            for piece in item.pieces {
                let next = if !piece.file.is_empty() {
                    let place = Rc::new(self.place_of_quote(db, one, &piece)?);
                    made(piece.text, Some(Quoted { run, place }))
                } else if let Some(range) = u32::try_from(piece.at)
                    .ok()
                    .and_then(|at| at.checked_add(u32::try_from(piece.text.len()).ok()?))
                    .map(|end| {
                        let end = TextSize::from(end);
                        TextRange::new(end - TextSize::of(piece.text.as_str()), end)
                    })
                    .filter(|range| {
                        let range = std::ops::Range::<usize>::from(*range);
                        text.text().get(range) == Some(&piece.text)
                    })
                {
                    Fragment::Same(range)
                } else {
                    made(piece.text, None)
                };
                push(&mut fragments, next);
            }
            push(&mut fragments, made("\n".to_string(), None));
        }
        Ok(fragments)
    }

    /// Where the `quote` is that `piece` is of. Two packages can have a file with the
    /// same path.
    fn place_of_quote(
        &self,
        db: &ProjectDatabase,
        one: &Use,
        piece: &run::Piece,
    ) -> Result<Place, String> {
        // The program was built with these texts.
        let texts = &self.macros_with(one).texts;
        let built_from = |file: &SourceFile| {
            let text = texts.iter().find(|(other, _)| other == file);
            text.map_or_else(|| file.text(db), |(_, text)| text)
        };
        let packages = visible_packages(db, one.package);
        let with_source = (packages.iter().flat_map(|root| root.files(db)))
            .filter(|file| artifact_source_path(db, **file) == piece.file)
            .filter(|file| baml_db::text_hash(built_from(file)) == piece.hash)
            .map(|file| Place::of(db, *file));
        let mounted = packages.iter().flat_map(|root| {
            (mounted_quote_files(db, *root).iter())
                .filter(|file| file.path == piece.file && file.text_hash == piece.hash)
                .map(|file| Place {
                    root: *root,
                    namespace: file.namespace.clone(),
                })
        });
        let mut places = with_source.chain(mounted);
        match (places.next(), places.next()) {
            (Some(place), None) => Ok(place),
            (None, _) => Err(format!("there is no file `{}`", piece.file)),
            (Some(a), Some(b)) => Err(format!(
                "{} and {} have the same file `{}`, so its quotes could be of either: change or \
                 rename one of the files",
                place::describe(db, one.package, a.root),
                place::describe(db, one.package, b.root),
                piece.file
            )),
        }
    }

    /// Runs `uses`, whose macros are all in `package`.
    fn run_macros_of(
        &mut self,
        db: &mut ProjectDatabase,
        package: SourceRoot,
        uses: &[&Use],
    ) -> Vec<Result<Vec<Output>, Failure>> {
        if self.host.is_stopped() {
            return uses.iter().map(|_| Err(None)).collect();
        }
        let names: BTreeSet<&str> = uses.iter().map(|one| one.call.path.as_str()).collect();
        let mut failures: HashMap<Call, String> = HashMap::new();
        let key = (package, uses[0].with_rust);
        let last = (self.programs.get(&key))
            .filter(|(calls, _)| uses.iter().all(|one| calls.contains(&one.call)));
        let (program, calls) = if let Some((calls, program)) = last {
            (Some(Rc::clone(program)), calls.clone())
        } else {
            loop {
                let mut calls: Vec<Call> = (uses.iter())
                    .flat_map(|one| std::iter::once(&one.call).chain(&one.later))
                    .filter(|call| !failures.contains_key(*call))
                    .cloned()
                    .collect();
                calls.sort();
                calls.dedup();
                if calls.is_empty() {
                    break (None, calls);
                }
                match self.build(db, uses[0], &calls) {
                    Ok(program) => {
                        let program = Rc::new(program);
                        let kept = (calls.clone(), Rc::clone(&program));
                        self.programs.insert(key, kept);
                        break (Some(program), calls);
                    }
                    // The rest can be built without them.
                    Err(BuildError::Calls(errors)) => {
                        for (index, error) in errors {
                            failures.insert(calls[index].clone(), error);
                        }
                    }
                    // The program of each macro alone can still be built.
                    Err(BuildError::Host(_)) if names.len() > 1 => {
                        let mut results = BTreeMap::new();
                        for name in &names {
                            let own: Vec<&Use> = (uses.iter().copied())
                                .filter(|one| one.call.path == *name)
                                .collect();
                            results
                                .insert(*name, self.run_macros_of(db, package, &own).into_iter());
                        }
                        return (uses.iter())
                            .map(|one| {
                                results
                                    .get_mut(one.call.path.as_str())
                                    .and_then(Iterator::next)
                            })
                            .map(|result| result.unwrap_or(Err(None)))
                            .collect();
                    }
                    Err(BuildError::Host(message)) => {
                        let mut message = Some(message);
                        return uses.iter().map(|_| Err(message.take())).collect();
                    }
                    Err(BuildError::Other(message)) => {
                        self.broken.insert(package);
                        let mut message = Some(message);
                        return uses.iter().map(|_| Err(message.take())).collect();
                    }
                }
            }
        };
        let requests: Vec<Request<'_>> = uses
            .iter()
            .filter_map(|one| {
                Some(Request {
                    call: calls.binary_search(&one.call).ok()?,
                    item: &one.item,
                })
            })
            .collect();
        let mut answers = program
            .map(|program| {
                // A path in a macro starts at the package that uses it, wherever the
                // command or the editor was started.
                let folder = db.root_directory(uses[0].file.source_root(db));
                self.answers(&program, folder, &requests)
            })
            .unwrap_or_default()
            .into_iter();
        uses.iter()
            .map(|one| match failures.get(&one.call) {
                Some(error) => Err(Some(error.clone())),
                None => (answers.next())
                    .unwrap_or_else(|| unreachable!("each has an answer"))
                    .map_err(Some),
            })
            .collect()
    }

    /// The answer of `program` to each of `requests`.
    fn answers(
        &mut self,
        program: &H::Program,
        folder: &Path,
        requests: &[Request<'_>],
    ) -> Vec<Answer> {
        let mut all = Vec::new();
        while all.len() < requests.len() {
            let rest = &requests[all.len()..];
            let input = serde_json::to_string(rest)
                .unwrap_or_else(|_| unreachable!("it has only text and numbers"));
            let error = match self.host.run(program, folder, &input) {
                Ok(Answers::Each(answers)) if answers.len() == rest.len() => {
                    all.extend(answers);
                    break;
                }
                // Those after it have not run yet.
                Ok(Answers::Stopped { answers, error }) if answers.len() < rest.len() => {
                    all.extend(answers);
                    all.push(Err(error));
                    continue;
                }
                Ok(Answers::Each(_) | Answers::Stopped { .. }) => {
                    "its answer is broken".to_string()
                }
                Ok(Answers::All { error }) | Err(error) => error,
            };
            all.resize_with(requests.len(), || Err(error.clone()));
        }
        all
    }

    /// The program for `calls` of macros of `package`.
    fn build(
        &mut self,
        db: &mut ProjectDatabase,
        one: &Use,
        calls: &[Call],
    ) -> Result<H::Program, BuildError> {
        let user = one.file.source_root(db);
        let mut texts = Cow::Borrowed(&self.macros_with(one).texts);
        if is_served_from_interface(db, one.package) {
            // It has no files, so the package that uses it gets the entry point.
            let files = user.files(db).iter();
            texts = Cow::Owned(files.map(|file| (*file, String::new())).collect());
        }
        let files: Vec<SourceFile> = texts.iter().map(|(file, _)| *file).collect();
        for (file, text) in &*texts {
            set_text(db, *file, text);
        }
        let result = self.build_from(db, one.package, user, calls);
        for file in files {
            set_text(db, file, self.texts[&file].text());
        }
        result
    }

    /// Compiles a program from the texts that `package` has now, for its use in `user`.
    fn build_from(
        &mut self,
        db: &mut ProjectDatabase,
        package: SourceRoot,
        user: SourceRoot,
        calls: &[Call],
    ) -> Result<H::Program, BuildError> {
        let other = |error: &dyn std::fmt::Display| BuildError::Other(error.to_string());
        let Some(entry) = self.host.entry(db, package) else {
            let (driver, name) = if is_served_from_interface(db, package) {
                let edges = edge_table(db, user);
                let edge = edges.iter().find(|(_, root)| *root == package);
                let (name, _) = edge.unwrap_or_else(|| unreachable!("`user` names it"));
                (user, name.clone())
            } else {
                (package, Name::new("root"))
            };
            let (text, ranges) = run::entry_point(name.as_str(), calls);
            let mut path = db.root_directory(driver).join("_macros.baml");
            while db.get_file(&path).is_some() {
                path.set_extension("_.baml");
            }
            let file = db
                .add_or_update_file_in(driver, &path, &text)
                .map_err(|error| other(&error))?;
            let result = self.compile(db, package, driver, file, &ranges);
            db.remove_file(&path);
            return result;
        };
        let (mut text, ranges) = run::entry_point(PACKAGE, calls);
        text.push_str(&entry.code);
        let path = entry.folder.join("main.baml");
        let root = db
            .add_source_root(SourceRootSpec {
                dependencies: vec![Dependency {
                    name: Name::new(PACKAGE),
                    root: package,
                }],
                ..SourceRootSpec::new(entry.folder, SourceRootKind::Workspace)
            })
            .map_err(|error| other(&error))?;
        let result = db
            .add_or_update_file_in(root, &path, &text)
            .map_err(|error| other(&error))
            .and_then(|file| self.compile(db, package, root, file, &ranges));
        db.remove_source_root(root);
        result
    }

    /// Compiles the program for the macros of `package` with its entry point in
    /// `driver`, where the calls are at `ranges` of `driver_file`.
    fn compile(
        &mut self,
        db: &ProjectDatabase,
        package: SourceRoot,
        driver: SourceRoot,
        driver_file: SourceFile,
        ranges: &[Range<usize>],
    ) -> Result<H::Program, BuildError> {
        let world: Vec<SourceFile> = (world_files(db, driver).iter().copied())
            .filter(|file| file.source_root(db).kind(db) != SourceRootKind::Stdlib)
            .collect();
        let key = key_of(db, &world);
        if let Some(program) = self.host.kept(&key) {
            return Ok(program);
        }

        let diagnostics =
            collect_compiler2_diagnostics_narrowed(db, &|file| world.contains(&file), vec![]);
        let checked = CheckedWorld::check(&diagnostics.merged, driver).map_err(|refused| {
            let mut messages: BTreeMap<usize, Vec<String>> = BTreeMap::new();
            for error in refused.errors() {
                let message = error.message_with_primary_label().into_owned();
                let Some(span) = error.primary_span() else {
                    return BuildError::Other(message);
                };
                let is_in = |file: &&SourceFile| file.file_id(db) == span.file_id;
                let at = usize::from(span.range.start());
                match world.iter().find(is_in) {
                    Some(file) if *file == driver_file => {
                        match ranges.iter().position(|range| range.contains(&at)) {
                            Some(call) => messages
                                .entry(call)
                                .or_default()
                                .push(message_at_use(error.id, message)),
                            None => return BuildError::Other(message),
                        }
                    }
                    Some(file) => {
                        let root = file.source_root(db);
                        let owner = (root.self_name(db).filter(|_| root != package)).map_or_else(
                            || "its package".to_string(),
                            |name| format!("the package `{name}`"),
                        );
                        let path = file.path(db);
                        let line = file.text(db)[..at].matches('\n').count() + 1;
                        return BuildError::Other(format!(
                            "{owner} has an error in `{path}`, line {line}: {message}"
                        ));
                    }
                    None => return BuildError::Other(message),
                }
            }
            BuildError::Calls(
                (messages.into_iter())
                    .map(|(call, messages)| (call, messages.join("; ")))
                    .collect(),
            )
        })?;

        (self.host)
            .build(db, driver, &checked, &key)
            .map_err(BuildError::Host)
    }
}

/// A name for the program that `files` make with the packages that are mounted. Two
/// databases can mount other packages at the same places, so a host that keeps a
/// program for longer has to tell those apart.
fn key_of(db: &ProjectDatabase, files: &[SourceFile]) -> String {
    let mut hash = Sha256::new();
    let mut add = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    add(env!("CARGO_PKG_VERSION").as_bytes());
    for file in files {
        let root = file.source_root(db);
        add(db.root_directory(root).as_os_str().as_encoded_bytes());
        // `__PACKAGE_NAME__` is this.
        add(root
            .self_name(db)
            .as_ref()
            .map_or("", |name| name.as_str())
            .as_bytes());
        for edge in root.dependencies(db) {
            add(edge.name.as_str().as_bytes());
            add(db.root_directory(edge.root).as_os_str().as_encoded_bytes());
        }
        add(file.path(db).to_string().as_bytes());
        add(file.text(db).as_bytes());
    }
    hex::encode(hash.finalize())
}

/// The error `message` in a call that [`run::entry_point`] wrote, for the user, who
/// did not write the first argument.
fn message_at_use(id: DiagnosticId, message: String) -> String {
    let counts: Option<(usize, usize)> = (message.strip_prefix("expected "))
        .and_then(|rest| rest.split_once(" argument(s), got "))
        .and_then(|(expected, got)| Some((expected.parse().ok()?, got.parse().ok()?)));
    match counts {
        Some((expected, got)) if id == DiagnosticId::ArgumentCountMismatch => {
            format!(
                "expected {} argument(s), got {}",
                expected.saturating_sub(1),
                got.saturating_sub(1)
            )
        }
        _ => message,
    }
}

/// Reports the syntax errors of the `#[...]` at `range`, which nothing else does once
/// it is taken away. Returns whether there are any.
fn fail_syntax(text: &mut FileText, errors: &[ParseError], range: TextRange) -> bool {
    let end = usize::from(range.end());
    // Without its `]`, the error is at what comes next.
    let end = if text.text()[..end].ends_with(']') {
        end
    } else {
        text.text().len() - text.text()[end..].trim_start().len() + 1
    };
    let mut is_broken = false;
    for error in errors {
        let at = error.range();
        if at.start() >= range.start() && usize::from(at.start()) < end {
            text.fail(range, format!("this macro has a syntax error: {error}"));
            is_broken = true;
        }
    }
    is_broken
}

fn set_text(db: &mut ProjectDatabase, file: SourceFile, text: &str) {
    if file.text(db) != text {
        file.set_text(db).to(text.to_string());
    }
}

/// Adds `next`, as one with the last where they are of the same place. A macro that
/// looked into code returns it in many pieces.
fn push(fragments: &mut Vec<Fragment>, next: Fragment) {
    match (fragments.last_mut(), next) {
        (Some(Fragment::Same(last)), Fragment::Same(next)) if last.end() == next.start() => {
            *last = TextRange::new(last.start(), next.end());
        }
        (
            Some(Fragment::Made { text, quoted, .. }),
            Fragment::Made {
                text: more,
                quoted: other,
                ..
            },
        ) if *quoted == other => text.push_str(&more),
        (_, next) => fragments.push(next),
    }
}
