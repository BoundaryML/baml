//! Finds the functions, the `comptime` code and the calls of a program.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use baml_compiler2_ast::Expr;
use baml_db::{
    Name, ProjectDatabase, SourceFile,
    baml_compiler2_hir::{
        body::{BodyOwnerId, body, body_source_map, file_body_owners},
        contributions::Definition,
        item_data::{file_classes, file_enums, function_source_map, interface_source_map},
        loc::{DeclRef, FunctionLoc},
        package::package_items,
        resolve::{ResolvedName, resolve_name_at, resolve_path_at},
    },
    baml_compiler2_hir_ty::infer::infer_body,
};
use baml_syntax::{
    index::TreeIndex,
    nodes::{
        AnyClassMember, AnyFunctionBody, AnyId, AnyImplMember, AnyInterfaceMember, AnyItem,
        AnyType, AnyTypeArg, FileTree, FunctionDef, GenericParamList,
    },
    tree::{AnyNodeId, Id, List, NodeUnion},
};
use baml_type::{Ty, contains_error, contains_ty_where};
use text_size::{TextRange, TextSize};

use crate::{
    comptime::{STUB, generate::builtin, mentions},
    read::{Reader, nodes_under, nodes_where},
    slice::path_of,
};

/// What a function is declared in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Owner {
    File,
    Class,
    Implementation,
    /// The interface with this key.
    Interface(String),
}

#[derive(Debug, Clone)]
pub(super) struct Function {
    pub(super) file: SourceFile,
    pub(super) id: Id<FunctionDef>,
    /// The same in every round, and no other function has it.
    pub(super) key: String,
    pub(super) name: String,
    pub(super) name_range: TextRange,
    /// The function without its documentation.
    pub(super) range: TextRange,
    pub(super) body: Option<TextRange>,
    pub(super) owner: Owner,
    pub(super) self_type: Option<String>,
    pub(super) generics: Vec<String>,
    pub(super) generics_range: Option<TextRange>,
    /// The type parameters of what it is declared in.
    pub(super) open_types: Vec<String>,
    pub(super) has_comptime: bool,
}

/// `implements Check { … }` in a class, or `implements Check for Order { … }`.
#[derive(Debug, Clone)]
pub(super) struct Implementation {
    pub(super) file: SourceFile,
    /// The key of the interface.
    pub(super) interface: String,
    /// The types for the type parameters of the interface.
    pub(super) types: HashMap<String, String>,
    pub(super) self_type: Option<String>,
    pub(super) methods: HashSet<String>,
    /// The name of the interface here.
    pub(super) target: TextRange,
    /// Where another method goes.
    pub(super) end: TextSize,
}

/// A top-level `let` or a test with `comptime` code.
#[derive(Debug, Clone)]
pub(super) struct Item {
    pub(super) file: SourceFile,
    pub(super) node: AnyNodeId,
    pub(super) range: TextRange,
    /// The body of a test.
    pub(super) body: Option<TextRange>,
    /// Each `comptime`. The code of a `let` has the same type without it.
    pub(super) keywords: Vec<TextRange>,
}

