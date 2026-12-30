//! The part of a package that its macros need.
//!
//! A macro is compiled before the rest of its package, since the rest can use
//! what the macro makes. So a macro can use only items that no macro changes.
//!
//! The Rust of a package is one crate, which can use what macros make. So the macros
//! that need it are compiled after the others have run.

use std::collections::{HashMap, HashSet};

use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot,
    baml_compiler2_hir::{
        file_package::file_package,
        package::package_items,
        resolve::{ResolvedName, resolve_name_at},
    },
    baml_compiler2_hir_ty::package_interface::{
        ExportedFunction, exported_function_row, mounted_interface,
    },
};
use baml_parser::tree_index;
use baml_syntax::{
    index::TreeIndex,
    nodes::{AnyId, AnyItem, AnyType, Directive, DirectiveKind, FileTree, MacroAttribute},
    tree::{AnyNodeId, Id, NodeUnion},
};
use text_size::TextRange;

use crate::{
    read::{Reader, nodes_under, nodes_where},
    text::blank,
};

/// `namespace.name` of an item, from the root of its package.
pub(crate) type ItemPath = (Vec<Name>, Name);

/// The macros of one package.
#[derive(Debug, Clone, Default)]
pub(crate) struct Macros {
    pub(crate) paths: HashSet<ItemPath>,
    /// Those that need the Rust of their package.
    pub(crate) with_rust: HashSet<ItemPath>,
    /// The text of every file of the package with only the macros of one stage and
    /// what they use, each on the lines where it is in the file.
    pub(crate) texts: Vec<(SourceFile, String)>,
    /// What is wrong with the macros, at places in the files.
    pub(crate) errors: Vec<(SourceFile, TextRange, String)>,
}

struct Item {
    file: usize,
    path: Option<ItemPath>,
    declaration: AnyItem,
    /// The first `#[...]` on it or in it.
    changed_by: Option<String>,
}

/// Which macros of a package to compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage {
    WithoutRust,
    WithRust,
}

/// The macros of a package that has only its interface. They are compiled already.
pub(crate) fn macros_of_mounted(db: &ProjectDatabase, root: SourceRoot) -> Option<Macros> {
    let interface = mounted_interface(db, root)?;
    let own = (interface.functions.iter()).flat_map(|(namespace, functions)| {
        (functions.keys()).map(move |name| (namespace.clone(), name.clone()))
    });
    let reexports = (interface.reexports.iter()).flat_map(|(namespace, names)| {
        (names.keys()).map(move |name| (namespace.clone(), name.clone()))
    });
    let is_macro = |(namespace, name): &ItemPath| {
        exported_function_row(db, root, namespace, name).is_some_and(ExportedFunction::is_macro)
    };
    Some(Macros {
        paths: own.chain(reexports).filter(is_macro).collect(),
        ..Macros::default()
    })
}

