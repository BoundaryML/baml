//! What the names in quoted code mean.
//!
//! A variable that a quote declares is only seen by the quotes of the same run of
//! a macro, and quoted code sees no variable of the code around it. This is how
//! Rust treats the variables of a macro. A function or a type that a quote names is
//! looked up where the quote is written, which Rust has `$crate` for.
//!
//! The rest of the compiler knows none of this: names are changed until the
//! ordinary rules give the same meaning.

use std::collections::HashSet;

use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot,
    baml_compiler2_hir::{
        file_package::file_package,
        namespace::namespace_declares,
        package::path_package,
        resolve::{ResolvedName, resolve_name_at},
    },
    marked_variable,
};
use baml_syntax::{
    nodes::{self as syntax, AnyId, AnyStmt, FileTree},
    tree::{AnyNodeId, Id},
};
use text_size::TextRange;

use crate::{
    read::{Reader, nodes_under},
    slice::path_of,
    text::{FileText, Fragment, Quoted},
};

/// A name in the text of a file.
struct Use {
    range: TextRange,
    path: Vec<Name>,
    /// Whether it is also the name of a field: `Order { total }`.
    shorthand: bool,
    quoted: Quoted,
}

/// The variables that quoted code declares, first.
pub(crate) fn mark_variables(text: &mut FileText) {
    let tree = baml_parser::parse(text.text()).tree;
    let mut declared: HashSet<(usize, String)> = HashSet::new();
    let mut edits = Vec::new();
    let mut rename =
        |text: &FileText, range: TextRange, name: &str, field: bool, edits: &mut Vec<_>| {
            let Some(quoted) = text.quoted_at(range.start()) else {
                return;
            };
            let new = marked_variable(name, quoted.run);
            let new = if field {
                format!("{name}: let {new}")
            } else {
                new
            };
            declared.insert((quoted.run, name.to_string()));
            edits.push((range, new, quoted));
        };
    for node in nodes_under(&tree, tree.root_id()) {
        let mut names = Vec::new();
        match node {
            AnyId::BindingPattern(id) => names.push((tree.get(id).name, false)),
            AnyId::FieldPattern(id) if tree.get(id).sub.is_none() => {
                names.push((tree.get(id).name, true));
            }
            AnyId::LambdaExpr(id) => {
                for param in tree.list(tree.get(tree.get(id).params).params) {
                    if let Ok(name) = tree.get(param.item).name {
                        names.push((name, false));
                    }
                }
            }
            AnyId::CatchClause(id) => {
                let clause = tree.get(id);
                names.extend(clause.binding.ok().map(|name| (name, false)));
                let trace = clause.trace.and_then(|trace| trace.name.ok());
                names.extend(trace.map(|name| (name, false)));
            }
            AnyId::TypeBindingStmt(id) => {
                names.extend(tree.get(id).name.ok().map(|name| (name, false)));
            }
            _ => {}
        }
        for (name, field) in names {
            let token = tree.get(name).token.idx;
            let spelling = tree.token_text(token);
            if spelling != "_" {
                rename(
                    text,
                    tree.tokens().range(token),
                    spelling,
                    field,
                    &mut edits,
                );
            }
        }
    }
    for used in uses(text, &tree) {
        let name = used.path[0].as_str();
        if declared.contains(&(used.quoted.run, name.to_string())) {
            let new = marked_variable(name, used.quoted.run);
            let new = if used.shorthand {
                format!("{name}: {new}")
            } else {
                new
            };
            edits.push((used.range, new, used.quoted));
        }
    }
    apply(text, edits);
}

