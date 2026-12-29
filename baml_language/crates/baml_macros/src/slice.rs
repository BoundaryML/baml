//! The part of a package that its macros need.
//!
//! A macro is compiled before the rest of its package, since the rest can use
//! what the macro makes. So a macro can use only items that no macro changes.

use std::collections::{BTreeMap, HashMap, HashSet};

use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot,
    baml_compiler2_hir::{
        file_package::file_package,
        package::package_items,
        resolve::{ResolvedName, resolve_name_at},
    },
};
use baml_syntax::{
    nodes::{AnyId, AnyItem, AnyType, FileTree, FunctionDef, QuoteExpr},
    token::TokenKind,
    tree::{Id, NodeUnion},
};
use text_size::TextRange;

use crate::{
    comptime,
    read::{Reader, Target, nodes_under, nodes_where},
    text::blank,
};

/// The classes of `baml.ast` that a macro can be given.
const KINDS: [&str; 9] = [
    "Function",
    "Class",
    "Enum",
    "Interface",
    "Implements",
    "TypeAlias",
    "Let",
    "Test",
    "AssocType",
];

/// `namespace.name` of an item, from the root of its package.
pub(crate) type ItemPath = (Vec<Name>, Name);

#[derive(Debug, Clone)]
pub(crate) struct MacroDef {
    /// The classes of `baml.ast` that its first parameter takes.
    pub(crate) takes: Vec<String>,
}

/// The macros of one package.
#[derive(Debug, Clone, Default)]
pub(crate) struct Macros {
    pub(crate) by_path: BTreeMap<ItemPath, MacroDef>,
    /// The text of every file of the package with only the macros and what they
    /// use. Every byte is where it is in the file.
    pub(crate) texts: Vec<(SourceFile, String)>,
    /// What is wrong with the macros, at places in the files.
    pub(crate) errors: Vec<(SourceFile, TextRange, String)>,
}

struct Item {
    file: usize,
    path: Option<ItemPath>,
    declaration: AnyItem,
    has_macro: Option<String>,
}

pub(crate) fn macros_of(db: &ProjectDatabase, root: SourceRoot) -> Macros {
    let files = root.files(db);
    let mut macros = Macros::default();
    if !files
        .iter()
        .any(|file| file.text(db).contains("macro") && has_macro_function(db, *file))
    {
        return macros;
    }

    let package = Package::of(db, files);
    let Package {
        files,
        trees,
        items,
        ..
    } = &package;

    let mut kept: HashSet<usize> = HashSet::new();
    let mut pending: Vec<usize> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let AnyItem::Function(id) = item.declaration else {
            continue;
        };
        let tree = &trees[item.file];
        if tree.get(id).macro_kw.is_none() {
            continue;
        }
        kept.insert(index);
        pending.push(index);
        match takes(tree, id) {
            Ok(takes) => {
                if let Some(path) = &item.path {
                    macros.by_path.insert(path.clone(), MacroDef { takes });
                }
            }
            Err(message) => {
                let reader = Reader::new(tree);
                let node = tree.get(id);
                let range = match (node.params, node.name) {
                    (Ok(params), _) => reader.range(baml_syntax::tree::AnyNodeId::of(params)),
                    (_, Ok(name)) => reader.range(baml_syntax::tree::AnyNodeId::of(name)),
                    _ => reader.range(item.declaration.node_id()),
                };
                macros.errors.push((files[item.file], range, message));
            }
        }
    }

    macros
        .errors
        .extend(package.add_needed(db, &mut kept, pending));
    macros.texts = package.texts(db, &kept);
    macros
}

/// The declarations of a package.
struct Package<'a> {
    files: &'a [SourceFile],
    trees: Vec<std::sync::Arc<FileTree>>,
    items: Vec<Item>,
    by_path: HashMap<ItemPath, Vec<usize>>,
}

impl<'a> Package<'a> {
    fn of(db: &ProjectDatabase, files: &'a [SourceFile]) -> Self {
        let trees: Vec<_> = files
            .iter()
            .map(|file| baml_parser::typed_tree(db, *file))
            .collect();
        let mut items = Vec::new();
        let mut by_path: HashMap<ItemPath, Vec<usize>> = HashMap::new();
        for (index, (file, tree)) in files.iter().zip(&trees).enumerate() {
            let namespace = &file_package(db, *file).namespace_path;
            let reader = Reader::new(tree);
            let annotated = reader.annotated();
            for &item in tree.list(tree.get(tree.root()).items) {
                let range = reader.range(item.node_id());
                let path = item_name(tree, item).map(|name| (namespace.clone(), name));
                let has_macro = annotated
                    .iter()
                    .find(|target| range.contains_range(reader.target_range(**target)))
                    .and_then(|target| reader.macros_of(*target).first().copied())
                    .map(|attribute| {
                        reader
                            .text(reader.range(baml_syntax::tree::AnyNodeId::of(attribute)))
                            .to_string()
                    });
                if let Some(path) = &path {
                    by_path.entry(path.clone()).or_default().push(items.len());
                }
                items.push(Item {
                    file: index,
                    path,
                    declaration: item,
                    has_macro,
                });
            }
        }
        Self {
            files,
            trees,
            items,
            by_path,
        }
    }

