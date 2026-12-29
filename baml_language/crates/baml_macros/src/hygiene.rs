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
use baml_syntax::nodes::{AnyId, FileTree};
use text_size::TextRange;

use crate::{
    read::nodes_under,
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
    for used in uses(text, &tree) {
        let spelling = used.path[0].as_str();
        let mark = marked_variable("", used.quoted.run);
        let is_variable = |name: &Name| {
            matches!(
                resolve_name_at(db, text.file, used.range.start(), name),
                ResolvedName::Local { .. }
            )
        };
        let name = match spelling.strip_suffix(&mark) {
            // A type that a quote declares is not among the variables.
            Some(_) if is_variable(&used.path[0]) || declares_type(&tree, spelling) => continue,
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
        let new = if name == "root" && used.path.len() > 1 {
            if same_package {
                continue;
            }
            match edge_to(db, here.root, there.root) {
                Some(edge) => edge.to_string(),
                None => {
                    failures.push((used.range, unreachable_package(name)));
                    continue;
                }
            }
        } else if namespace_declares(db, there.root, &there.namespace_path, &first) {
            if same_package && here.namespace_path == there.namespace_path && !captured {
                name.to_string()
            } else {
                let package = if same_package {
                    Some(Name::new("root"))
                } else {
                    edge_to(db, here.root, there.root)
                };
                let Some(package) = package else {
                    failures.push((used.range, unreachable_package(name)));
                    continue;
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
            let hidden = |edge: &Name| {
                is_variable(edge) || namespace_declares(db, here.root, &here.namespace_path, edge)
            };
            let edges = here.root.dependencies(db);
            let edge = std::iter::once(&first)
                .filter(|edge| path_package(db, here.root, edge) == Some(package))
                .chain(
                    edges
                        .iter()
                        .filter(|edge| edge.root == package)
                        .map(|edge| &edge.name),
                )
                .find(|edge| !hidden(edge));
            match edge {
                Some(edge) => edge.to_string(),
                None if hidden(&first) => {
                    failures.push((
                        used.range,
                        format!(
                            "the code this macro makes uses the package `{name}`, but `{name}` is \
                             something else here"
                        ),
                    ));
                    continue;
                }
                None => {
                    failures.push((used.range, unreachable_package(name)));
                    continue;
                }
            }
        } else if captured {
            failures.push((
                used.range,
                format!(
                    "the code this macro makes uses `{name}`, which the macro does not declare. A \
                     quote cannot use a variable of the code around it by name: splice an \
                     `ast.Name` or an `ast.Expr`"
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
                     splice an `ast.Name`"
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

fn unreachable_package(name: &str) -> String {
    format!(
        "the code this macro makes uses `{name}`, which is in a package that this one does not \
         depend on: add that package to `[dependencies]`"
    )
}

/// The name that `from` has for the package `to`.
fn edge_to(db: &ProjectDatabase, from: SourceRoot, to: SourceRoot) -> Option<Name> {
    from.dependencies(db)
        .iter()
        .find(|edge| edge.root == to)
        .map(|edge| edge.name.clone())
}

fn declares_type(tree: &FileTree, name: &str) -> bool {
    nodes_under(tree, tree.root_id()).into_iter().any(|node| {
        matches!(node, AnyId::TypeBindingStmt(id) if tree
            .get(id)
            .name
            .is_ok_and(|declared| tree.token_text(tree.get(declared).token.idx) == name))
    })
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