impl Item {
    /// What has to change for the item to be there without `comptime` code.
    pub(super) fn without_comptime(&self) -> Vec<(TextRange, &'static str)> {
        match self.body {
            Some(body) => vec![(body, "{}")],
            None => self.keywords.iter().map(|range| (*range, "")).collect(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Files {
    pub(super) trees: HashMap<SourceFile, (Arc<FileTree>, Arc<TreeIndex>)>,
    pub(super) functions: Vec<Function>,
    pub(super) implementations: Vec<Implementation>,
    pub(super) others: Vec<Item>,
}

pub(super) fn scan(db: &ProjectDatabase, sources: &[SourceFile]) -> Files {
    let mut files = Files::default();
    for &file in sources {
        let tree = baml_parser::typed_tree(db, file);
        let index = baml_parser::tree_index(db, file);
        files.trees.insert(file, (tree, index));
    }
    for &file in sources {
        let tree = files.trees[&file].0.clone();
        Scanner {
            db,
            file,
            tree: &tree,
            has_comptime: mentions(tree.text()),
            files: &mut files,
        }
        .items();
    }
    files
}

struct Scanner<'a> {
    db: &'a ProjectDatabase,
    file: SourceFile,
    tree: &'a FileTree,
    has_comptime: bool,
    files: &'a mut Files,
}

impl Scanner<'_> {
    fn range(&self, node: AnyNodeId) -> TextRange {
        Reader::new(self.tree).range(node)
    }

    fn name(&self, name: Id<baml_syntax::nodes::Name>) -> String {
        self.tree
            .token_text(self.tree.get(name).token.idx)
            .to_string()
    }

    fn items(&mut self) {
        for &item in self.tree.list(self.tree.get(self.tree.root()).items) {
            match item {
                AnyItem::Function(id) => self.function(id, &Owner::File, "", None, None),
                AnyItem::Class(id) => {
                    let node = self.tree.get(id);
                    let Ok(name) = node.name else { continue };
                    let name = self.name(name);
                    let self_type = node.generics.is_none().then(|| name.clone());
                    for &member in self.tree.list(node.members) {
                        match member {
                            AnyClassMember::Method(id) => self.function(
                                id,
                                &Owner::Class,
                                &name,
                                node.generics,
                                self_type.clone(),
                            ),
                            AnyClassMember::Implements(id) => {
                                let block = self.tree.get(id);
                                self.implementation(
                                    block.target.ok(),
                                    block.members,
                                    block.r.ok().map(|token| token.idx),
                                    self_type.clone(),
                                    &name,
                                    node.generics,
                                );
                            }
                            AnyClassMember::Field(_) | AnyClassMember::Bogus(_) => {}
                        }
                    }
                }
                AnyItem::ImplementsFor(id) => {
                    let node = self.tree.get(id);
                    let Ok(self_type) = node.self_ty else {
                        continue;
                    };
                    let text = Reader::new(self.tree)
                        .text(self.range(self_type.node_id()))
                        .to_string();
                    self.implementation(
                        node.target.ok(),
                        node.members,
                        node.r.ok().map(|token| token.idx),
                        node.generics.is_none().then(|| text.clone()),
                        &text,
                        node.generics,
                    );
                }
                AnyItem::Interface(id) => {
                    let node = self.tree.get(id);
                    let Ok(name) = node.name else { continue };
                    let name = self.name(name);
                    let owner = Owner::Interface(self.key(&name));
                    for &member in self.tree.list(node.members) {
                        if let AnyInterfaceMember::Method(id) = member {
                            self.function(id, &owner, &name, node.generics, None);
                        }
                    }
                }
                AnyItem::Let(id) => {
                    let statement = self.tree.get(id).stmt;
                    self.other(AnyNodeId::of(statement), None);
                }
                AnyItem::Test(id) => {
                    if let Ok(body) = self.tree.get(id).body {
                        self.other(AnyNodeId::of(id), Some(AnyNodeId::of(body)));
                    }
                }
                AnyItem::TypeAlias(_)
                | AnyItem::Enum(_)
                | AnyItem::TypeBinding(_)
                | AnyItem::Bogus(_) => {}
            }
        }
    }

    fn other(&mut self, node: AnyNodeId, body: Option<AnyNodeId>) {
        if self.has_comptime && has_comptime(self.tree, node) {
            self.files.others.push(Item {
                file: self.file,
                node,
                range: self.range(node),
                body: body.map(|body| self.range(body)),
                keywords: keywords(self.tree, node),
            });
        }
    }

    /// A name for the item `path` of this file that no other item has.
    fn key(&self, path: &str) -> String {
        format!("{:?} {path}", self.file.file_id(self.db))
    }

    fn generics(&self, list: Option<Id<GenericParamList>>) -> Vec<String> {
        let Some(list) = list else { return vec![] };
        self.tree
            .list(self.tree.get(list).params)
            .iter()
            .map(|param| self.name(self.tree.get(param.item).name))
            .collect()
    }

    fn function(
        &mut self,
        id: Id<FunctionDef>,
        owner: &Owner,
        path: &str,
        open_types: Option<Id<GenericParamList>>,
        self_type: Option<String>,
    ) {
        let node = self.tree.get(id);
        let Ok(name) = node.name else { return };
        let body = match node.body {
            Some(Ok(AnyFunctionBody::Expr(body))) => Some(self.range(AnyNodeId::of(body))),
            _ => None,
        };
        let tokens = self.tree.tokens();
        let start = [
            node.inline_kw.map(|kw| kw.idx),
            node.modifier.map(|kw| kw.idx),
            Some(node.kw.idx),
        ]
        .into_iter()
        .flatten()
        .map(|token| tokens.range(token).start())
        .min()
        .unwrap_or_default();
        let node_id = AnyNodeId::of(id);
        self.files.functions.push(Function {
            file: self.file,
            id,
            key: self.key(&format!("{path}.{}", self.name(name))),
            name: self.name(name),
            name_range: self.range(AnyNodeId::of(name)),
            range: TextRange::new(start, self.range(node_id).end()),
            body,
            owner: owner.clone(),
            self_type,
            generics: self.generics(node.generics),
            generics_range: node.generics.map(|list| self.range(AnyNodeId::of(list))),
            open_types: self.generics(open_types),
            has_comptime: self.has_comptime
                && node.macro_kw.is_none()
                && body.is_some()
                && has_comptime(self.tree, node_id),
        });
    }

    fn implementation(
        &mut self,
        target: Option<AnyType>,
        members: List<AnyImplMember>,
        end: Option<baml_syntax::token::TokenIdx>,
        self_type: Option<String>,
        path: &str,
        open_types: Option<Id<GenericParamList>>,
    ) {
        let (Some(target), Some(end)) = (target, end) else {
            return;
        };
        let target_range = self.range(target.node_id());
        let interface_text = Reader::new(self.tree).text(target_range);
        let path = format!("{path}: {interface_text}");
        let mut methods = HashSet::new();
        for &member in self.tree.list(members) {
            if let AnyImplMember::Method(id) = member {
                if let Ok(name) = self.tree.get(id).name {
                    methods.insert(self.name(name));
                }
                self.function(
                    id,
                    &Owner::Implementation,
                    &path,
                    open_types,
                    self_type.clone(),
                );
            }
        }
        let AnyType::Path(id) = target else { return };
        let Some((interface, generics)) = self.interface(id) else {
            return;
        };
        let types = self
            .tree
            .get(id)
            .args
            .map(|args| self.tree.list(self.tree.get(args).args))
            .into_iter()
            .flatten()
            .filter_map(|arg| match arg.item {
                AnyTypeArg::Type(ty) => Some(
                    Reader::new(self.tree)
                        .text(self.range(ty.node_id()))
                        .to_string(),
                ),
                AnyTypeArg::Binding(_) | AnyTypeArg::Bogus(_) => None,
            });
        let implementation = Implementation {
            file: self.file,
            interface,
            types: generics.into_iter().zip(types).collect(),
            self_type,
            methods,
            target: target_range,
            end: self.tree.tokens().range(end).start(),
        };
        self.files.implementations.push(implementation);
    }

    /// The key of the interface that `path` names, and its type parameters.
    fn interface(&self, path: Id<baml_syntax::nodes::PathType>) -> Option<(String, Vec<String>)> {
        let path = path_of(self.tree, AnyId::PathType(path))?;
        let at = path[0].1.start();
        let names: Vec<Name> = path.into_iter().map(|(name, _)| name).collect();
        let (ResolvedName::Item(Definition::Interface(interface))
        | ResolvedName::Builtin(Definition::Interface(interface))) =
            resolve_path_at(self.db, self.file, at, &names, None)
        else {
            return None;
        };
        let file = interface.file(self.db);
        let (tree, _) = self.files.trees.get(&file)?;
        let at = interface_source_map(self.db, interface).name_span.start();
        let id = tree
            .list(tree.get(tree.root()).items)
            .iter()
            .find_map(|item| match item {
                AnyItem::Interface(id) => {
                    let name = tree.get(*id).name.ok()?;
                    let range = tree.tokens().range(tree.get(name).token.idx);
                    (range.start() == at).then_some(*id)
                }
                _ => None,
            })?;
        let there = Scanner {
            db: self.db,
            file,
            tree,
            has_comptime: false,
            files: &mut Files::default(),
        };
        let name = there.name(tree.get(id).name.ok()?);
        Some((there.key(&name), there.generics(tree.get(id).generics)))
    }
}

/// The code in a `quote` runs where a macro puts it, and not here.
fn outside_quotes(tree: &FileTree, node: AnyNodeId) -> Vec<AnyId> {
    nodes_where(tree, node, |node| !matches!(node, AnyId::QuoteExpr(_)))
}

/// `text` for a program that is compiled before any `comptime` code runs, with
/// every byte outside that code where it was. A function that has some stops
/// with a message that says so.
pub(crate) fn without_comptime(text: &str) -> Option<String> {
    if !mentions(text) {
        return None;
    }
    let tree = baml_parser::parse(text).tree;
    let mut new = text.to_string();
    for (range, with) in stubs(&tree, &[]) {
        let blank = " ".repeat(usize::from(range.len()) - with.len());
        new.replace_range(
            std::ops::Range::<usize>::from(range),
            &format!("{with}{blank}"),
        );
    }
    Some(new)
}

/// What has to change for `tree` to have no `comptime` code, in order. Each
/// change is no longer than what it replaces. A function with one of `errors` in
/// it keeps its body.
pub(super) fn stubs(tree: &FileTree, errors: &[TextRange]) -> Vec<(TextRange, &'static str)> {
    let mut stubs: Vec<(TextRange, &'static str)> = Vec::new();
    for node in outside_quotes(tree, tree.root_id()) {
        let AnyId::FunctionDef(id) = node else {
            continue;
        };
        let Some(Ok(AnyFunctionBody::Expr(body))) = tree.get(id).body else {
            continue;
        };
        let body = AnyNodeId::of(body);
        let range = Reader::new(tree).range(body);
        let is_kept = usize::from(range.len()) < STUB.len()
            || errors.iter().any(|error| range.contains_range(*error))
            || stubs.iter().any(|(other, _)| other.contains_range(range));
        if !is_kept && has_comptime(tree, body) {
            stubs.push((range, STUB));
        }
    }
    for range in keywords(tree, tree.root_id()) {
        if !stubs.iter().any(|(other, _)| other.contains_range(range)) {
            stubs.push((range, ""));
        }
    }
    stubs.sort_by_key(|(range, _)| range.start());
    stubs
}

/// Each `comptime` in `node`.
pub(crate) fn keywords(tree: &FileTree, node: AnyNodeId) -> Vec<TextRange> {
    let mut keywords: Vec<TextRange> = outside_quotes(tree, node)
        .into_iter()
        .filter_map(|node| match node {
            AnyId::ComptimeExpr(id) => Some(tree.get(id).kw.idx),
            AnyId::ComptimeStmt(id) => Some(tree.get(id).kw.idx),
            _ => None,
        })
        .map(|token| tree.tokens().range(token))
        .collect();
    keywords.sort_by_key(|range| range.start());
    keywords
}

fn has_comptime(tree: &FileTree, node: AnyNodeId) -> bool {
    outside_quotes(tree, node)
        .into_iter()
        .any(|node| match node {
            AnyId::ComptimeExpr(_) | AnyId::ComptimeStmt(_) => true,
            AnyId::CallExpr(id) => builtin(tree, id).is_some(),
            _ => false,
        })
}

/// A type that a function is called with.
#[derive(Debug, Clone)]
pub(super) enum Argument {
    Type(Ty),
    /// It has this type parameter in it.
    Open(String),
    Unknown,
    Error,
}

/// A call, or another use, of a function of the user.
#[derive(Debug, Clone)]
pub(super) struct CallSite {
    pub(super) file: SourceFile,
    /// The function with the call, by its place in [`Files::functions`].
    pub(super) owner: Option<usize>,
    pub(super) callee: usize,
    /// The name of the function in the call.
    pub(super) name: TextRange,
    /// The `<Order>` of the call.
    pub(super) arguments: Option<TextRange>,
    pub(super) types: Vec<Argument>,
    /// Whether it is no call: `let f = to_map;`.
    pub(super) is_value: bool,
}

/// The calls in `sources` of the functions of the user, without those in
/// functions whose `comptime` code did not run.
pub(super) fn calls(db: &ProjectDatabase, files: &Files, sources: &[SourceFile]) -> Vec<CallSite> {
    let by_place: HashMap<(SourceFile, TextSize), usize> = files
        .functions
        .iter()
        .enumerate()
        .map(|(index, function)| ((function.file, function.name_range.start()), index))
        .collect();
    let of = |function: FunctionLoc| {
        let at = function_source_map(db, function).name_span.start();
        by_place.get(&(function.file(db), at)).copied()
    };
    // Only a program that has such a function needs its types.
    if !files.functions.iter().any(|function| function.has_comptime) {
        return vec![];
    }
    let mut calls = Vec::new();
    for &file in sources {
        let first = calls.len();
        let own;
        let (tree, index) = match files.trees.get(&file) {
            Some((tree, index)) => (tree, index),
            None => {
                own = (
                    baml_parser::typed_tree(db, file),
                    baml_parser::tree_index(db, file),
                );
                (&own.0, &own.1)
            }
        };
        let skipped: Vec<TextRange> = files
            .functions
            .iter()
            .filter(|function| function.file == file && function.has_comptime)
            .map(|function| function.range)
            .chain(
                files
                    .others
                    .iter()
                    .filter(|item| item.file == file)
                    .map(|item| item.range),
            )
            .collect();
        let is_skipped =
            |range: TextRange| skipped.iter().any(|skipped| skipped.contains_range(range));

        let mut owners = Vec::new();
        for owner in file_body_owners(db, file) {
            owners.push(owner);
            if let BodyOwnerId::Function(function) = owner {
                owners.push(BodyOwnerId::ParameterDefaults(function));
            }
        }
        owners.extend(
            file_classes(db, file)
                .iter()
                .map(|class| BodyOwnerId::ClassTags(*class)),
        );
        owners.extend(
            file_enums(db, file)
                .iter()
                .map(|enumeration| BodyOwnerId::EnumTags(*enumeration)),
        );
        let mut called: HashSet<TextSize> = HashSet::new();
        for body_owner in owners {
            let own_function = match body_owner {
                BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
                    of(function)
                }
                _ => None,
            };
            if own_function.is_some_and(|index| files.functions[index].has_comptime) {
                continue;
            }
            let Some(source_map) = body_source_map(db, body_owner) else {
                continue;
            };
            let owner_body = body(db, body_owner);
            let Some(expressions) = owner_body.expr_body() else {
                continue;
            };
            let inferred = infer_body(db, body_owner);
            for (&call, plan) in &inferred.call_plans {
                let (Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. }) =
                    &expressions.exprs[call]
                else {
                    continue;
                };
                let callee = match &expressions.exprs[*callee] {
                    Expr::GenericApply { base, .. } => *base,
                    _ => *callee,
                };
                let name = source_map
                    .path_segment_spans
                    .get(&callee)
                    .and_then(|spans| spans.last().copied())
                    .or_else(|| source_map.member_access_member_spans.get(&callee).copied())
                    .unwrap_or(source_map.expr_span(callee));
                if is_skipped(name) {
                    continue;
                }
                let resolved = inferred
                    .callee_resolution(callee)
                    .and_then(|resolution| resolution.callable(db));
                let function = match resolved {
                    Some(DeclRef::Source(function)) => Some(function),
                    Some(DeclRef::External(_)) => None,
                    None => named_function(db, file, tree, name),
                };
                let Some(target) = function.and_then(of) else {
                    continue;
                };
                called.insert(name.start());
                calls.push(CallSite {
                    file,
                    owner: own_function,
                    callee: target,
                    name,
                    arguments: written_types(tree, index, name),
                    types: plan
                        .type_args
                        .get(plan.own_offset..)
                        .unwrap_or_default()
                        .iter()
                        .map(argument)
                        .collect(),
                    is_value: false,
                });
            }
        }
        // `let f = to_map;` has no call to know the type from.
        for node in nodes_under(tree, tree.root_id()) {
            let AnyId::PathExpr(_) = node else { continue };
            let Some(path) = path_of(tree, node) else {
                continue;
            };
            let (first, last) = (path[0].1, path[path.len() - 1].1);
            if called.contains(&last.start()) || is_skipped(last) {
                continue;
            }
            let names: Vec<Name> = path.into_iter().map(|(name, _)| name).collect();
            let (ResolvedName::Item(Definition::Function(function))
            | ResolvedName::Builtin(Definition::Function(function))) =
                resolve_path_at(db, file, first.start(), &names, None)
            else {
                continue;
            };
            if let Some(callee) = of(function) {
                calls.push(CallSite {
                    file,
                    owner: None,
                    callee,
                    name: last,
                    arguments: None,
                    types: vec![],
                    is_value: true,
                });
            }
        }
        calls[first..].sort_by_key(|call: &CallSite| call.name.start());
    }
    calls
}

fn argument(ty: &Ty) -> Argument {
    if contains_error(ty) {
        return Argument::Error;
    }
    if matches!(ty, Ty::Unknown) {
        return Argument::Unknown;
    }
    let open = std::cell::RefCell::new(None);
    contains_ty_where(ty, &|ty| {
        if let Ty::TypeVar(param) = ty {
            open.replace(Some(param.name().to_string()));
            return true;
        }
        false
    });
    match open.into_inner() {
        Some(name) => Argument::Open(name),
        None => Argument::Type(ty.clone()),
    }
}

/// The function that the bare name at `range` is.
fn named_function<'db>(
    db: &'db ProjectDatabase,
    file: SourceFile,
    tree: &FileTree,
    range: TextRange,
) -> Option<FunctionLoc<'db>> {
    let name = Name::new(&tree.text()[range]);
    match resolve_name_at(db, file, range.start(), &name) {
        ResolvedName::Item(Definition::Function(function)) => Some(function),
        _ => None,
    }
}