    /// Adds what the items in `pending` use to `kept`, and what those use. The
    /// result is what is wrong with the uses.
    fn add_needed(
        &self,
        db: &ProjectDatabase,
        kept: &mut HashSet<usize>,
        mut pending: Vec<usize>,
    ) -> Vec<(SourceFile, TextRange, String)> {
        let mut errors = Vec::new();
        loop {
            while let Some(index) = pending.pop() {
                let item = &self.items[index];
                let file = self.files[item.file];
                let tree = &self.trees[item.file];
                for (path, range) in uses(db, file, tree, item.declaration) {
                    for &used in self.by_path.get(&path).into_iter().flatten() {
                        if let Some(attribute) = &self.items[used].has_macro {
                            let user = item
                                .path
                                .as_ref()
                                .map_or("a macro", |(_, name)| name.as_str());
                            errors.push((
                                file,
                                range,
                                format!(
                                    "`{user}` uses `{}`, which is changed by `{attribute}`",
                                    path.1
                                ),
                            ));
                        } else if kept.insert(used) {
                            pending.push(used);
                        }
                    }
                }
            }
            // `implements Check for Order` is needed when both of them are.
            for (index, item) in self.items.iter().enumerate() {
                let AnyItem::ImplementsFor(id) = item.declaration else {
                    continue;
                };
                if kept.contains(&index) || item.has_macro.is_some() {
                    continue;
                }
                let tree = &self.trees[item.file];
                let node = tree.get(id);
                let heads: Vec<ItemPath> = [node.target, node.self_ty]
                    .into_iter()
                    .flatten()
                    .flat_map(|ty| uses_under(db, self.files[item.file], tree, ty.node_id()))
                    .map(|(path, _)| path)
                    .collect();
                let is_kept = |path: &ItemPath| {
                    self.by_path
                        .get(path)
                        .is_some_and(|items| items.iter().all(|item| kept.contains(item)))
                };
                if !heads.is_empty() && heads.iter().all(is_kept) {
                    kept.insert(index);
                    pending.push(index);
                }
            }
            if pending.is_empty() {
                break;
            }
        }
        errors
    }

    /// The text of every file with only the items in `kept`. Every byte is where
    /// it is in the file.
    fn texts(&self, db: &ProjectDatabase, kept: &HashSet<usize>) -> Vec<(SourceFile, String)> {
        self.files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let tree = &self.trees[index];
                let reader = Reader::new(tree);
                let source = file.text(db);
                let mut text = blank(source);
                for item in kept
                    .iter()
                    .map(|item| &self.items[*item])
                    .filter(|item| item.file == index)
                {
                    let range =
                        std::ops::Range::<usize>::from(reader.range(item.declaration.node_id()));
                    text.replace_range(range.clone(), &source[range]);
                    if let AnyItem::Function(id) = item.declaration
                        && let Some(kw) = tree.get(id).macro_kw
                    {
                        // All of a macro runs at compile time.
                        let mut words = comptime::keywords(tree, item.declaration.node_id());
                        words.push(tree.tokens().range(kw.idx));
                        for range in words {
                            let range = std::ops::Range::<usize>::from(range);
                            text.replace_range(range.clone(), &" ".repeat(range.len()));
                        }
                    }
                }
                (*file, text)
            })
            .collect()
    }
}

/// The text of every file of `root` with only what the files `users` need, and
/// those files as they are.
pub(crate) fn needed_by(
    db: &ProjectDatabase,
    root: SourceRoot,
    users: &[SourceFile],
) -> Vec<(SourceFile, String)> {
    let package = Package::of(db, root.files(db));
    let pending: Vec<usize> = package
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| users.contains(&package.files[item.file]))
        .map(|(index, _)| index)
        .collect();
    let mut kept: HashSet<usize> = pending.iter().copied().collect();
    package.add_needed(db, &mut kept, pending);
    package.texts(db, &kept)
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

