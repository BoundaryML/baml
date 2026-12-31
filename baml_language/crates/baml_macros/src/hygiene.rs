//! What the names in quoted code mean.
//!
//! A variable that a quote declares is only seen by the quotes of the same run of
//! a macro, and quoted code sees no variable of the code around it. This is how
//! Rust treats the variables of a macro. A function or a type that a quote names is
//! looked up where the quote is written, which Rust has `$crate` for.
//!
//! The rest of the compiler knows none of this: names are changed until the
//! ordinary rules give the same meaning.

use std::collections::{HashMap, HashSet};

use baml_db::{
    Dependency, Name, ProjectDatabase, SourceFile, SourceRoot, SourceRootKind,
    baml_compiler2_hir::{
        package::path_package,
        resolve::{ResolvedName, resolve_name_at},
    },
    marked_variable,
};
use baml_syntax::{
    index::TreeIndex,
    nodes::{
        self as syntax, AnyClassMember, AnyExpr, AnyFunctionBody, AnyId, AnyObjectCtor, FileTree,
    },
    tree::{AnyNodeId, Id},
};
use text_size::TextRange;

use crate::{
    place::{Place, describe},
    read::{Reader, nodes_under},
    slice::path_of,
    text::{FileText, Fragment, Quoted},
};

/// A name in the text of a file.
struct Use {
    range: TextRange,
    path: Vec<Name>,
    /// Whether a type stands here. A variable never hides a type.
    is_type: bool,
    /// Whether it is also the name of a field: `Order { total }`.
    shorthand: bool,
    quoted: Quoted,
}

/// What stands for a name, and the quote that this is from.
type Replacement = (TextRange, String, Option<Quoted>);

/// The variables that quoted code declares, first.
pub(crate) fn mark_variables(text: &mut FileText) {
    let tree = baml_parser::parse(text.text()).tree;
    // Whether each is a type, by the run and the name.
    let mut declared: HashMap<(usize, &str), bool> = HashMap::new();
    let mut edits = Vec::new();
    for node in nodes_under(&tree, tree.root_id()) {
        let is_type = matches!(node, AnyId::TypeBindingStmt(_));
        // `Order { mut total }` as a pattern is `Order { total: mut total }`.
        let mut field = None;
        let names: Vec<Id<syntax::Name>> = match node {
            AnyId::BindingPattern(id) => vec![tree.get(id).name],
            AnyId::FieldPattern(id) if tree.get(id).sub.is_none() => {
                field = Some(tree.get(id));
                vec![tree.get(id).name]
            }
            AnyId::LambdaExpr(id) => tree
                .list(tree.get(tree.get(id).params).params)
                .iter()
                .map(|param| tree.get(param.item).name)
                .collect(),
            AnyId::CatchClause(id) => {
                let clause = tree.get(id);
                let trace = clause.trace.and_then(|trace| trace.name.ok());
                clause.binding.ok().into_iter().chain(trace).collect()
            }
            AnyId::TypeBindingStmt(id) => tree.get(id).name.ok().into_iter().collect(),
            _ => continue,
        };
        for name in names {
            let token = tree.get(name).token.idx;
            let mut range = tree.tokens().range(token);
            let name = tree.token_text(token);
            let Some(quoted) = text.quoted_at(range.start()).filter(|_| name != "_") else {
                continue;
            };
            *declared.entry((quoted.run, name)).or_default() |= is_type;
            let new = marked_variable(name, quoted.run);
            let new = match field {
                Some(field) => {
                    let mutable = field.mutable.map(|word| {
                        range = tree.tokens().range(word.idx).cover(range);
                        format!("{} ", tree.token_text(word.idx))
                    });
                    format!("{name}: {}{new}", mutable.unwrap_or_default())
                }
                None => new,
            };
            edits.push((range, new, Some(quoted)));
        }
    }
    for used in uses(text, &tree) {
        let name = used.path[0].as_str();
        let is_type = declared.get(&(used.quoted.run, name));
        if is_type.is_some_and(|is_type| *is_type || !used.is_type) {
            edits.push(used.replaced_by(&marked_variable(name, used.quoted.run)));
        }
    }
    // `|mut total|`, or `lends { order }` of a closure.
    for place in tree.arenas().ids::<syntax::HeldPlace>() {
        let head = tree.get(tree.get(tree.get(place).place).head).token.idx;
        let range = tree.tokens().range(head);
        let name = tree.token_text(head);
        if let Some(quoted) = text.quoted_at(range.start())
            && declared.contains_key(&(quoted.run, name))
        {
            edits.push((range, marked_variable(name, quoted.run), Some(quoted)));
        }
    }
    edits.extend(self_types(text, &tree));
    apply(text, edits);
}