/// The `<Order>` after the name at `range`.
fn written_types(tree: &FileTree, index: &TreeIndex, range: TextRange) -> Option<TextRange> {
    let node = index.covering_node(tree, range);
    index
        .ancestors(node)
        .take(4)
        .find_map(|node| match node.typed() {
            AnyId::GenericApplyExpr(id) => {
                let args = Reader::new(tree).range(AnyNodeId::of(tree.get(id).args));
                (args.start() >= range.end()
                    && tree.text()[TextRange::new(range.end(), args.start())]
                        .trim()
                        .is_empty())
                .then_some(args)
            }
            _ => None,
        })
}

/// The path that ends with the name at `range`.
pub(super) fn whole_path(files: &Files, file: SourceFile, range: TextRange) -> TextRange {
    let (tree, index) = &files.trees[&file];
    let node = index.covering_node(tree, range);
    index
        .ancestors(node)
        .find_map(|node| match node.typed() {
            AnyId::PathExpr(_) => Some(Reader::new(tree).range(node)),
            _ => None,
        })
        .unwrap_or(range)
}

/// Why a use of a function that is copied cannot be changed to use a copy.
pub(super) fn misuse(files: &Files, call: &CallSite, templates: &HashSet<usize>) -> Option<String> {
    if !templates.contains(&call.callee) {
        return None;
    }
    let function = &files.functions[call.callee];
    let name = &function.name;
    if call.is_value {
        return Some(format!(
            "`{name}` can only be called: it has `comptime` code, so it is another function for \
             every type"
        ));
    }
    match function.owner {
        Owner::File | Owner::Class => None,
        Owner::Implementation | Owner::Interface(_) => Some(format!(
            "`{name}` is a method of an interface with a type parameter of its own, which cannot \
             have `comptime` code yet"
        )),
    }
}