/// The classes of `baml.ast` that the first parameter of a macro takes.
fn takes(tree: &FileTree, id: Id<FunctionDef>) -> Result<Vec<String>, String> {
    let message = || {
        "the first parameter of a macro is what the macro goes on: `baml.ast.Function`, `baml.ast.Class`, \
         another declaration of `baml.ast`, or `baml.ast.Item` for any of them"
            .to_string()
    };
    let ty = tree
        .get(id)
        .params
        .ok()
        .and_then(|params| tree.list(tree.get(params).params).first().copied())
        .and_then(|param| tree.get(param.item).ascription)
        .and_then(|ascription| tree.get(ascription).ty.ok())
        .ok_or_else(message)?;
    let mut takes = Vec::new();
    let mut pending = vec![ty];
    while let Some(ty) = pending.pop() {
        match ty {
            AnyType::Union(id) => {
                let union = tree.get(id);
                pending.push(union.first);
                for arm in tree.list(union.arms.as_list()) {
                    pending.push(arm.ty.map_err(|_| message())?);
                }
            }
            AnyType::Paren(id) => pending.push(tree.get(id).inner.map_err(|_| message())?),
            AnyType::Path(id) => {
                let path = tree.get(id);
                let head = tree.token_text(tree.get(path.head).token.idx);
                let [namespace, name] = tree.list(path.segments) else {
                    return Err(message());
                };
                let text = |segment: &baml_syntax::nodes::PathSegment| {
                    let name = segment.name.map_err(|_| message())?;
                    Ok::<_, String>(tree.token_text(tree.get(name).token.idx))
                };
                match (head, text(namespace)?, text(name)?) {
                    ("baml", "ast", "Item") => takes.extend(KINDS.map(str::to_string)),
                    ("baml", "ast", name) if KINDS.contains(&name) => takes.push(name.to_string()),
                    _ => return Err(message()),
                }
            }
            _ => return Err(message()),
        }
    }
    Ok(takes)
}

/// The items of its own package that `item` can use, and where. Code in a
/// `quote` is not used by the macro, but by what the macro makes.
fn uses(
    db: &ProjectDatabase,
    file: SourceFile,
    tree: &FileTree,
    item: AnyItem,
) -> Vec<(ItemPath, TextRange)> {
    uses_under(db, file, tree, item.node_id())
}

fn uses_under(
    db: &ProjectDatabase,
    file: SourceFile,
    tree: &FileTree,
    node: baml_syntax::tree::AnyNodeId,
) -> Vec<(ItemPath, TextRange)> {
    let package = file_package(db, file);
    let items = package_items(db, package.root);
    let mut out = Vec::new();
    let use_name = |head: &Name, range: TextRange, out: &mut Vec<_>| {
        if matches!(
            resolve_name_at(db, file, range.start(), head),
            ResolvedName::Item(_)
        ) {
            out.push(((package.namespace_path.clone(), head.clone()), range));
        }
    };
    for node in nodes_where(tree, node, |id| !matches!(id, AnyId::QuoteExpr(_))) {
        if let AnyId::QuoteExpr(id) = node {
            for (name, range) in splices(tree, id) {
                use_name(&name, range, &mut out);
            }
            continue;
        }
        let Some(path) = path_of(tree, node) else {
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
            use_name(head, *range, &mut out);
        }
    }
    out
}

/// The variables that `quote { $a $b }` puts in the code: they are used by the
/// macro itself.
fn splices(tree: &FileTree, id: Id<QuoteExpr>) -> Vec<(Name, TextRange)> {
    let tokens = tree.tokens();
    let quote = Reader::new(tree).range(baml_syntax::tree::AnyNodeId::of(id));
    tokens
        .iter()
        .filter(|token| quote.contains_range(tokens.range(*token)))
        .filter_map(|token| {
            let name = tree.token_text(token).strip_prefix('$')?;
            // `f($trace = t)` has the label of an argument that every call takes.
            let is_label = name == "trace" && tokens.is_argument_label(token);
            (tokens.kind(token) == TokenKind::Word && !is_label)
                .then(|| (Name::new(name), tokens.range(token)))
        })
        .collect()
}

/// The names of a dotted path, with their places.
pub(crate) fn path_of(tree: &FileTree, node: AnyId) -> Option<Vec<(Name, TextRange)>> {
    let (head, segments) = match node {
        AnyId::PathExpr(id) => (tree.get(id).head, tree.get(id).segments),
        AnyId::PathType(id) => (tree.get(id).head, tree.get(id).segments),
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

/// The macros of `tree` that are still in it.
pub(crate) fn macro_ids(tree: &FileTree) -> Vec<Id<FunctionDef>> {
    tree.list(tree.get(tree.root()).items)
        .iter()
        .filter_map(|item| match item {
            AnyItem::Function(id) if tree.get(*id).macro_kw.is_some() => Some(*id),
            _ => None,
        })
        .collect()
}

/// The ranges of [`macro_ids`], whole.
pub(crate) fn macro_functions(tree: &FileTree) -> Vec<TextRange> {
    let reader = Reader::new(tree);
    macro_ids(tree)
        .into_iter()
        .map(|id| reader.target_range(Target::Item(AnyItem::Function(id))))
        .collect()
}

/// Whether the arguments of a macro are values that mean the same in any file.
pub(crate) fn are_constants(tree: &FileTree, args: Id<baml_syntax::nodes::ArgList>) -> bool {
    tree.list(tree.get(args).args).iter().all(|arg| {
        tree.get(arg.item).value.is_ok_and(|value| {
            nodes_under(tree, value.node_id())
                .into_iter()
                .all(|node| match node {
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
