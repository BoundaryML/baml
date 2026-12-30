//! The part of a package that its macros need.
//!
//! A macro is compiled before the rest of its package, since the rest can use
//! what the macro makes. So a macro can use only items that no macro changes.
//!
//! The Rust of a package is one crate, which can use what macros make. So the macros
//! that need it are compiled after the others have run.

use std::{
    cell::OnceCell,
    collections::{BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot,
    baml_compiler2_hir::{
        file_package::file_package,
        package::package_items,
        resolve::{ResolvedName, resolve_name_at},
    },
    baml_compiler2_hir_ty::package_interface::mounted_macros,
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
    pub(crate) errors: Vec<Error>,
}

type Error = (SourceFile, TextRange, String);

/// Which macros of a package to compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Stage {
    WithoutRust,
    WithRust,
}

/// The macros of a package that has only its interface. They are compiled already.
pub(crate) fn macros_of_mounted(db: &ProjectDatabase, root: SourceRoot) -> Option<Macros> {
    Some(Macros {
        paths: mounted_macros(db, root)?.into_iter().collect(),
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

    let graph = Graph::new(db, files);
    let any_rust = graph.items.iter().any(|item| item.is_rust);
    let mut of_stage = Vec::new();
    for (index, item) in graph.items.iter().enumerate() {
        if !is_macro(&graph.trees[item.file], item.declaration) {
            continue;
        }
        macros.paths.extend(item.path.clone());
        let with_rust = any_rust && graph.reaches_rust(index);
        if with_rust {
            macros.with_rust.extend(item.path.clone());
        }
        if with_rust == (stage == Stage::WithRust) {
            of_stage.push(index);
        }
    }

    let mut kept = graph.kept_with(of_stage);
    if stage == Stage::WithRust {
        let (more, errors) = graph.rust_crate(&kept);
        macros.errors = errors;
        kept = graph.kept_with(kept.into_iter().chain(more).collect());
    }
    macros.errors.extend(graph.uses_of_changed(&kept));
    macros.texts = (files.iter().enumerate())
        .map(|(index, file)| (*file, graph.text_of(index, &kept)))
        .collect();
    macros
}

/// The items of a package and which of them each uses. An item is its index here.
struct Graph<'a> {
    db: &'a ProjectDatabase,
    files: &'a [SourceFile],
    trees: Vec<Arc<FileTree>>,
    items: Vec<Item>,
    by_path: HashMap<ItemPath, Vec<usize>>,
    impls: Vec<Impl>,
}

struct Item {
    file: usize,
    path: Option<ItemPath>,
    declaration: AnyItem,
    /// The first `#[...]` on it or in it.
    changed_by: Option<String>,
    is_rust: bool,
    /// See [`Graph::uses`].
    uses: OnceCell<Vec<Use>>,
}

struct Use {
    item: usize,
    range: TextRange,
}

/// An `implements Check for Order`. It can be used without a name, so it belongs to
/// whatever has `Order`.
struct Impl {
    item: usize,
    /// What `Check` and `Order` are made of. An alias stands for its definition.
    interface: BTreeSet<usize>,
    self_ty: BTreeSet<usize>,
}

impl<'a> Graph<'a> {
    fn new(db: &'a ProjectDatabase, files: &'a [SourceFile]) -> Self {
        let mut graph = Self {
            db,
            files,
            trees: (files.iter())
                .map(|file| baml_parser::typed_tree(db, *file))
                .collect(),
            items: Vec::new(),
            by_path: HashMap::new(),
            impls: Vec::new(),
        };
        for (index, (file, tree)) in files.iter().zip(&graph.trees).enumerate() {
            let namespace = file_package(db, *file).namespace_path;
            let reader = Reader::new(tree);
            for &item in tree.list(tree.get(tree.root()).items) {
                let path = item_name(tree, item).map(|name| (namespace.clone(), name));
                if let Some(path) = &path {
                    let same = graph.by_path.entry(path.clone()).or_default();
                    same.push(graph.items.len());
                }
                let changed_by = reader
                    .annotated(item.node_id())
                    .first()
                    .map(|one| reader.text(reader.range_of(one.attribute)).to_string());
                graph.items.push(Item {
                    file: index,
                    path,
                    declaration: item,
                    changed_by,
                    is_rust: is_rust(tree, item),
                    uses: OnceCell::new(),
                });
            }
        }
        graph.impls = (graph.items.iter().enumerate())
            .filter_map(|(index, item)| {
                let AnyItem::ImplementsFor(id) = item.declaration else {
                    return None;
                };
                let node = graph.trees[item.file].get(id);
                Some(Impl {
                    item: index,
                    interface: graph.made_of(item.file, node.target.ok()?),
                    self_ty: graph.made_of(item.file, node.self_ty.ok()?),
                })
            })
            .collect();
        graph
    }

    fn uses_under(&self, file: usize, node: AnyNodeId) -> Vec<Use> {
        uses_under(self.db, self.files[file], &self.trees[file], node)
            .into_iter()
            .flat_map(|(path, range)| {
                let items = self.by_path.get(&path).into_iter().flatten();
                items.map(move |&item| Use { item, range })
            })
            .collect()
    }

    /// What an item uses, and where in it.
    fn uses(&self, index: usize) -> &[Use] {
        let item = &self.items[index];
        (item.uses).get_or_init(|| self.uses_under(item.file, item.declaration.node_id()))
    }

    fn used_by(&self, index: usize) -> Vec<usize> {
        self.uses(index).iter().map(|one| one.item).collect()
    }

    fn made_of(&self, file: usize, ty: AnyType) -> BTreeSet<usize> {
        let is_alias =
            |index: usize| matches!(self.items[index].declaration, AnyItem::TypeAlias(_));
        let named = self.uses_under(file, ty.node_id());
        let mut found = BTreeSet::new();
        reach(&mut found, named.iter().map(|one| one.item), |index| {
            if is_alias(index) {
                self.used_by(index)
            } else {
                Vec::new()
            }
        });
        found.retain(|index| !is_alias(*index));
        found
    }

    /// `from` and what `next` leads to, with what `add` says to add for each
    /// `implements` whose type is there. That is the `implements` itself, and maybe
    /// more, or nothing.
    fn reach_with_impls(
        &self,
        from: Vec<usize>,
        next: impl Fn(usize) -> Vec<usize>,
        add: impl Fn(&Impl, &BTreeSet<usize>) -> Vec<usize>,
    ) -> BTreeSet<usize> {
        let mut reached = BTreeSet::new();
        let mut more = from;
        while !more.is_empty() {
            reach(&mut reached, more, &next);
            more = (self.impls.iter())
                .filter(|one| !reached.contains(&one.item) && one.self_ty.is_subset(&reached))
                .flat_map(|one| add(one, &reached))
                .collect();
        }
        reached
    }

    fn reaches_rust(&self, index: usize) -> bool {
        self.reach_with_impls(
            vec![index],
            |index| self.used_by(index),
            |one, _| vec![one.item],
        )
        .into_iter()
        .any(|index| self.items[index].is_rust)
    }

    /// `from` and what has to be compiled with it, as far as no macro changes that.
    fn kept_with(&self, from: Vec<usize>) -> BTreeSet<usize> {
        let is_changed = |index: usize| self.items[index].changed_by.is_some();
        self.reach_with_impls(
            from,
            |index| {
                let mut used = self.used_by(index);
                used.retain(|index| !is_changed(*index));
                used
            },
            // One that needs a macro is left out, unless the macros know its interface
            // too: then they would do something else without it.
            |one, kept| match self.without_macros(one.item) {
                Some(needed) => needed.into_iter().collect(),
                None if !is_changed(one.item) && one.interface.is_subset(kept) => vec![one.item],
                None => Vec::new(),
            },
        )
    }

    /// An item and all that it uses, or nothing if some of that needs a macro.
    fn without_macros(&self, index: usize) -> Option<BTreeSet<usize>> {
        let mut needed = BTreeSet::new();
        reach(&mut needed, [index], |index| self.used_by(index));
        let needs_macro = |index: &usize| {
            let item = &self.items[*index];
            let node = item.declaration.node_id();
            item.changed_by.is_some()
                || has_unknown_type(self.db, self.files[item.file], &self.trees[item.file], node)
        };
        (!needed.iter().any(needs_macro)).then_some(needed)
    }

    /// What the Rust of the package needs besides `kept`, and what is wrong with that.
    /// It has every `rust` function, and can use every type.
    fn rust_crate(&self, kept: &BTreeSet<usize>) -> (Vec<usize>, Vec<Error>) {
        let mut more = Vec::new();
        let mut errors = Vec::new();
        for (index, item) in self.items.iter().enumerate() {
            let is_type = matches!(
                item.declaration,
                AnyItem::Class(_)
                    | AnyItem::Enum(_)
                    | AnyItem::Interface(_)
                    | AnyItem::TypeAlias(_)
            );
            if !is_type && !item.is_rust {
                continue;
            }
            if let Some(needed) = self.without_macros(index) {
                more.extend(needed);
            } else if item.is_rust && !kept.contains(&index) {
                let message = "this uses what a macro makes that needs the Rust of this \
                               package, so neither can be compiled first";
                errors.push(self.error(index, self.range(index), message.to_string()));
            }
        }
        (more, errors)
    }

    /// The errors for what `kept` needs that a macro changes.
    fn uses_of_changed(&self, kept: &BTreeSet<usize>) -> Vec<Error> {
        let message = |user: &str, used: &str, by: &str| {
            format!("`{user}` uses `{used}`, which is changed by `{by}`")
        };
        let name = |index: usize| {
            let path = self.items[index].path.as_ref();
            path.map_or("a macro", |(_, name)| name.as_str())
        };
        let mut errors = Vec::new();
        for &index in kept {
            for one in self.uses(index) {
                if let Some(by) = &self.items[one.item].changed_by {
                    let message = message(name(index), name(one.item), by);
                    errors.push(self.error(index, one.range, message));
                }
            }
        }
        for one in &self.impls {
            if let Some(by) = &self.items[one.item].changed_by
                && one.self_ty.is_subset(kept)
                && one.interface.is_subset(kept)
            {
                let message = message("a macro", "this", by);
                errors.push(self.error(one.item, self.range(one.item), message));
            }
        }
        errors
    }

    fn range(&self, index: usize) -> TextRange {
        let item = &self.items[index];
        Reader::new(&self.trees[item.file]).range(item.declaration.node_id())
    }

    /// An error at `range` of the file that an item is in.
    fn error(&self, index: usize, range: TextRange, message: String) -> Error {
        (self.files[self.items[index].file], range, message)
    }

    /// The text of a file with only what is in `kept`.
    fn text_of(&self, file: usize, kept: &BTreeSet<usize>) -> String {
        let tree = &self.trees[file];
        let mut source = self.files[file].text(self.db).clone();
        // Those on a macro itself, which are wrong and reported where they are.
        for id in tree.arenas().ids::<MacroAttribute>() {
            blank(&mut source, Reader::new(tree).range_of(id));
        }
        // Code that is left out leaves nothing but its line breaks, so that
        // changes to it do not make another program.
        let mut text = String::new();
        let mut done = 0;
        // The items of a file are in source order.
        for &index in (kept.iter()).filter(|index| self.items[**index].file == file) {
            let range = std::ops::Range::<usize>::from(self.range(index));
            text.extend(source[done..range.start].matches('\n'));
            text.push_str(&source[range.clone()]);
            done = range.end;
        }
        text
    }
}

/// Adds `from` and all that `next` leads to from there to `reached`.
fn reach(
    reached: &mut BTreeSet<usize>,
    from: impl IntoIterator<Item = usize>,
    next: impl Fn(usize) -> Vec<usize>,
) {
    let mut open: Vec<usize> = from.into_iter().collect();
    while let Some(index) = open.pop() {
        if reached.insert(index) {
            open.extend(next(index));
        }
    }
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
        .any(|item| is_macro(&tree, *item))
}

fn is_macro(tree: &FileTree, item: AnyItem) -> bool {
    matches!(item, AnyItem::Function(id) if tree.get(id).macro_kw.is_some())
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