/// The calls of `_Output.value` in the evaluator in `file`, with the type of the
/// value of each.
pub(super) fn value_types(db: &ProjectDatabase, file: SourceFile) -> Vec<(TextRange, Ty)> {
    let mut types = Vec::new();
    for owner in file_body_owners(db, file) {
        let Some(source_map) = body_source_map(db, owner) else {
            continue;
        };
        let owner_body = body(db, owner);
        let Some(expressions) = owner_body.expr_body() else {
            continue;
        };
        for (&call, plan) in &infer_body(db, owner).call_plans {
            if let Expr::Call { callee, .. } = &expressions.exprs[call]
                && let Expr::Path(path) = &expressions.exprs[*callee]
                && let [output, method] = &path[..]
                && output.as_str() == super::generate::OUTPUT
                && method.as_str() == "value"
                && let Some(ty) = plan.type_args.last()
                && !contains_ty_where(ty, &|ty| {
                    matches!(ty, Ty::Error | Ty::Never | Ty::TypeVar(_))
                })
            {
                types.push((source_map.expr_span(call), ty.clone()));
            }
        }
    }
    types
}

/// `code`, a value that a program printed, as `file` has to write it. The program
/// says `data.Line` for a type of its own package, which is `root.data.Line`.
pub(super) fn with_package(db: &ProjectDatabase, file: SourceFile, code: &str) -> String {
    const BEFORE: &str = "function f() { ";
    let items = package_items(db, file.source_root(db));
    let tree = baml_parser::parse(&format!("{BEFORE}{code} }}")).tree;
    let mut starts: Vec<usize> = nodes_under(&tree, tree.root_id())
        .into_iter()
        .filter_map(|node| {
            let path = path_of(&tree, node)?;
            let start = usize::from(path[0].1.start()).checked_sub(BEFORE.len())?;
            let names: Vec<Name> = path.into_iter().map(|(name, _)| name).collect();
            let is_type = |names: &[Name]| {
                names
                    .split_last()
                    .is_some_and(|(name, namespace)| items.lookup_type(namespace, name).is_some())
            };
            // The last name can be that of an enum value.
            (is_type(&names) || is_type(&names[..names.len() - 1])).then_some(start)
        })
        .collect();
    starts.sort_unstable();
    starts.dedup();
    let mut code = code.to_string();
    for start in starts.into_iter().rev() {
        code.insert_str(start, "root.");
    }
    code
}