/// Each `Self` in a method body that a quote made, and the class it stands for. It
/// can be the return type of the method, which is spliced, and the body of a method
/// of a class cannot name that.
fn self_types(text: &FileText, tree: &FileTree) -> Vec<Replacement> {
    let reader = Reader::new(tree);
    let mut found = Vec::new();
    for class in tree.arenas().ids::<syntax::ClassDef>() {
        let class = tree.get(class);
        let Ok(name) = class.name else {
            continue;
        };
        let params: Vec<&str> = (class.generics.iter())
            .flat_map(|generics| tree.list(tree.get(*generics).params))
            .map(|param| reader.text(reader.range_of(tree.get(param.item).name)))
            .collect();
        let mut spelled = reader.text(reader.range_of(name)).to_string();
        if !params.is_empty() {
            spelled = format!("{spelled}<{}>", params.join(", "));
        }
        for member in tree.list(class.members) {
            let AnyClassMember::Method(method) = member else {
                continue;
            };
            let Some(Ok(AnyFunctionBody::Expr(body))) = tree.get(*method).body else {
                continue;
            };
            if text.quoted_at(reader.range_of(body).start()).is_none() {
                continue;
            }
            let names = nodes_under(tree, AnyNodeId::of(body))
                .filter(|node| matches!(node, AnyId::PathType(_)))
                .filter_map(|node| path_of(tree, node))
                .filter(|path| path.len() == 1 && path[0].0.as_str() == "Self");
            found.extend(names.map(|path| (path[0].1, spelled.clone(), None)));
        }
    }
    found
}

/// Every other name in quoted code. The database has the text that
/// [`mark_variables`] left.
pub(crate) fn resolve_names(db: &ProjectDatabase, text: &mut FileText) {
    let tree = baml_parser::parse(text.text()).tree;
    let types = type_variables(text, &tree);
    let template_names = template_names(db, text, &tree);
    let mut edits = Vec::new();
    for used in uses(text, &tree) {
        let name = &used.path[0];
        let is_of_template = (template_names.iter())
            .any(|(range, names)| range.contains_range(used.range) && names.contains(name));
        if is_of_template && !used.is_type {
            // The compiler takes a variable first.
            let found = resolve_name_at(db, text.file, used.range.start(), name);
            if matches!(found, ResolvedName::Local { .. }) {
                let message = format!(
                    "the code this macro makes uses `{name}` of a template, but `{name}` is a \
                     variable here: give the variable another name"
                );
                text.fail(used.range, message);
            }
            continue;
        }
        match resolve(db, text.file, &types, &used) {
            Ok(Some(new)) => edits.push(used.replaced_by(&new)),
            Ok(None) => {}
            Err(message) => {
                text.fail(
                    used.range,
                    format!("the code this macro makes uses {message}"),
                );
            }
        }
    }
    apply(text, edits);
}