/// Every other name in quoted code. The database has the text that
/// [`mark_variables`] left.
pub(crate) fn resolve_names(db: &ProjectDatabase, text: &mut FileText) {
    let tree = baml_parser::parse(text.text()).tree;
    let here = file_package(db, text.file);
    let mut edits = Vec::new();
    let mut failures = Vec::new();
    let types = type_variables(text, &tree);
    for used in uses(text, &tree) {
        let spelling = used.path[0].as_str();
        let mark = marked_variable("", used.quoted.run);
        let is_variable = |name: &Name| {
            matches!(
                resolve_name_at(db, text.file, used.range.start(), name),
                ResolvedName::Local { .. }
            )
        };
        // Types that code declares are not among the variables of the database.
        let type_named = |name: &str| {
            types
                .iter()
                .filter(|ty| ty.name == name && ty.scope.contains(used.range.start()))
                .min_by_key(|ty| ty.scope.len())
        };
        // `T` of a `function f<T>` that the quote itself makes.
        if type_named(spelling).is_some_and(|ty| ty.run == Some(used.quoted.run)) {
            continue;
        }
        let name = match spelling.strip_suffix(&mark) {
            Some(_) if is_variable(&used.path[0]) => continue,
            // It is used where the quote's variable is not in scope.
            Some(name) => name,
            None => spelling,
        };
        if name == "self" {
            continue;
        }
        let first = Name::new(name);
        let there = file_package(db, used.quoted.file);
        let same_package = here.root == there.root;
        let captured = is_variable(&first);
        let is_hidden = |edge: &Name| {
            is_variable(edge)
                || type_named(edge.as_str()).is_some()
                || namespace_declares(db, here.root, &here.namespace_path, edge)
        };
        let new = if name == "root" && used.path.len() > 1 {
            if same_package {
                continue;
            }
            match edge_to(db, here.root, there.root, is_hidden) {
                Ok(edge) => edge.to_string(),
                Err(message) => {
                    failures.push((used.range, message));
                    continue;
                }
            }
        } else if namespace_declares(db, there.root, &there.namespace_path, &first) {
            let is_captured = captured || type_named(name).is_some();
            if same_package && here.namespace_path == there.namespace_path && !is_captured {
                name.to_string()
            } else {
                let package = if same_package {
                    Ok(Name::new("root"))
                } else {
                    edge_to(db, here.root, there.root, is_hidden)
                };
                let package = match package {
                    Ok(package) => package,
                    Err(message) => {
                        failures.push((used.range, message));
                        continue;
                    }
                };
                std::iter::once(&package)
                    .chain(&there.namespace_path)
                    .map(Name::as_str)
                    .chain([name])
                    .collect::<Vec<_>>()
                    .join(".")
            }
        } else if used.path.len() > 1
            && let Some(package) = path_package(db, there.root, &first)
        {
            // `baml` and the like are in every package without an edge.
            if path_package(db, here.root, &first) == Some(package) && !is_hidden(&first) {
                name.to_string()
            } else {
                match edge_to(db, here.root, package, is_hidden) {
                    Ok(edge) => edge.to_string(),
                    Err(message) => {
                        failures.push((used.range, message));
                        continue;
                    }
                }
            }
        } else if captured {
            failures.push((
                used.range,
                format!(
                    "the code this macro makes uses `{name}`, which the macro does not declare. A \
                     quote cannot use a variable of the code around it by name: splice a \
                     `baml.ast.Name` or a `baml.ast.Expr`"
                ),
            ));
            continue;
        } else if (here.root, &here.namespace_path) != (there.root, &there.namespace_path)
            && namespace_declares(db, here.root, &here.namespace_path, &first)
        {
            failures.push((
                used.range,
                format!(
                    "the code this macro makes uses `{name}`, which is declared here but not \
                     where the macro is. To name something of the code that the macro is used in, \
                     splice a `baml.ast.Name`"
                ),
            ));
            continue;
        } else {
            name.to_string()
        };
        if new != spelling {
            let new = if used.shorthand {
                format!("{name}: {new}")
            } else {
                new
            };
            edits.push((used.range, new, used.quoted));
        }
    }
    for (range, message) in failures {
        text.fail(range, message);
    }
    apply(text, edits);
}

/// The name that `from` has for the package `to`, where only names that are not
/// `is_hidden` mean a package.
pub(crate) fn edge_to(
    db: &ProjectDatabase,
    from: SourceRoot,
    to: SourceRoot,
    is_hidden: impl Fn(&Name) -> bool,
) -> Result<Name, String> {
    let edges = from.dependencies(db);
    let mut hidden = None;
    for edge in edges.iter().filter(|edge| edge.root == to) {
        if !is_hidden(&edge.name) {
            return Ok(edge.name.clone());
        }
        hidden = Some(&edge.name);
    }
    Err(match hidden {
        Some(name) => format!(
            "the code this macro makes uses the package `{name}`, but `{name}` is something else \
             here"
        ),
        None => "the code this macro makes uses a package that this one does not depend on: add \
                 it to `[dependencies]`"
            .to_string(),
    })
}

