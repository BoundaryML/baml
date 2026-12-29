//! Runs the macros of a BAML program (BEP-10010).
//!
//! A `macro function` takes a declaration and returns the declarations that
//! stand in its place. [`expand`] does that for every `#[...]` of the packages in
//! a database, before anything is compiled: afterwards their files have the text
//! that the macros made, and no phase of the compiler knows about macros.
//! [`baml_db::Expansion`] leads from that text back to what the user wrote.
//!
//! Macros are BAML code that runs while a program is compiled. They are compiled
//! to an executable, which gets the declarations as JSON and returns the text of
//! the new ones. See `slice` for what is in it, and `hygiene` for what the
//! names in the new text mean.

mod comptime;
mod hygiene;
mod read;
mod run;
mod slice;
mod text;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use baml_db::{
    Name, ProjectDatabase, Setter as _, SourceFile, SourceRoot, SourceRootKind,
    baml_compiler_diagnostics::Severity,
    baml_compiler2_hir::{file_package::file_package, package::world_files},
};
use baml_syntax::{
    nodes::{FileTree, MacroAttribute},
    tree::{AnyNodeId, Id},
};
use sha2::{Digest as _, Sha256};
use text_size::TextRange;

pub use crate::run::{BuildError, Builder, Built, Entry};
use crate::{
    read::{Reader, Target},
    run::{Answer, Call, Output, Request},
    slice::{ItemPath, Macros},
    text::{FileText, Fragment, Quoted},
};

/// How often the result of a macro can have another macro on it.
const DEPTH_LIMIT: usize = 64;

/// Runs every macro of the program. What goes wrong is in the diagnostics of the
/// files.
pub fn expand(db: &mut ProjectDatabase, builder: &dyn Builder) {
    let uses_macros = |file: &SourceFile| {
        let text = file.text(db);
        text.contains("#[") || text.contains("macro")
    };
    let packages: Vec<SourceRoot> = in_dependency_order(db);
    let uses_macros = packages
        .iter()
        .any(|root| root.files(db).iter().any(uses_macros));
    if !uses_macros && !comptime::is_used(db, &packages) {
        return;
    }
    let mut expander = Expander {
        builder,
        macros: HashMap::new(),
        texts: HashMap::new(),
        broken: HashSet::new(),
        used: BTreeSet::new(),
        runs: 0,
    };
    for root in &packages {
        for file in root.files(db).clone() {
            let text = FileText::new(file, file.text(db).clone());
            expander.texts.insert(file, text);
        }
    }
    if uses_macros {
        for root in &packages {
            let macros = slice::macros_of(db, *root);
            for (file, range, message) in &macros.errors {
                expander.text(*file).fail(*range, message.clone());
            }
            if !macros.errors.is_empty() {
                expander.broken.insert(*root);
            }
            expander.macros.insert(*root, macros);
            expander.expand_package(db, *root);
        }
        expander.remove_macros(db);
        let files: Vec<SourceFile> = expander.texts.keys().copied().collect();
        expander.write(db, &files);
    }
    // A macro can make `comptime` code.
    if comptime::is_used(db, &packages) {
        comptime::expand(db, builder, &mut expander.texts, &packages, expander.runs);
    }
    expander.finish(db);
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

struct Expander<'a> {
    builder: &'a dyn Builder,
    macros: HashMap<SourceRoot, Macros>,
    texts: HashMap<SourceFile, FileText>,
    /// The packages whose macros cannot run. Why is reported once.
    broken: HashSet<SourceRoot>,
    /// The packages whose macros did run.
    used: BTreeSet<SourceRoot>,
    /// How many `#[...]` have been run.
    runs: usize,
}

/// One `#[...]` to run.
struct Use {
    file: SourceFile,
    /// The declaration with its `#[...]`.
    target: TextRange,
    is_method: bool,
    attribute: TextRange,
    /// The name of the macro as it is written.
    name: String,
    package: SourceRoot,
    call: Call,
    /// The declaration as JSON.
    item: String,
}