/// What stands for the first name of `used` in `file`, or `None` when it stays.
fn resolve(
    db: &ProjectDatabase,
    file: SourceFile,
    types: &[TypeVariable],
    used: &Use,
) -> Result<Option<String>, String> {
    let here = Place::of(db, file);
    let there = &*used.quoted.place;
    let is_variable = |name: &Name| {
        !used.is_type
            && matches!(
                resolve_name_at(db, file, used.range.start(), name),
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
    let is_here = |name: &Name| here.declares(db, name, used.is_type);
    let is_captured = |name: &Name| is_variable(name) || type_named(name.as_str()).is_some();
    let is_hidden = |name: &Name| is_captured(name) || is_here(name);
    let edge_to =
        |to: SourceRoot| edge_to(db, here.root, to, is_hidden).map(|edge| edge.to_string());

    let written = &used.path[0];
    // `T` of a `function f<T>` that the quote itself makes.
    if type_named(written.as_str()).is_some_and(|ty| ty.run == Some(used.quoted.run)) {
        return Ok(None);
    }
    let first = match written
        .as_str()
        .strip_suffix(&marked_variable("", used.quoted.run))
    {
        Some(_) if is_variable(written) => return Ok(None),
        // It is used where the quote's variable is not in scope.
        Some(name) => Name::new(name),
        None => written.clone(),
    };
    let is_alone = used.path.len() == 1;
    // `string` and the like are the same type everywhere.
    let is_builtin = used.is_type
        && is_alone
        && baml_type::compiler_aliases::by_spelling(first.as_str()).is_some();
    if first.as_str() == "self" || is_builtin {
        return Ok(None);
    }
    let same_package = here.root == there.root;

    if first.as_str() == "root" && !is_alone {
        return if same_package {
            Ok(None)
        } else {
            edge_to(there.root).map(Some)
        };
    }
    let whole = |package: &str| {
        let path = there.namespace.iter().chain([&first]).map(Name::as_str);
        let path: Vec<&str> = std::iter::once(package).chain(path).collect();
        path.join(".")
    };
    if there.declares(db, &first, used.is_type) {
        // Whole, so that nothing that another macro adds later can hide it.
        return Ok(Some(if same_package {
            whole("root")
        } else {
            whole(&edge_to(there.root)?)
        }));
    }
    if !is_alone && let Some(package) = path_package(db, there.root, &first) {
        // `baml` and the like are in every package without an edge.
        let is_same = path_package(db, here.root, &first) == Some(package) && !is_hidden(&first);
        return if is_same {
            Ok(None)
        } else {
            edge_to(package).map(Some)
        };
    }
    if first != *written {
        return Err(format!(
            "its variable `{first}` outside of the block that declares it"
        ));
    }
    if is_captured(&first) {
        return Err(format!(
            "`{first}`, which the macro does not declare. A quote cannot use a variable of the \
             code around it by name: splice an `ast.Name` or an `ast.Expr`"
        ));
    }
    if same_package {
        // Another macro can still make it. If none does, this is the unknown name.
        let is_special = first.as_str().starts_with("__") || first.as_str() == "Self";
        return Ok((is_alone && here != *there && !is_special).then(|| whole("root")));
    }
    if is_here(&first) {
        return Err(format!(
            "`{first}`, which is declared here but not where the macro is. To name something of \
             the code that the macro is used in, splice an `ast.Name`"
        ));
    }
    if !is_alone && path_package(db, here.root, &first).is_some() {
        return Err(format!(
            "the package `{first}`, which the package of the macro does not depend on"
        ));
    }
    Ok(None)
}

/// The name that `from` has for the package `to`, where only names that are not
/// `is_hidden` mean a package.
fn edge_to(
    db: &ProjectDatabase,
    from: SourceRoot,
    to: SourceRoot,
    is_hidden: impl Fn(&Name) -> bool,
) -> Result<Name, String> {
    let edges = || from.dependencies(db).iter().filter(|edge| edge.root == to);
    if let Some(edge) = edges().find(|edge| !is_hidden(&edge.name)) {
        return Ok(edge.name.clone());
    }
    Err(if let Some(Dependency { name, .. }) = edges().next() {
        format!("the package `{name}`, but `{name}` is something else here")
    } else {
        let place = if from.kind(db) == SourceRootKind::Dynamic {
            "the `packages` that it is compiled with"
        } else {
            "`[dependencies]`"
        };
        format!(
            "{}, which this one does not depend on: add it to {place}",
            describe(db, from, to)
        )
    })
}

/// A type that code declares: `T` in `function f<T>` or in `type T = ...`.
struct TypeVariable {
    name: String,
    scope: TextRange,
    /// The run of the macro whose quote declares it.
    run: Option<usize>,
}

fn type_variables(text: &FileText, tree: &FileTree) -> Vec<TypeVariable> {
    let reader = Reader::new(tree);
    let index = TreeIndex::build(tree);
    let mut declared: Vec<(Id<syntax::Name>, TextRange)> = Vec::new();
    for node in nodes_under(tree, tree.root_id()) {
        match node {
            AnyId::GenericParamList(id) => {
                let declaration = index.parent(AnyNodeId::of(id));
                let scope = reader.range(declaration.unwrap_or(AnyNodeId::of(id)));
                let params = tree.list(tree.get(id).params);
                declared.extend(
                    params
                        .iter()
                        .map(|param| (tree.get(param.item).name, scope)),
                );
            }
            AnyId::TypeBindingStmt(id) => {
                if let (Ok(name), Some(block)) =
                    (tree.get(id).name, index.parent(AnyNodeId::of(id)))
                {
                    let after = reader.range_of(id).end();
                    declared.push((name, TextRange::new(after, reader.range(block).end())));
                }
            }
            _ => {}
        }
    }
    declared
        .into_iter()
        .map(|(name, scope)| {
            let range = reader.range_of(name);
            TypeVariable {
                name: reader.text(range).to_string(),
                scope,
                run: text.quoted_at(range.start()).map(|quoted| quoted.run),
            }
        })
        .collect()
}

/// The names that the tag of a template gives to the code in it, like `ctx` and
/// `role` of a `prompt`, for each template in quoted code.
fn template_names(
    db: &ProjectDatabase,
    text: &FileText,
    tree: &FileTree,
) -> Vec<(TextRange, Vec<Name>)> {
    let reader = Reader::new(tree);
    let names_of = |id: Id<syntax::TaggedTemplateExpr>| {
        let range = reader.range_of(id);
        let quoted = text.quoted_at(range.start())?;
        let AnyExpr::Path(tag) = tree.get(id).tag else {
            return None;
        };
        let mut path: Vec<Name> = (path_of(tree, AnyId::PathExpr(tag))?.into_iter())
            .map(|(name, _)| name)
            .collect();
        // Its short name.
        if matches!(path.as_slice(), [name] if name.as_str() == "prompt") {
            path.insert(0, Name::new("ai"));
        }
        Some((range, quoted.place.names_given_by(db, &path)))
    };
    (nodes_under(tree, tree.root_id()))
        .filter_map(|node| match node {
            AnyId::TaggedTemplateExpr(id) => names_of(id),
            _ => None,
        })
        .collect()
}

/// The quoted names that are looked up: not fields, labels or declarations.
fn uses(text: &FileText, tree: &FileTree) -> Vec<Use> {
    // `Order` in `Order { id: 1 }` is parsed as an expression.
    let constructed: HashSet<AnyExpr> = nodes_under(tree, tree.root_id())
        .filter_map(|node| match node {
            AnyId::ObjectLiteral(id) => match tree.get(id).ctor {
                AnyObjectCtor::Path(id) => Some(AnyExpr::Path(id)),
                AnyObjectCtor::Generic(id) => Some(tree.get(id).base),
                AnyObjectCtor::Bogus(_) => None,
            },
            _ => None,
        })
        .collect();
    let tags: HashSet<AnyExpr> = (tree.arenas().ids::<syntax::TaggedTemplateExpr>())
        .map(|id| tree.get(id).tag)
        .collect();
    nodes_under(tree, tree.root_id())
        .filter_map(|node| {
            let path = path_of(tree, node)?;
            let range = path[0].1;
            if let AnyId::PathExpr(id) = node
                && tags.contains(&AnyExpr::Path(id))
                && matches!(path.as_slice(), [(name, _)] if name.as_str() == "prompt")
            {
                return None;
            }
            Some(Use {
                range,
                quoted: text.quoted_at(range.start())?,
                path: path.into_iter().map(|(name, _)| name).collect(),
                is_type: match node {
                    AnyId::PathType(_) => true,
                    AnyId::PathExpr(id) => constructed.contains(&AnyExpr::Path(id)),
                    _ => false,
                },
                shorthand: matches!(node, AnyId::ObjectField(_)),
            })
        })
        .collect()
}

impl Use {
    /// The edit that calls it `new`.
    fn replaced_by(&self, new: &str) -> Replacement {
        let new = if self.shorthand {
            format!("{}: {new}", self.path[0])
        } else {
            new.to_string()
        };
        (self.range, new, Some(self.quoted.clone()))
    }
}

fn apply(text: &mut FileText, mut edits: Vec<Replacement>) {
    edits.sort_by_key(|(range, ..)| range.start());
    edits.dedup_by_key(|(range, ..)| range.start());
    let edits = edits
        .into_iter()
        .map(|(range, new, quoted)| {
            let made = Fragment::Made {
                text: new,
                by: text.written_range(range),
                quoted,
            };
            (range, vec![made])
        })
        .collect();
    text.edit(edits);
}