pub(crate) fn macros_of(db: &ProjectDatabase, root: SourceRoot, stage: Stage) -> Macros {
    let files = root.files(db);
    let mut macros = Macros::default();
    if !files
        .iter()
        .any(|file| file.text(db).contains("macro") && has_macro_function(db, *file))
    {
        return macros;
    }

    let trees: Vec<_> = files
        .iter()
        .map(|file| baml_parser::typed_tree(db, *file))
        .collect();
    let mut items = Vec::new();
    let mut by_path: HashMap<ItemPath, Vec<usize>> = HashMap::new();
    for (index, (file, tree)) in files.iter().zip(&trees).enumerate() {
        let namespace = &file_package(db, *file).namespace_path;
        let reader = Reader::new(tree);
        for &item in tree.list(tree.get(tree.root()).items) {
            let path = item_name(tree, item).map(|name| (namespace.clone(), name));
            let changed_by = reader
                .annotated(item.node_id())
                .first()
                .map(|one| reader.text(reader.range_of(one.attribute)).to_string());
            if let Some(path) = &path {
                by_path.entry(path.clone()).or_default().push(items.len());
            }
            items.push(Item {
                file: index,
                path,
                declaration: item,
                changed_by,
            });
        }
    }

    let changed = |user: &str, used: &str, by: &str| {
        format!("`{user}` uses `{used}`, which is changed by `{by}`")
    };
    // The items that an item uses, with what each is called and where.
    let used_by = |index: usize| {
        let item = &items[index];
        let node = item.declaration.node_id();
        let used = uses_under(db, files[item.file], &trees[item.file], node);
        used.into_iter().flat_map(|(path, range)| {
            let indexes = by_path.get(&path).cloned().unwrap_or_default();
            (indexes.into_iter()).map(move |index| (index, path.1.clone(), range))
        })
    };
    // An item and all that it uses, or nothing if some of that needs a macro.
    let needed_by = |index: usize| {
        let mut needed = HashSet::from([index]);
        let mut open = vec![index];
        while let Some(index) = open.pop() {
            let item = &items[index];
            let node = item.declaration.node_id();
            if item.changed_by.is_some()
                || has_unknown_type(db, files[item.file], &trees[item.file], node)
            {
                return None;
            }
            open.extend(
                (used_by(index).map(|(used, ..)| used)).filter(|used| needed.insert(*used)),
            );
        }
        Some(needed)
    };
    // Whether what a type is made of is kept. An alias stands for its definition.
    let is_kept = |item: &Item, ty: AnyType, kept: &HashSet<usize>| {
        let mut open = vec![(item.file, ty.node_id())];
        let mut seen = HashSet::new();
        while let Some((file, node)) = open.pop() {
            for (path, _) in uses_under(db, files[file], &trees[file], node) {
                for &index in by_path.get(&path).into_iter().flatten() {
                    match items[index].declaration {
                        AnyItem::TypeAlias(_) if seen.insert(index) => {
                            open.push((items[index].file, items[index].declaration.node_id()));
                        }
                        AnyItem::TypeAlias(_) => {}
                        _ if !kept.contains(&index) => return false,
                        _ => {}
                    }
                }
            }
        }
        true
    };
    let is_rust = |item: &Item| is_rust(&trees[item.file], item.declaration);
    let any_rust = items.iter().any(is_rust);
    let reaches_rust = |index: usize| {
        let mut reached = HashSet::from([index]);
        let mut open = vec![index];
        loop {
            while let Some(index) = open.pop() {
                if is_rust(&items[index]) {
                    return true;
                }
                open.extend(
                    (used_by(index).map(|(used, ..)| used)).filter(|used| reached.insert(*used)),
                );
            }
            for (index, item) in items.iter().enumerate() {
                if let AnyItem::ImplementsFor(id) = item.declaration
                    && let Ok(self_ty) = trees[item.file].get(id).self_ty
                    && !reached.contains(&index)
                    && is_kept(item, self_ty, &reached)
                {
                    reached.insert(index);
                    open.push(index);
                }
            }
            if open.is_empty() {
                return false;
            }
        }
    };

    let mut kept: HashSet<usize> = HashSet::new();
    let mut pending: Vec<usize> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let AnyItem::Function(id) = item.declaration else {
            continue;
        };
        if trees[item.file].get(id).macro_kw.is_none() {
            continue;
        }
        macros.paths.extend(item.path.clone());
        let with_rust = any_rust && reaches_rust(index);
        if with_rust {
            macros.with_rust.extend(item.path.clone());
        }
        if with_rust == (stage == Stage::WithRust) {
            kept.insert(index);
            pending.push(index);
        }
    }

    let mut has_rust = stage == Stage::WithoutRust;
    loop {
        while let Some(index) = pending.pop() {
            let item = &items[index];
            for (used, name, range) in used_by(index) {
                if let Some(by) = &items[used].changed_by {
                    let user = (item.path.as_ref()).map_or("a macro", |(_, name)| name.as_str());
                    let message = changed(user, name.as_str(), by);
                    macros.errors.push((files[item.file], range, message));
                } else if kept.insert(used) {
                    pending.push(used);
                }
            }
        }
        // `implements Check for Order` can be used without its name, so it is kept
        // with `Order`. One that needs a macro is left out, unless the macros know
        // `Check` too: then they would do something else without it.
        for (index, item) in items.iter().enumerate() {
            let AnyItem::ImplementsFor(id) = item.declaration else {
                continue;
            };
            let node = trees[item.file].get(id);
            let (Ok(interface), Ok(self_ty)) = (node.target, node.self_ty) else {
                continue;
            };
            if kept.contains(&index) || !is_kept(item, self_ty, &kept) {
                continue;
            }
            if let Some(needed) = needed_by(index) {
                pending.extend(needed.into_iter().filter(|index| kept.insert(*index)));
            } else if is_kept(item, interface, &kept) {
                kept.insert(index);
                if let Some(by) = &item.changed_by {
                    let range = Reader::new(&trees[item.file]).range_of(id);
                    let message = changed("a macro", "this", by);
                    macros.errors.push((files[item.file], range, message));
                } else {
                    pending.push(index);
                }
            }
        }
        if !pending.is_empty() {
            continue;
        }
        if has_rust {
            break;
        }
        // The Rust of a package has every `rust` function of it, and can use every
        // type.
        has_rust = true;
        for (index, item) in items.iter().enumerate() {
            let is_type = matches!(
                item.declaration,
                AnyItem::Class(_)
                    | AnyItem::Enum(_)
                    | AnyItem::Interface(_)
                    | AnyItem::TypeAlias(_)
            );
            if !is_type && !is_rust(item) {
                continue;
            }
            if let Some(needed) = needed_by(index) {
                pending.extend(needed.into_iter().filter(|index| kept.insert(*index)));
            } else if is_rust(item) && !kept.contains(&index) {
                let range = Reader::new(&trees[item.file]).range(item.declaration.node_id());
                let message = "this uses what a macro makes that needs the Rust of this \
                               package, so neither can be compiled first";
                macros
                    .errors
                    .push((files[item.file], range, message.to_string()));
            }
        }
    }

    macros.texts = files
        .iter()
        .zip(&trees)
        .enumerate()
        .map(|(index, (file, tree))| {
            let reader = Reader::new(tree);
            let mut source = file.text(db).clone();
            // Those on a macro itself, which are wrong and reported where they are.
            for id in tree.arenas().ids::<MacroAttribute>() {
                blank(&mut source, reader.range_of(id));
            }
            let mut ranges: Vec<TextRange> = kept
                .iter()
                .map(|item| &items[*item])
                .filter(|item| item.file == index)
                .map(|item| reader.range(item.declaration.node_id()))
                .collect();
            ranges.sort_by_key(|range| range.start());
            // Code that is left out leaves nothing but its line breaks, so that
            // changes to it do not make another program.
            let mut text = String::new();
            let mut done = 0;
            for range in ranges {
                let range = std::ops::Range::<usize>::from(range);
                text.extend(source[done..range.start].matches('\n'));
                text.push_str(&source[range.clone()]);
                done = range.end;
            }
            (*file, text)
        })
        .collect();
    macros
}