/// A type that code declares: `T` in `function f<T>` or in `let type T = ...`.
struct TypeVariable {
    name: String,
    scope: TextRange,
    /// The run of the macro whose quote declares it.
    run: Option<usize>,
}

fn type_variables(text: &FileText, tree: &FileTree) -> Vec<TypeVariable> {
    let reader = Reader::new(tree);
    let range = |node: AnyNodeId| reader.range(node);
    let mut declared: Vec<(Id<syntax::Name>, TextRange)> = Vec::new();
    for node in nodes_under(tree, tree.root_id()) {
        let (generics, declaration) = match node {
            AnyId::FunctionDef(id) => (tree.get(id).generics, AnyNodeId::of(id)),
            AnyId::ClassDef(id) => (tree.get(id).generics, AnyNodeId::of(id)),
            AnyId::InterfaceDef(id) => (tree.get(id).generics, AnyNodeId::of(id)),
            AnyId::MethodSig(id) => (tree.get(id).generics, AnyNodeId::of(id)),
            AnyId::ImplementsFor(id) => (tree.get(id).generics, AnyNodeId::of(id)),
            AnyId::TypeAliasDef(id) => (tree.get(id).generics, AnyNodeId::of(id)),
            AnyId::Block(id) => {
                let block = range(AnyNodeId::of(id));
                for statement in tree.list(tree.get(id).stmts) {
                    if let AnyStmt::TypeBinding(binding) = *statement
                        && let Ok(name) = tree.get(binding).name
                    {
                        let after = range(AnyNodeId::of(binding)).end();
                        declared.push((name, TextRange::new(after, block.end())));
                    }
                }
                continue;
            }
            _ => continue,
        };
        if let Some(generics) = generics {
            for param in tree.list(tree.get(generics).params) {
                declared.push((tree.get(param.item).name, range(declaration)));
            }
        }
    }
    declared
        .into_iter()
        .map(|(name, scope)| {
            let token = tree.get(name).token.idx;
            TypeVariable {
                name: tree.token_text(token).to_string(),
                scope,
                run: text
                    .quoted_at(tree.tokens().range(token).start())
                    .map(|quoted| quoted.run),
            }
        })
        .collect()
}

/// The quoted names that are looked up: not fields, labels or declarations.
fn uses(text: &FileText, tree: &FileTree) -> Vec<Use> {
    nodes_under(tree, tree.root_id())
        .into_iter()
        .filter_map(|node| {
            let path = path_of(tree, node)?;
            let range = path[0].1;
            Some(Use {
                range,
                quoted: text.quoted_at(range.start())?,
                path: path.into_iter().map(|(name, _)| name).collect(),
                shorthand: matches!(node, AnyId::ObjectField(_)),
            })
        })
        .collect()
}

fn apply(text: &mut FileText, mut edits: Vec<(TextRange, String, Quoted)>) {
    edits.sort_by_key(|(range, ..)| range.start());
    edits.dedup_by_key(|(range, ..)| range.start());
    let edits = edits
        .into_iter()
        .map(|(range, new, quoted)| {
            let made = Fragment::Made {
                text: new,
                by: text.written_range(range),
                quoted: Some(quoted),
            };
            (range, vec![made])
        })
        .collect();
    text.edit(edits);
}

/// The files that a piece of quoted code can be from: `path` as `__FILE__` has
/// it, in the package of the macro or one that it uses. Two packages can have a
/// file with the same path.
pub(crate) fn quote_files(
    db: &ProjectDatabase,
    package: SourceRoot,
    path: &str,
) -> impl Iterator<Item = SourceFile> {
    std::iter::once(package)
        .chain(
            baml_db::baml_compiler2_hir::package::package_dependency_closure(db, package)
                .iter()
                .copied()
                .filter(move |root| *root != package),
        )
        .flat_map(|root| root.files(db).iter().copied())
        .filter(move |file| {
            baml_db::baml_compiler2_hir::file_package::artifact_source_path(db, *file) == path
        })
}