impl Expander<'_> {
    fn text(&mut self, file: SourceFile) -> &mut FileText {
        self.texts
            .get_mut(&file)
            .unwrap_or_else(|| unreachable!("every file of the package was added"))
    }

    fn expand_package(&mut self, db: &mut ProjectDatabase, root: SourceRoot) {
        let files = root.files(db).clone();
        // A file with a syntax error has only that to report.
        let files: Vec<SourceFile> = files
            .into_iter()
            .filter(|file| {
                let has_error = !baml_parser::typed_parse_errors(db, *file).is_empty();
                if has_error {
                    self.blank_attributes(*file, None);
                }
                !has_error
            })
            .collect();
        for depth in 0.. {
            let mut uses = Vec::new();
            for file in &files {
                if self.text(*file).text().contains("#[") {
                    if depth == DEPTH_LIMIT {
                        let message = format!(
                            "macros made more macros {DEPTH_LIMIT} times without coming to an end"
                        );
                        self.blank_attributes(*file, Some(&message));
                    } else {
                        uses.extend(self.uses_in(db, *file));
                    }
                }
            }
            if uses.is_empty() {
                // What is left is not on a declaration.
                for file in &files {
                    self.blank_attributes(*file, Some("a macro cannot go here"));
                }
                self.write(db, &files);
                return;
            }
            self.write(db, &files);
            self.run(db, &uses, &files);
        }
    }

    /// Puts the texts of `files` in the database.
    fn write(&self, db: &mut ProjectDatabase, files: &[SourceFile]) {
        for file in files {
            set_text(db, *file, self.texts[file].text());
        }
    }

    /// Takes away every `#[...]` that is left in `file`, with `message` for each.
    fn blank_attributes(&mut self, file: SourceFile, message: Option<&str>) {
        let text = self.text(file);
        let tree = baml_parser::parse(text.text()).tree;
        let reader = Reader::new(&tree);
        let mut ranges: Vec<TextRange> = tree
            .arenas()
            .ids::<MacroAttribute>()
            .map(|id| reader.range(AnyNodeId::of(id)))
            .collect();
        ranges.sort_by_key(|range| range.start());
        ranges.dedup();
        for range in &ranges {
            if let Some(message) = message {
                text.fail(*range, message);
            }
        }
        text.edit(
            ranges
                .into_iter()
                .map(|range| (range, vec![Fragment::Blank(range)]))
                .collect(),
        );
    }

    /// The macros of `file` to run next: the first of each declaration that is
    /// not in another one with a macro.
    fn uses_in(&mut self, db: &ProjectDatabase, file: SourceFile) -> Vec<Use> {
        let tree = baml_parser::parse(self.text(file).text()).tree;
        let reader = Reader::new(&tree);
        let targets = reader.annotated();
        let mut uses = Vec::new();
        let mut blanks = Vec::new();
        for target in targets {
            let attribute = reader.macros_of(target)[0];
            match self.read_use(db, file, &tree, target, attribute) {
                Ok(one) => uses.push(one),
                Err(message) => {
                    let range = reader.range(AnyNodeId::of(attribute));
                    if let Some(message) = message {
                        self.text(file).fail(range, message);
                    }
                    blanks.push((range, vec![Fragment::Blank(range)]));
                }
            }
        }
        // Blanks move nothing, so the ranges of `uses` still hold.
        self.text(file).edit(blanks);
        uses
    }

    fn read_use(
        &self,
        db: &ProjectDatabase,
        file: SourceFile,
        tree: &FileTree,
        target: Target,
        attribute: Id<MacroAttribute>,
    ) -> Result<Use, Option<String>> {
        let reader = Reader::new(tree);
        let node = tree.get(attribute);
        let syntax_error = || "this macro has a syntax error".to_string();
        let path_range = reader.range(AnyNodeId::of(node.path.map_err(|_| syntax_error())?));
        let name = reader.text(path_range).to_string();
        let segments: Vec<Name> = name.split('.').map(|part| Name::new(part.trim())).collect();
        let (package, path) = self.find_macro(db, file, &segments)?;
        let def = &self.macros[&package].by_path[&path];
        let kind = Reader::kind(target)?;
        if !def.takes.iter().any(|takes| takes == kind) {
            let takes: Vec<String> = def
                .takes
                .iter()
                .map(|kind| format!("`baml.ast.{kind}`"))
                .collect();
            let message = format!(
                "`{name}` takes {}, and this is `baml.ast.{kind}`",
                takes.join(" or ")
            );
            return Err(Some(message));
        }
        if self.broken.contains(&package) {
            return Err(None);
        }
        let args = match node.args {
            None => String::new(),
            Some(args) if slice::are_constants(tree, args) => {
                let range = reader.range(AnyNodeId::of(args));
                let inner = &reader.text(range)[1..];
                let inner = inner.strip_suffix(')').ok_or_else(syntax_error)?;
                inner.trim().to_string()
            }
            Some(_) => {
                let message = format!(
                    "the arguments of `{name}` must be constants: strings, numbers, booleans, \
                     null, or lists and maps of them"
                );
                return Err(Some(message));
            }
        };
        let (namespace, item) = path;
        let path = namespace
            .iter()
            .chain([&item])
            .map(Name::as_str)
            .collect::<Vec<_>>()
            .join(".");
        Ok(Use {
            file,
            target: reader.target_range(target),
            is_method: !matches!(target, Target::Item(_)),
            attribute: reader.range(AnyNodeId::of(attribute)),
            name,
            package,
            call: Call { path, kind, args },
            item: reader.json(target, attribute)?.to_string(),
        })
    }

    /// The macro that `segments` names in `file`: `logged` in its namespace,
    /// `root.debug.logged`, or `tools.logged` in a dependency. The error is a
    /// message, or `None` when what is wrong is reported at the macro.
    fn find_macro(
        &self,
        db: &ProjectDatabase,
        file: SourceFile,
        segments: &[Name],
    ) -> Result<(SourceRoot, ItemPath), Option<String>> {
        let here = file_package(db, file);
        let spelling = || {
            segments
                .iter()
                .map(Name::as_str)
                .collect::<Vec<_>>()
                .join(".")
        };
        let (package, path) = match segments {
            [name] => (here.root, (here.namespace_path, name.clone())),
            [first, namespace @ .., name] => {
                let package = baml_db::baml_compiler2_hir::package::path_package(
                    db, here.root, first,
                )
                .ok_or_else(|| {
                    Some(format!(
                        "there is no package `{first}` here. A macro in another namespace of \
                             this package is `root.{}`",
                        spelling()
                    ))
                })?;
                (package, (namespace.to_vec(), name.clone()))
            }
            [] => unreachable!("a path has a name"),
        };
        let found = self
            .macros
            .get(&package)
            .is_some_and(|macros| macros.by_path.contains_key(&path));
        if found {
            return Ok((package, path));
        }
        let items = baml_db::baml_compiler2_hir::package::package_items(db, package);
        let is_function = items.lookup_value(&path.0, &path.1).is_some();
        if self.broken.contains(&package) && is_function {
            return Err(None);
        }
        Err(Some(if is_function {
            format!(
                "`{}` is not a macro: declare it as `macro function`",
                spelling()
            )
        } else {
            format!("there is no macro `{}`", spelling())
        }))
    }

    /// Runs `uses`, which are in `files`, and puts the results in their place.
    fn run(&mut self, db: &mut ProjectDatabase, uses: &[Use], files: &[SourceFile]) {
        let mut results: Vec<Option<Result<Answer, Option<String>>>> =
            uses.iter().map(|_| None).collect();
        let packages: BTreeSet<SourceRoot> = uses.iter().map(|one| one.package).collect();
        for package in packages {
            let indexes: Vec<usize> = (0..uses.len())
                .filter(|index| uses[*index].package == package)
                .collect();
            let own: Vec<&Use> = indexes.iter().map(|index| &uses[*index]).collect();
            for (index, result) in indexes.iter().zip(self.run_macros_of(db, package, &own)) {
                results[*index] = Some(result);
            }
        }

        let mut edits: HashMap<SourceFile, Vec<(TextRange, Vec<Fragment>)>> = HashMap::new();
        for (one, result) in uses.iter().zip(results) {
            let result = result.unwrap_or_else(|| unreachable!("the package of each was run"));
            let result = result.and_then(|answer| match answer {
                Answer {
                    output: Some(output),
                    ..
                } => self.fragments(db, one, output).map_err(Some),
                Answer { error, .. } => Err(error),
            });
            let edit = match result {
                Ok(fragments) => (one.target, fragments),
                Err(message) => {
                    if let Some(message) = message {
                        let message = format!("`{}` failed: {message}", one.name);
                        self.text(one.file).fail(one.attribute, message);
                    }
                    (one.attribute, vec![Fragment::Blank(one.attribute)])
                }
            };
            edits.entry(one.file).or_default().push(edit);
        }
        for (file, mut edits) in edits {
            edits.sort_by_key(|(range, _)| range.start());
            let text = self.text(file);
            text.edit(edits);
            if text.has_quoted() {
                hygiene::mark_variables(text);
            }
        }
        self.write(db, files);
        for file in files {
            if self.texts[file].has_quoted() {
                let text = self.text(*file);
                hygiene::resolve_names(db, text);
                text.forget_quotes();
            }
        }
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
        let by = self.texts[&one.file].written_range(one.attribute);
        let made = |text: String, quoted| Fragment::Made { text, by, quoted };
        let mut fragments = Vec::new();
        for item in output {
            let allowed = if one.is_method {
                item.kind == one.call.kind
            } else {
                item.kind != "AssocType"
            };
            if !allowed {
                return Err(if one.is_method {
                    format!(
                        "it returned `baml.ast.{}`. In a class it can only return `baml.ast.{}`",
                        item.kind, one.call.kind
                    )
                } else {
                    format!("it returned `baml.ast.{}` outside an interface", item.kind)
                });
            }
            for piece in item.pieces {
                if piece.text.is_empty() {
                    continue;
                }
                let text = self.texts[&one.file].text();
                let same = u32::try_from(piece.at)
                    .ok()
                    .filter(|_| !piece.quoted)
                    .and_then(|at| {
                        let length = u32::try_from(piece.text.len()).ok()?;
                        let range = TextRange::at(at.into(), length.into());
                        (text.get(std::ops::Range::<usize>::from(range)) == Some(&piece.text))
                            .then_some(range)
                    });
                fragments.push(match same {
                    Some(range) => Fragment::Same(range),
                    None if piece.quoted => {
                        let file = self.file_of_quote(db, one.package, &piece)?;
                        made(piece.text, Some(Quoted { run, file }))
                    }
                    None => made(piece.text, None),
                });
            }
            fragments.push(made("\n".to_string(), None));
        }
        Ok(fragments)
    }

    /// The file that has the `quote` that `piece` is of.
    fn file_of_quote(
        &self,
        db: &ProjectDatabase,
        package: SourceRoot,
        piece: &run::Piece,
    ) -> Result<SourceFile, String> {
        // The program was built with these texts.
        let built_from = |file: &SourceFile| {
            self.macros[&package]
                .texts
                .iter()
                .find(|(other, _)| other == file)
                .map_or_else(|| file.text(db), |(_, text)| text)
        };
        let built_from = |file: &SourceFile| {
            let text = built_from(file);
            comptime::without_comptime(text).unwrap_or_else(|| text.clone())
        };
        let mut files = hygiene::quote_files(db, package, &piece.file)
            .filter(|file| baml_db::text_hash(&built_from(file)) == piece.hash);
        match (files.next(), files.next()) {
            (Some(file), None) => Ok(file),
            (None, _) => Err(format!("there is no file `{}`", piece.file)),
            (Some(_), Some(_)) => Err(format!(
                "two packages have the same file `{}`: change or rename one of them",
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
    ) -> Vec<Result<Answer, Option<String>>> {
        let mut calls: Vec<Call> = Vec::new();
        for one in uses {
            if !calls.contains(&one.call) {
                calls.push(one.call.clone());
            }
        }
        calls.sort_by(|a, b| (&a.path, a.kind, &a.args).cmp(&(&b.path, b.kind, &b.args)));
        let built = self.build(db, package, &calls);
        let index_of = |one: &Use| {
            calls
                .iter()
                .position(|call| *call == one.call)
                .unwrap_or_else(|| unreachable!("the call was added"))
        };
        let program = match built {
            Ok(program) => program,
            Err(errors) => {
                // A call with an error of its own is left out next time.
                let own = |one: &Use| errors.calls.get(&index_of(one)).cloned();
                if errors.calls.is_empty() {
                    self.broken.insert(package);
                    return uses
                        .iter()
                        .enumerate()
                        .map(|(index, _)| Err((index == 0).then(|| errors.all.clone())))
                        .collect();
                }
                let rest: Vec<&Use> = uses
                    .iter()
                    .copied()
                    .filter(|one| own(one).is_none())
                    .collect();
                let mut rest = if rest.is_empty() {
                    vec![]
                } else {
                    self.run_macros_of(db, package, &rest)
                }
                .into_iter();
                return uses
                    .iter()
                    .map(|one| match own(one) {
                        Some(error) => Err(Some(error)),
                        None => rest
                            .next()
                            .unwrap_or_else(|| unreachable!("each has a result")),
                    })
                    .collect();
            }
        };
        self.used.insert(package);
        let request = |one: &&Use| Request {
            call: index_of(one),
            item: one.item.clone(),
        };
        let requests: Vec<Request> = uses.iter().map(request).collect();
        // A path in a macro starts at the package that uses it, wherever the
        // command or the editor was started.
        let folder = db
            .root_directory(uses[0].file.source_root(db))
            .to_path_buf();
        let run = |requests: &[Request]| run::run(program.path(), &folder, requests);
        let results: Vec<Result<Answer, String>> = match run(&requests) {
            Ok(answers) if answers.len() == uses.len() => answers.into_iter().map(Ok).collect(),
            Ok(_) => uses
                .iter()
                .map(|_| Err("its answer is broken".to_string()))
                .collect(),
            Err(error) if uses.len() == 1 => vec![Err(error)],
            // Which one stopped the program is found by running each alone.
            Err(_) => uses
                .iter()
                .map(|one| {
                    run(&[request(one)]).and_then(|answers| {
                        answers
                            .into_iter()
                            .next()
                            .ok_or_else(|| "its answer is broken".to_string())
                    })
                })
                .collect(),
        };
        results
            .into_iter()
            .map(|result| result.map_err(Some))
            .collect()
    }

    /// The executable for `calls` of macros of `package`.
    fn build(
        &self,
        db: &mut ProjectDatabase,
        package: SourceRoot,
        calls: &[Call],
    ) -> Result<Program, BuildErrors> {
        // The `comptime` code of the package and of what it depends on runs later.
        let own = &self.macros[&package].texts;
        let mut texts: Vec<(SourceFile, String)> = Vec::new();
        for (file, text) in own {
            let new = comptime::without_comptime(text);
            texts.push((*file, new.unwrap_or_else(|| text.clone())));
        }
        for file in written_world(db, package) {
            if !own.iter().any(|(other, _)| *other == file)
                && let Some(text) = comptime::without_comptime(file.text(db))
            {
                texts.push((file, text));
            }
        }
        let restore: Vec<_> = texts
            .iter()
            .map(|(file, _)| (*file, file.text(db).clone(), file.expansion(db).clone()))
            .collect();
        for (file, text) in &texts {
            set_text(db, *file, text);
            if file.expansion(db).is_some() {
                file.set_expansion(db).to(None);
            }
        }
        // A name that no file of the user has.
        let driver_path = (0..=u32::MAX)
            .map(|number| format!("__baml_macro_driver_{number}.baml"))
            .map(|name| db.root_directory(package).join(name))
            .find(|path| db.get_file(path).is_none())
            .unwrap_or_else(|| unreachable!("there are more numbers than files"));
        let result = self.build_from(db, package, &driver_path, calls);
        db.remove_file(&driver_path);
        for (file, text, expansion) in restore {
            set_text(db, file, &text);
            if expansion.is_some() {
                file.set_expansion(db).to(expansion);
            }
        }
        result
    }

    fn build_from(
        &self,
        db: &mut ProjectDatabase,
        package: SourceRoot,
        driver_path: &Path,
        calls: &[Call],
    ) -> Result<Program, BuildErrors> {
        let (driver, call_ranges) = run::driver(calls);
        let driver_file = db
            .add_or_update_file_in(package, driver_path, &driver)
            .map_err(|error| BuildErrors::all(error.to_string()))?;
        let world = written_world(db, package);
        // A program that is there was made from files without errors.
        if let (_, Some(program)) = kept_program(db, self.builder, &world) {
            return Ok(program);
        }

        let mut errors = BuildErrors::default();
        for file in &world {
            for diagnostic in db.check_file(*file) {
                if diagnostic.severity != Severity::Error {
                    continue;
                }
                let message = diagnostic.message_with_primary_label().into_owned();
                if *file == driver_file {
                    let call = diagnostic.primary_span().and_then(|span| {
                        let at = usize::from(span.range.start());
                        call_ranges.iter().position(|range| range.contains(&at))
                    });
                    if let Some(call) = call {
                        errors.calls.entry(call).or_insert(message);
                    } else if errors.all.is_empty() {
                        errors.all = message;
                    }
                } else if errors.all.is_empty() {
                    let path = file.path(db);
                    errors.all = format!("its package has an error in `{path}`: {message}");
                }
            }
        }
        if !errors.all.is_empty() {
            errors.calls.clear();
            return Err(errors);
        }
        if !errors.calls.is_empty() {
            return Err(errors);
        }

        make_program(db, self.builder, package, &run::entry(calls)).map_err(|error| match error {
            BuildError::Calls(calls) => BuildErrors {
                all: String::new(),
                calls: calls.into_iter().collect(),
            },
            BuildError::Other(message) => BuildErrors::all(message),
        })
    }

    /// Takes the macros that did run out of their packages: they are no part of
    /// the program. Those that did not stay, so that they are checked.
    fn remove_macros(&mut self, db: &ProjectDatabase) {
        for package in self.used.clone() {
            if self.broken.contains(&package) {
                continue;
            }
            for file in package.files(db) {
                let text = self.text(*file);
                if !text.text().contains("macro") {
                    continue;
                }
                let tree = baml_parser::parse(text.text()).tree;
                let edits = slice::macro_functions(&tree)
                    .into_iter()
                    .map(|range| (range, vec![Fragment::Blank(range)]))
                    .collect();
                text.edit(edits);
            }
        }
    }

    fn finish(self, db: &mut ProjectDatabase) {
        for (file, text) in self.texts {
            set_text(db, file, text.text());
            if text.is_changed() {
                file.set_expansion(db).to(Some(Arc::new(text.expansion())));
            }
        }
    }
}

/// The files that a program of `package` is made of, without those that every
/// program has.
fn written_world(db: &ProjectDatabase, package: SourceRoot) -> Vec<SourceFile> {
    world_files(db, package)
        .iter()
        .copied()
        .filter(|file| file.source_root(db).kind(db) != SourceRootKind::Stdlib)
        .collect()
}

/// Where the program that the files of `world` make is kept, and the program if
/// it is there.
fn kept_program(
    db: &ProjectDatabase,
    builder: &dyn Builder,
    world: &[SourceFile],
) -> (Option<PathBuf>, Option<Program>) {
    let Some(folder) = builder.cache() else {
        return (None, None);
    };
    let name = cache_key(db, world);
    let path = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let program = path.is_file().then(|| {
        // Programs that nothing has used for long are removed. That this one
        // is used matters only for that, so a failure does not. The file is
        // not opened to write, since Linux does not run a file that is.
        let _ = std::fs::File::open(&path)
            .and_then(|file| file.set_modified(std::time::SystemTime::now()));
        Program::Kept(path.clone())
    });
    (Some(path), program)
}

/// The executable for `entry`. The files of `package` have no errors.
fn make_program(
    db: &ProjectDatabase,
    builder: &dyn Builder,
    package: SourceRoot,
    entry: &Entry,
) -> Result<Program, BuildError> {
    let (cache, program) = kept_program(db, builder, &written_world(db, package));
    if let Some(program) = program {
        return Ok(program);
    }
    let folder = ScratchFolder::new(cache.as_ref().and_then(|path| path.parent()))
        .map_err(|error| BuildError::Other(format!("cannot make a folder: {error}")))?;
    let output = folder
        .path
        .join(format!("macros{}", std::env::consts::EXE_SUFFIX));
    let built = builder.build(db, package, entry, &output)?;
    // The move is one step, so no other process sees half a program.
    if built == Built::FromBaml
        && let Some(path) = cache
        && std::fs::rename(&output, &path).is_ok()
    {
        if let Some(folder) = path.parent() {
            remove_unused(folder);
        }
        return Ok(Program::Kept(path));
    }
    Ok(Program::Scratch {
        path: output,
        _folder: folder,
    })
}

#[derive(Debug, Default)]
struct BuildErrors {
    /// What stops every call. Empty when only some calls have an error.
    all: String,
    /// What is wrong with each call, by its index.
    calls: HashMap<usize, String>,
}

impl BuildErrors {
    fn all(message: String) -> Self {
        Self {
            all: message,
            calls: HashMap::new(),
        }
    }
}

enum Program {
    Kept(PathBuf),
    Scratch {
        path: PathBuf,
        _folder: ScratchFolder,
    },
}

impl Program {
    fn path(&self) -> &Path {
        match self {
            Self::Kept(path) | Self::Scratch { path, .. } => path,
        }
    }
}

/// A folder that is deleted with this value.
struct ScratchFolder {
    path: PathBuf,
}

impl ScratchFolder {
    fn new(parent: Option<&Path>) -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let parent = parent.map_or_else(std::env::temp_dir, Path::to_path_buf);
        std::fs::create_dir_all(&parent)?;
        loop {
            let next = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!("baml-macros-{}-{next}", std::process::id()));
            // Never a folder that is there already: it could be someone else's.
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for ScratchFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Removes what no command has used for two weeks from the cache at `folder`.
/// A file that cannot be removed stays.
fn remove_unused(folder: &Path) {
    const KEPT: Duration = Duration::from_hours(14 * 24);
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let is_old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > KEPT));
        if is_old {
            let path = entry.path();
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
        }
    }
}

/// A name for the program that `files` make with this compiler.
fn cache_key(db: &ProjectDatabase, files: &[SourceFile]) -> String {
    let mut hash = Sha256::new();
    let mut add = |bytes: &[u8]| {
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    };
    add(env!("CARGO_PKG_VERSION").as_bytes());
    // A compiler that was built again can make another program.
    if let Ok(path) = std::env::current_exe() {
        add(path.as_os_str().as_encoded_bytes());
        if let Ok(meta) = path.metadata() {
            add(&meta.len().to_le_bytes());
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .unwrap_or_default();
            add(&modified.as_nanos().to_le_bytes());
        }
    }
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

fn set_text(db: &mut ProjectDatabase, file: SourceFile, text: &str) {
    if file.text(db) != text {
        file.set_text(db).to(text.to_string());
    }
}