/// Whether `item` is or has a function or a class that is written in Rust.
fn is_rust(tree: &FileTree, item: AnyItem) -> bool {
    nodes_under(tree, item.node_id()).any(|node| match node {
        AnyId::FunctionDef(id) => {
            (tree.get(id).modifier).is_some_and(|modifier| tree.token_text(modifier.idx) == "rust")
        }
        AnyId::ClassDef(id) => tree.get(id).rust.is_some(),
        _ => false,
    })
}

/// Whether the code at `node` names a type that is not declared, such as one that
/// a macro makes.
fn has_unknown_type(
    db: &ProjectDatabase,
    file: SourceFile,
    tree: &FileTree,
    node: AnyNodeId,
) -> bool {
    let package = file_package(db, file);
    let items = package_items(db, package.root);
    let index = tree_index(db, file);
    nodes_under(tree, node).any(|node| {
        let (AnyId::PathType(_), Some(path)) = (node, path_of(tree, node)) else {
            return false;
        };
        let [(name, range)] = path.as_slice() else {
            return false;
        };
        name.as_str() != "Self"
            && !is_type_parameter(tree, &index, name, *range)
            && baml_type::compiler_aliases::by_spelling(name.as_str()).is_none()
            && items.lookup_type(&package.namespace_path, name).is_none()
            && !matches!(
                resolve_name_at(db, file, range.start(), name),
                ResolvedName::Builtin(_)
            )
    })
}

/// Whether `name` at `range` is a type parameter of what it is in.
fn is_type_parameter(tree: &FileTree, index: &TreeIndex, name: &Name, range: TextRange) -> bool {
    index
        .ancestors(index.covering_node(tree, range))
        .flat_map(|node| nodes_where(tree, node, |id| id == node))
        .filter_map(|node| match node {
            AnyId::GenericParamList(id) => Some(tree.list(tree.get(id).params)),
            _ => None,
        })
        .flatten()
        .any(|param| {
            tree.token_text(tree.get(tree.get(param.item).name).token.idx) == name.as_str()
        })
}

fn has_macro_function(db: &ProjectDatabase, file: SourceFile) -> bool {
    let tree = baml_parser::typed_tree(db, file);
    tree.list(tree.get(tree.root()).items)
        .iter()
        .any(|item| matches!(item, AnyItem::Function(id) if tree.get(*id).macro_kw.is_some()))
}

fn item_name(tree: &FileTree, item: AnyItem) -> Option<Name> {
    let name = match item {
        AnyItem::Function(id) => tree.get(id).name.ok()?,
        AnyItem::Class(id) => tree.get(id).name.ok()?,
        AnyItem::Enum(id) => tree.get(id).name.ok()?,
        AnyItem::Interface(id) => tree.get(id).name.ok()?,
        AnyItem::TypeAlias(id) => tree.get(id).name.ok()?,
        AnyItem::Let(id) => match tree.get(tree.get(id).stmt).pattern.ok()? {
            baml_syntax::nodes::AnyPattern::Binding(pattern) => tree.get(pattern).name,
            _ => return None,
        },
        AnyItem::ImplementsFor(_)
        | AnyItem::TypeBinding(_)
        | AnyItem::Test(_)
        | AnyItem::Bogus(_) => return None,
    };
    Some(Name::new(tree.token_text(tree.get(name).token.idx)))
}

/// The items of its own package that the code at `node` can use, and where. Code in
/// a `quote` is not used by the macro, but by what the macro makes.
fn uses_under(
    db: &ProjectDatabase,
    file: SourceFile,
    tree: &FileTree,
    node: AnyNodeId,
) -> Vec<(ItemPath, TextRange)> {
    let package = file_package(db, file);
    let items = package_items(db, package.root);
    let mut out = Vec::new();
    let index = tree_index(db, file);
    let use_name = |head: &Name, range: TextRange, is_type: bool, out: &mut Vec<_>| {
        // A variable does not hide a type of the same name.
        let is_item = if is_type {
            items.lookup_type(&package.namespace_path, head).is_some()
        } else {
            matches!(
                resolve_name_at(db, file, range.start(), head),
                ResolvedName::Item(_)
            )
        };
        if is_item && !is_type_parameter(tree, &index, head, range) {
            out.push(((package.namespace_path.clone(), head.clone()), range));
        }
    };
    for node in nodes_where(tree, node, |id| !matches!(id.typed(), AnyId::QuoteExpr(_))) {
        if let AnyId::QuoteExpr(id) = node {
            // The macro itself uses what it splices.
            for token in tree.get(id).splices(tree) {
                let name = Name::new(tree.token_text(token).trim_start_matches('$'));
                use_name(&name, tree.tokens().range(token), false, &mut out);
            }
            continue;
        }
        let path = match node {
            AnyId::Directive(id) => trace_hook(tree, id),
            _ => path_of(tree, node),
        };
        let Some(path) = path else {
            continue;
        };
        let (head, range) = &path[0];
        if head.as_str() == "root" {
            let mut namespace = Vec::new();
            for (segment, range) in &path[1..] {
                if items.lookup_value(&namespace, segment).is_some()
                    || items.lookup_type(&namespace, segment).is_some()
                {
                    out.push(((namespace.clone(), segment.clone()), *range));
                }
                namespace.push(segment.clone());
            }
        } else {
            let is_type = matches!(node, AnyId::PathType(_) | AnyId::Attribute(_));
            use_name(head, *range, is_type, &mut out);
        }
    }
    out
}

/// The function that `/// baml:$trace=hook` names.
fn trace_hook(tree: &FileTree, id: Id<Directive>) -> Option<Vec<(Name, TextRange)>> {
    let token = tree.get(id).token.idx;
    let value = DirectiveKind::trace_hook_value(tree.token_text(token))?;
    let path = DirectiveKind::trace_hook_path(value)?;
    let range = tree.tokens().range(token);
    Some((path.split('.').map(|name| (Name::new(name), range))).collect())
}

/// The names of a dotted path, with their places.
pub(crate) fn path_of(tree: &FileTree, node: AnyId) -> Option<Vec<(Name, TextRange)>> {
    let (head, segments) = match node {
        AnyId::PathExpr(id) => (tree.get(id).head, tree.get(id).segments),
        AnyId::PathType(id) => (tree.get(id).head, tree.get(id).segments),
        AnyId::Attribute(id) => {
            let path = tree.get(tree.get(id).path.ok()?);
            (path.head, path.segments)
        }
        AnyId::ObjectField(id) => {
            // `Order { total }` is `Order { total: total }`.
            let field = tree.get(id);
            let baml_syntax::nodes::AnyObjectKey::Name(key) = field.key else {
                return None;
            };
            if field.value.is_some() {
                return None;
            }
            (tree.get(key).head, tree.get(key).segments)
        }
        _ => return None,
    };
    let names = std::iter::once(head).chain(
        tree.list(segments)
            .iter()
            .filter_map(|segment| segment.name.ok()),
    );
    Some(
        names
            .map(|name| {
                let token = tree.get(name).token.idx;
                (
                    Name::new(tree.token_text(token)),
                    tree.tokens().range(token),
                )
            })
            .collect(),
    )
}

/// Whether the arguments of a macro are values that mean the same in any file.
pub(crate) fn are_constants(tree: &FileTree, args: Id<baml_syntax::nodes::ArgList>) -> bool {
    tree.list(tree.get(args).args).iter().all(|arg| {
        tree.get(arg.item).value.is_ok_and(|value| {
            nodes_under(tree, value.node_id()).all(|node| match node {
                AnyId::LiteralExpr(_)
                | AnyId::StringLit(_)
                | AnyId::UnaryExpr(_)
                | AnyId::ParenExpr(_)
                | AnyId::ArrayLiteral(_)
                | AnyId::MapLiteral(_)
                | AnyId::MapEntry(_)
                | AnyId::BacktickString(_) => true,
                AnyId::PathExpr(id) => {
                    let path = tree.get(id);
                    path.segments.is_empty()
                        && matches!(
                            tree.token_text(tree.get(path.head).token.idx),
                            "true" | "false" | "null"
                        )
                }
                AnyId::Name(_) => true,
                _ => false,
            })
        })
    })
}
