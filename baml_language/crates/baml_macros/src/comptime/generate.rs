//! Turns a function with `comptime` code into the program that writes the
//! function out again.
//!
//! The code that runs later is cut into segments, and the `comptime` code between
//! them becomes ordinary code of that program:
//!
//! ```baml
//! comptime for (let f in reflect.fields<T>()) {   // for (let f in reflect.fields<Order>()) {
//!     out[f.name] = reflect.field(x, f);          //     o.same(1); o.value(f.name); o.same(2); …
//! }                                               // }
//! ```

use std::collections::HashMap;

use baml_db::{
    Name, ProjectDatabase, SourceFile, SourceRoot,
    baml_compiler2_hir::{
        file_package::file_package, file_semantic_index, namespace::namespace_declares,
        package::path_package, semantic_index::BindingKind,
    },
};
use baml_syntax::{
    index::TreeIndex,
    nodes::{
        AnyComptimeBody, AnyComptimeStmt, AnyElse, AnyExpr, AnyId, AnyStmt, AnyType, ArgList,
        Block, CallExpr, ElseBranch, FileTree, GenericArgs, LambdaExpr, PathExpr,
    },
    tree::{AnyNodeId, Id, NodeKindOf, NodeUnion},
};
use text_size::{TextRange, TextSize};

use crate::{
    hygiene::edge_to,
    read::{Reader, nodes_under},
    slice::path_of,
    text::Fragment,
};

/// The variable of the evaluator that takes the pieces of the code.
pub(super) const OUTPUT: &str = "_comptime_output";

/// The evaluator of one function, and what it needs to be read back.
#[derive(Debug, Default)]
pub(super) struct Evaluator {
    pub(super) body: Code,
    /// The code between the `comptime` code, by the number the evaluator has for it.
    pub(super) segments: Vec<Vec<Fragment>>,
    /// The places in the function, by number.
    pub(super) places: Vec<TextRange>,
    pub(super) errors: Vec<(TextRange, String)>,
    is_surrounded: bool,
}

impl Evaluator {
    /// The function, when it has no `comptime` code of its own.
    pub(super) fn constant(&self) -> Option<Vec<Fragment>> {
        self.places.is_empty().then(|| {
            let mut code = self.segments.concat();
            if self.is_surrounded {
                // The last segment is also the first.
                code.splice(0..0, self.segments.last().into_iter().flatten().cloned());
            }
            code
        })
    }

    /// Puts `fragment` before and after the function.
    pub(super) fn surround(&mut self, fragment: &Fragment) {
        let number = self.segments.len();
        self.segments.push(vec![fragment.clone()]);
        let same = format!("{OUTPUT}.same({number});\n");
        self.body.insert_start(&same);
        self.body.push(&same);
        self.is_surrounded = true;
    }
}

/// Code of an evaluator, with where each part of it is from.
#[derive(Debug, Default, Clone)]
pub(super) struct Code {
    pub(super) text: String,
    /// Ranges of `text` and the ranges of the function they stand for, in order.
    map: Vec<(TextRange, TextRange)>,
    /// Where the types of computed values go: at the empty string that starts
    /// here, for the call of `value` around it.
    pub(super) types: Vec<TextSize>,
}

impl Code {
    fn here(&self) -> TextSize {
        TextSize::of(self.text.as_str())
    }

    pub(super) fn push(&mut self, text: &str) {
        self.text.push_str(text);
    }

    fn insert_start(&mut self, text: &str) {
        self.text.insert_str(0, text);
        let length = TextSize::of(text);
        for (own, _) in &mut self.map {
            *own += length;
        }
        for at in &mut self.types {
            *at += length;
        }
    }

    fn push_from(&mut self, text: &str, from: TextRange) {
        let start = self.here();
        self.push(text);
        self.map.push((TextRange::new(start, self.here()), from));
    }

    /// Puts other text in ranges that do not overlap.
    pub(super) fn edit(&mut self, mut edits: Vec<(TextRange, String)>) {
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start()));
        for (range, new) in edits {
            let new_length = TextSize::of(new.as_str());
            self.text
                .replace_range(std::ops::Range::<usize>::from(range), &new);
            let moved = |at: TextSize| {
                if at >= range.end() {
                    at - range.len() + new_length
                } else {
                    at
                }
            };
            for (own, _) in &mut self.map {
                // An edit at the start of a part is in it.
                let start = if own.start() == range.start() {
                    own.start()
                } else {
                    moved(own.start())
                };
                *own = TextRange::new(start, moved(own.end()).max(start));
            }
        }
    }

    /// The place in the function of the code at `range`.
    pub(super) fn place_of(&self, range: TextRange) -> Option<TextRange> {
        self.map
            .iter()
            .filter(|(own, _)| own.contains_range(range) || own.contains(range.start()))
            .min_by_key(|(own, _)| own.len())
            .map(|(own, from)| {
                if own.len() == from.len() && own.contains_range(range) {
                    TextRange::at(from.start() + (range.start() - own.start()), range.len())
                } else {
                    *from
                }
            })
    }
}

/// Where the result goes, and what the type parameters are there.
#[derive(Debug, Clone)]
pub(super) struct Target {
    /// The file that the names in the result are looked up from.
    pub(super) home: SourceFile,
    /// The place in the written text of `home` that asked for a copy which is
    /// not in the file of the function.
    pub(super) by: Option<TextRange>,
    /// The type parameters that are replaced, with the types they stand for.
    pub(super) types: HashMap<String, String>,
    /// What `Self` is in `comptime` code.
    pub(super) self_type: Option<String>,
}

/// Something in the code that runs later which is not kept as it is.
enum Hole {
    /// Other text.
    Text(String),
    /// A block with `comptime let`, whose names end with it.
    Scope(Id<Block>),
    Statement(AnyComptimeStmt),
    Expression(AnyComptimeBody),
    /// A value that the evaluator has.
    Value,
    /// `reflect.field(object, field)`
    Field(AnyExpr, AnyExpr),
    /// `reflect.build<T>((f) -> { … })`
    Build(AnyType, Id<LambdaExpr>),
    /// `comptime_error(message)`
    Error(AnyExpr),
}

pub(super) struct Generator<'a> {
    db: &'a ProjectDatabase,
    file: SourceFile,
    tree: &'a FileTree,
    index: &'a TreeIndex,
    target: &'a Target,
    /// Where the variables that the evaluator has are declared.
    known: Vec<TextRange>,
    /// The lambdas whose parameters the evaluator has.
    known_lambdas: Vec<TextRange>,
    /// The type parameters around the function, which have no type here.
    open_types: &'a [String],
    segment: Vec<Fragment>,
    out: Evaluator,
}

impl<'a> Generator<'a> {
    pub(super) fn new(
        db: &'a ProjectDatabase,
        file: SourceFile,
        tree: &'a FileTree,
        index: &'a TreeIndex,
        target: &'a Target,
        open_types: &'a [String],
    ) -> Self {
        Self {
            db,
            file,
            tree,
            index,
            target,
            known: Vec::new(),
            known_lambdas: Vec::new(),
            open_types,
            segment: Vec::new(),
            out: Evaluator::default(),
        }
    }

    /// The evaluator of the code at `range`, which is `node` or its end, where
    /// `replace` are ranges that other text stands for.
    pub(super) fn generate(
        mut self,
        node: AnyNodeId,
        range: TextRange,
        replace: Vec<(TextRange, String)>,
    ) -> Evaluator {
        for id in nodes_under(self.tree, node) {
            self.find_known(id);
        }
        let mut holes: Vec<(TextRange, Hole)> = replace
            .into_iter()
            .map(|(range, text)| (range, Hole::Text(text)))
            .collect();
        let replaced: Vec<TextRange> = holes.iter().map(|(range, _)| *range).collect();
        let mut found = Vec::new();
        self.find_holes(node, true, &mut found);
        holes.extend(found.into_iter().filter(|(hole, _)| {
            range.contains_range(*hole) && !replaced.iter().any(|other| other.contains_range(*hole))
        }));
        self.write_holes(range, holes);
        self.end_segment();
        self.out
    }

    fn reader(&self) -> Reader<'a> {
        Reader::new(self.tree)
    }

    fn range(&self, node: AnyNodeId) -> TextRange {
        self.reader().range(node)
    }

    fn range_of<T: NodeKindOf>(&self, id: Id<T>) -> TextRange {
        self.range(AnyNodeId::of(id))
    }

    fn error(&mut self, range: TextRange, message: impl Into<String>) {
        self.out.errors.push((range, message.into()));
    }

    // ── What the evaluator knows ────────────────────────────────────────────

    fn find_known(&mut self, node: AnyId) {
        match node {
            AnyId::ComptimeStmt(id) => match self.tree.get(id).stmt {
                AnyComptimeStmt::For(id) => {
                    if let Ok(header) = self.tree.get(id).header {
                        self.known.push(self.range(header.node_id()));
                    }
                }
                AnyComptimeStmt::Let(id) => {
                    if let Ok(pattern) = self.tree.get(id).pattern {
                        self.known.push(self.range(pattern.node_id()));
                    }
                }
                AnyComptimeStmt::Bogus(_) => {}
            },
            AnyId::ComptimeExpr(id) => {
                let mut body = Some(self.tree.get(id).body);
                while let Some(branch) = body {
                    let rest = match branch {
                        AnyComptimeBody::IfLet(id) => {
                            let node = self.tree.get(id);
                            if let Ok(pattern) = node.pattern {
                                self.known.push(self.range(pattern.node_id()));
                            }
                            node.else_branch
                        }
                        AnyComptimeBody::If(id) => self.tree.get(id).else_branch,
                        AnyComptimeBody::Block(_) | AnyComptimeBody::Bogus(_) => None,
                    };
                    body = rest.and_then(|rest| match rest.body.ok()? {
                        AnyElse::If(id) => Some(AnyComptimeBody::If(id)),
                        AnyElse::IfLet(id) => Some(AnyComptimeBody::IfLet(id)),
                        AnyElse::Block(_) | AnyElse::Bogus(_) => None,
                    });
                }
            }
            AnyId::CallExpr(id) => {
                if let Some(Builtin::Build) = builtin(self.tree, id)
                    && let Some(AnyExpr::Lambda(lambda)) = self.arguments(id).first().copied()
                {
                    let range = self.range_of(lambda);
                    self.known_lambdas.push(range);
                }
            }
            _ => {}
        }
    }

    fn arguments(&self, call: Id<CallExpr>) -> Vec<AnyExpr> {
        arguments(self.tree, self.tree.get(call).args)
    }

    /// Where the variable that `name` means at `at` is declared: `None` when it
    /// is no variable. A parameter is where its function is.
    fn declaration(&self, name: &str, at: TextSize) -> Option<(TextRange, bool)> {
        let index = file_semantic_index(self.db, self.file);
        let scope = index.scope_at_offset(at, None);
        let binding = index.visible_binding_at(scope, at, &Name::new(name))?;
        Some(match binding.kind {
            BindingKind::Local(_) => (index.local_binding(binding)?.name_range, false),
            BindingKind::Parameter(_) => (index.scopes[binding.scope.index() as usize].range, true),
        })
    }

    /// Whether the evaluator has the variable `name` at `at`. `None` is for a
    /// name that is no variable.
    fn is_known(&self, name: &str, at: TextSize) -> Option<bool> {
        let (range, is_parameter) = self.declaration(name, at)?;
        Some(if is_parameter {
            self.known_lambdas
                .iter()
                .any(|lambda| lambda.start() == range.start())
        } else {
            self.known.iter().any(|known| known.contains_range(range))
        })
    }

    /// Whether `name` at `at` is from a `let type` that `range`, which runs now,
    /// does not have.
    fn is_run_time_type(&self, name: &str, at: TextSize, range: TextRange) -> bool {
        nodes_under(self.tree, self.tree.root_id())
            .into_iter()
            .any(|id| {
                let AnyId::TypeBindingStmt(id) = id else {
                    return false;
                };
                let binding = self.range_of(id);
                binding.end() <= at
                    && !range.contains_range(binding)
                    && self
                        .tree
                        .get(id)
                        .name
                        .is_ok_and(|found| &self.tree.text()[self.range_of(found)] == name)
                    && self
                        .index
                        .parent(AnyNodeId::of(id))
                        .is_some_and(|block| self.range(block).contains(at))
            })
    }

    /// The first variable in `node` that has no value yet.
    fn later_variable(&self, node: AnyNodeId) -> Option<(String, TextRange)> {
        let all = self.range(node);
        let mut found: Vec<_> = nodes_under(self.tree, node)
            .into_iter()
            .filter_map(|node| {
                if matches!(node, AnyId::PathType(_)) {
                    return None;
                }
                let (name, range) = path_of(self.tree, node)?.swap_remove(0);
                let (declared, _) = self.declaration(name.as_str(), range.start())?;
                let has_value = all.contains_range(declared)
                    || self.is_known(name.as_str(), range.start()) == Some(true);
                (!has_value).then(|| (name.to_string(), range))
            })
            .collect();
        found.sort_by_key(|(_, range)| range.start());
        (!found.is_empty()).then(|| found.swap_remove(0))
    }

    /// Whether `expr` starts at a variable of the evaluator and needs no other.
    fn is_value(&self, expr: AnyExpr) -> bool {
        match expr {
            AnyExpr::Path(id) => {
                let (name, range) = self.head(id);
                self.is_known(&name, range.start()) == Some(true)
            }
            AnyExpr::FieldAccess(id) => self.is_value(self.tree.get(id).base),
            AnyExpr::OptionalFieldAccess(id) => self.is_value(self.tree.get(id).base),
            AnyExpr::GenericApply(id) => self.is_value(self.tree.get(id).base),
            AnyExpr::Paren(id) => self
                .tree
                .get(id)
                .inner
                .is_ok_and(|inner| self.is_value(inner)),
            AnyExpr::Index(id) => {
                let node = self.tree.get(id);
                self.is_value(node.base)
                    && node
                        .index
                        .is_ok_and(|index| self.later_variable(index.node_id()).is_none())
            }
            AnyExpr::Call(id) => {
                let node = self.tree.get(id);
                self.is_value(node.callee)
                    && self.later_variable(AnyNodeId::of(node.args)).is_none()
            }
            _ => false,
        }
    }

    fn head(&self, path: Id<PathExpr>) -> (String, TextRange) {
        let token = self.tree.get(self.tree.get(path).head).token.idx;
        (
            self.tree.token_text(token).to_string(),
            self.tree.tokens().range(token),
        )
    }

    // ── The holes in the code that runs later ───────────────────────────────

    /// Adds the outermost holes at and under `node`. `is_statement` is whether
    /// nothing uses the value of `node`, or only the end of a block does.
    fn find_holes(
        &mut self,
        node: AnyNodeId,
        is_statement: bool,
        out: &mut Vec<(TextRange, Hole)>,
    ) {
        let range = self.range(node);
        match node.typed() {
            AnyId::ComptimeStmt(id) => {
                out.push((range, Hole::Statement(self.tree.get(id).stmt)));
                return;
            }
            AnyId::ComptimeExpr(id) => {
                let body = self.tree.get(id).body;
                if !is_statement && !has_every_branch(self.tree, body) {
                    self.error(
                        range,
                        "a `comptime if` that is used as a value needs an `else`",
                    );
                }
                out.push((range, Hole::Expression(body)));
                return;
            }
            AnyId::Block(id) if self.has_comptime_let(id) => {
                out.push((range, Hole::Scope(id)));
                return;
            }
            AnyId::PathType(id) => {
                let path = self.tree.get(id);
                let token = self.tree.get(path.head).token.idx;
                let at = self.tree.tokens().range(token);
                let name = self.tree.token_text(token);
                if let Some(text) = self.type_text(name, node) {
                    out.push((at, Hole::Text(text)));
                } else if let Some(text) = self.name_at_home(node.typed(), at) {
                    out.push((at, Hole::Text(text)));
                }
            }
            AnyId::PathExpr(id) => {
                if self.is_value(AnyExpr::Path(id)) {
                    out.push((range, Hole::Value));
                    return;
                }
                let (name, at) = self.head(id);
                if self.declaration(&name, at.start()).is_none() {
                    if let Some(text) = self.target.types.get(&name) {
                        out.push((at, Hole::Text(text.clone())));
                    } else if let Some(text) = self.name_at_home(node.typed(), at) {
                        out.push((at, Hole::Text(text)));
                    }
                }
            }
            AnyId::ObjectField(id) => {
                if let Some(path) = path_of(self.tree, AnyId::ObjectField(id)) {
                    let (name, at) = &path[0];
                    match self.is_known(name.as_str(), at.start()) {
                        Some(true) => {
                            out.push((TextRange::empty(at.end()), Hole::Text(": ".to_string())));
                            // The value is after the name it is for.
                            out.push((TextRange::empty(at.end()), Hole::Value));
                        }
                        Some(false) => {}
                        None => {
                            if let Some(text) = self.name_at_home(AnyId::ObjectField(id), *at) {
                                out.push((*at, Hole::Text(format!("{name}: {text}"))));
                            }
                        }
                    }
                }
            }
            AnyId::CallExpr(id) => {
                if self.find_call_holes(id, range, out) {
                    return;
                }
            }
            AnyId::IndexExpr(id) if self.is_value(AnyExpr::Index(id)) => {
                out.push((range, Hole::Value));
                return;
            }
            AnyId::FieldAccessExpr(id) if self.is_value(AnyExpr::FieldAccess(id)) => {
                out.push((range, Hole::Value));
                return;
            }
            AnyId::OptionalFieldAccessExpr(id)
                if self.is_value(AnyExpr::OptionalFieldAccess(id)) =>
            {
                out.push((range, Hole::Value));
                return;
            }
            _ => {}
        }
        for (child, is_statement) in self.children(node) {
            self.find_holes(child, is_statement, out);
        }
    }

    /// The nodes under `node`, and for each whether it is a statement.
    fn children(&self, node: AnyNodeId) -> Vec<(AnyNodeId, bool)> {
        struct Children(Vec<AnyNodeId>);
        impl baml_syntax::tree::Visitor for Children {
            fn node(&mut self, _field: &'static str, id: AnyNodeId) {
                self.0.push(id);
            }
            fn token(&mut self, _: &'static str, _: baml_syntax::token::TokenIdx) {}
            fn range(&mut self, _: &'static str, _: baml_syntax::tree::TokenRange) {}
            fn missing(&mut self, _: &'static str, _: baml_syntax::tree::Missing) {}
        }
        let mut children = Children(Vec::new());
        baml_syntax::tree::TreeWalk::walk_node(self.tree.arenas(), node, &mut children);
        let holds_statements = matches!(
            node.typed(),
            AnyId::Block(_) | AnyId::ExprStmt(_) | AnyId::FunctionDef(_) | AnyId::TestDef(_)
        );
        children
            .0
            .into_iter()
            .map(|child| (child, holds_statements))
            .collect()
    }

    /// Adds the holes of a call, and says whether that is all of them.
    fn find_call_holes(
        &mut self,
        id: Id<CallExpr>,
        range: TextRange,
        out: &mut Vec<(TextRange, Hole)>,
    ) -> bool {
        if self.is_value(AnyExpr::Call(id)) {
            out.push((range, Hole::Value));
            return true;
        }
        let args = self.arguments(id);
        match builtin(self.tree, id) {
            Some(Builtin::Field) => {
                if let [object, field] = args[..] {
                    out.push((range, Hole::Field(object, field)));
                } else {
                    self.error(
                        range,
                        "`reflect.field` takes an object and one of its fields",
                    );
                }
                return true;
            }
            Some(Builtin::Build) => {
                match (self.type_argument(id), &args[..]) {
                    (Some(ty), [AnyExpr::Lambda(lambda)]) => {
                        out.push((range, Hole::Build(ty, *lambda)));
                    }
                    (None, _) => self.error(
                        range,
                        "`reflect.build` needs the class it makes: `reflect.build<Order>(…)`",
                    ),
                    _ => self.error(
                        range,
                        "`reflect.build` takes a lambda that is written in the call: \
                         `reflect.build<Order>((f) -> { … })`",
                    ),
                }
                return true;
            }
            Some(Builtin::Error) => {
                if let [message] = args[..] {
                    out.push((range, Hole::Error(message)));
                } else {
                    self.error(range, "`comptime_error` takes a message");
                }
                return true;
            }
            None => {}
        }
        // `f.name.concat(x)`: the value ends before the name of the method.
        let mut callee = self.tree.get(id).callee;
        let mut generics = None;
        if let AnyExpr::GenericApply(apply) = callee {
            generics = Some(self.tree.get(apply).args);
            callee = self.tree.get(apply).base;
        }
        let base = match callee {
            AnyExpr::Path(path) if self.is_value(callee) => {
                let segments = self.tree.list(self.tree.get(path).segments);
                segments.last().map(|last| {
                    let dot = self.tree.tokens().range(last.dot.idx);
                    TextRange::new(self.range_of(path).start(), dot.start())
                })
            }
            AnyExpr::FieldAccess(access) if self.is_value(callee) => {
                Some(self.range(self.tree.get(access).base.node_id()))
            }
            _ => None,
        };
        let Some(base) = base else {
            return false;
        };
        out.push((base, Hole::Value));
        if let Some(generics) = generics {
            self.find_holes(AnyNodeId::of(generics), false, out);
        }
        self.find_holes(AnyNodeId::of(self.tree.get(id).args), false, out);
        true
    }

    fn type_argument(&self, call: Id<CallExpr>) -> Option<AnyType> {
        let AnyExpr::GenericApply(apply) = self.tree.get(call).callee else {
            return None;
        };
        let args: Id<GenericArgs> = self.tree.get(apply).args;
        self.tree
            .list(self.tree.get(args).args)
            .first()
            .map(|arg| arg.item)
    }

    fn has_comptime_let(&self, block: Id<Block>) -> bool {
        self.tree
            .list(self.tree.get(block).stmts)
            .iter()
            .any(|statement| {
                matches!(statement, AnyStmt::Comptime(id)
                    if matches!(self.tree.get(*id).stmt, AnyComptimeStmt::Let(_)))
            })
    }

    /// What stands for the type parameter `name`, which the type at `node` names.
    fn type_text(&self, name: &str, node: AnyNodeId) -> Option<String> {
        let text = self.target.types.get(name)?;
        let is_operand = matches!(
            self.index.parent(node).map(AnyNodeId::typed),
            Some(AnyId::OptionalType(_) | AnyId::ArrayType(_) | AnyId::UnionType(_))
        );
        let is_simple = text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '<' | '>' | '[' | ']'));
        Some(if is_operand && !is_simple {
            format!("({text})")
        } else {
            text.clone()
        })
    }

    /// What the file of the copy calls the item that `node` names, if that is
    /// not what the file of the function does.
    fn name_at_home(&self, node: AnyId, at: TextRange) -> Option<String> {
        let here = file_package(self.db, self.target.home);
        let there = file_package(self.db, self.file);
        if here.root == there.root && here.namespace_path == there.namespace_path {
            return None;
        }
        let path = path_of(self.tree, node)?;
        let first = &path[0].0;
        let edge = |to: SourceRoot| edge_to(self.db, here.root, to, |_| false).ok();
        if first.as_str() == "root" && path.len() > 1 {
            return if here.root == there.root {
                None
            } else {
                Some(edge(there.root)?.to_string())
            };
        }
        if namespace_declares(self.db, there.root, &there.namespace_path, first) {
            let package = if here.root == there.root {
                Name::new("root")
            } else {
                edge(there.root)?
            };
            return Some(
                std::iter::once(&package)
                    .chain(&there.namespace_path)
                    .chain([first])
                    .map(Name::as_str)
                    .collect::<Vec<_>>()
                    .join("."),
            );
        }
        if path.len() > 1
            && self.declaration(first.as_str(), at.start()).is_none()
            && let Some(package) = path_package(self.db, there.root, first)
            && path_package(self.db, here.root, first) != Some(package)
        {
            return Some(edge(package)?.to_string());
        }
        None
    }

    // ── Writing ─────────────────────────────────────────────────────────────

    fn place(&mut self, range: TextRange) -> usize {
        self.out.places.push(range);
        self.out.places.len() - 1
    }

    fn same(&mut self, range: TextRange) {
        if range.is_empty() {
            return;
        }
        self.segment.push(match self.target.by {
            None => Fragment::Same(range),
            Some(by) => Fragment::ComputedAt(self.tree.text()[range].to_string(), by),
        });
    }

    fn new_text(&mut self, text: &str, range: TextRange) {
        self.segment.push(self.fragment(text.to_string(), range));
    }

    fn fragment(&self, text: String, range: TextRange) -> Fragment {
        fragment(self.target, text, range)
    }

    /// Ends the segment, so that what comes next is after it.
    fn end_segment(&mut self) {
        if self.segment.is_empty() {
            return;
        }
        let number = self.out.segments.len();
        self.out.segments.push(std::mem::take(&mut self.segment));
        self.out.body.push(&format!("{OUTPUT}.same({number});\n"));
    }

    /// Writes the code of `node`, which runs later.
    fn write(&mut self, node: AnyNodeId) {
        let range = self.range(node);
        let mut holes = Vec::new();
        if let AnyId::Block(id) = node.typed()
            && self.has_comptime_let(id)
        {
            for (child, is_statement) in self.children(node) {
                self.find_holes(child, is_statement, &mut holes);
            }
        } else {
            self.find_holes(node, true, &mut holes);
        }
        self.write_holes(range, holes);
    }

    /// Writes a block that nothing can be left of. `{ }` is an empty map, and
    /// `{ ; }` is not.
    fn write_block(&mut self, block: Id<Block>) {
        let brace = self.tree.tokens().range(self.tree.get(block).l.idx);
        let mut holes = vec![(TextRange::empty(brace.end()), Hole::Text(";".to_string()))];
        for (child, is_statement) in self.children(AnyNodeId::of(block)) {
            self.find_holes(child, is_statement, &mut holes);
        }
        self.write_holes(self.range_of(block), holes);
    }

    fn write_holes(&mut self, range: TextRange, mut holes: Vec<(TextRange, Hole)>) {
        holes.sort_by_key(|(range, _)| (range.start(), range.end()));
        let mut done = range.start();
        for (range, hole) in holes {
            self.same(TextRange::new(done, range.start()));
            self.write_hole(range, hole);
            done = range.end();
        }
        self.same(TextRange::new(done, range.end()));
    }

    fn write_hole(&mut self, range: TextRange, hole: Hole) {
        match hole {
            Hole::Text(text) => self.new_text(&text, range),
            Hole::Scope(id) => {
                self.end_segment();
                self.out.body.push("if (true) {\n");
                self.write(AnyNodeId::of(id));
                self.end_segment();
                self.out.body.push("}\n");
            }
            Hole::Value => {
                // The value of `Order { total }` is of the name before it.
                let range = if range.is_empty() {
                    self.index_range_before(range.start())
                } else {
                    range
                };
                let is_operand = self.tree.text()[usize::from(range.end())..].starts_with('.');
                self.write_value(range, is_operand, |this| this.run_now(range));
            }
            Hole::Statement(AnyComptimeStmt::Bogus(_))
            | Hole::Expression(AnyComptimeBody::Bogus(_)) => {}
            Hole::Statement(AnyComptimeStmt::Let(id)) => {
                self.end_segment();
                self.set_place(range);
                self.run_now(self.range_of(id));
                if self.tree.get(id).semi.is_none() {
                    self.out.body.push(";");
                }
                self.out.body.push("\n");
            }
            Hole::Statement(AnyComptimeStmt::For(id)) => {
                let node = *self.tree.get(id);
                let (Ok(header), Ok(body)) = (node.header, node.body) else {
                    return;
                };
                self.end_segment();
                self.set_place(range);
                let kw = self.tree.tokens().range(node.kw.idx);
                self.run_now(kw.cover(self.range(header.node_id())));
                self.out.body.push(" {\n");
                self.check_jumps(body);
                self.write_block(body);
                self.new_text("\n", range);
                self.end_segment();
                self.out.body.push("}\n");
            }
            Hole::Expression(AnyComptimeBody::Block(id)) => {
                self.write_value(range, false, |this| {
                    this.out.body.push("if (true) ");
                    this.run_now(this.range_of(id));
                    this.out.body.push(" else { baml.comptime._pending() }");
                });
            }
            Hole::Expression(body @ (AnyComptimeBody::If(_) | AnyComptimeBody::IfLet(_))) => {
                self.end_segment();
                self.set_place(range);
                self.write_if(body);
                self.out.body.push("\n");
            }
            Hole::Field(object, field) => {
                let object_range = self.range(object.node_id());
                let is_path = matches!(object, AnyExpr::Path(_)) && !self.is_value(object);
                if !is_path {
                    self.new_text("(", range);
                }
                self.write(object.node_id());
                self.new_text(
                    if is_path { "." } else { ")." },
                    TextRange::new(object_range.start(), range.end()),
                );
                self.write_name(range, field.node_id(), "");
            }
            Hole::Build(ty, lambda) => self.write_build(range, ty, lambda),
            Hole::Error(message) => {
                self.end_segment();
                self.set_place(range);
                let place = self.place(range);
                self.out.body.push(&format!("{OUTPUT}.fail({place}, "));
                self.run_now(self.range(message.node_id()));
                self.out.body.push(");\n");
                // The function is not used, but it is still code.
                self.new_text("null", range);
            }
        }
    }

    fn index_range_before(&self, end: TextSize) -> TextRange {
        let text = &self.tree.text()[..usize::from(end)];
        let start = text
            .rfind(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
            .map_or(0, |at| at + 1);
        let length = u32::try_from(text.len() - start).unwrap_or_default();
        TextRange::at(end - TextSize::from(length), length.into())
    }

    /// Says in the evaluator what runs next, for an error in it.
    fn set_place(&mut self, range: TextRange) {
        let place = self.place(range);
        self.out.body.push(&format!("{OUTPUT}.at = {place};\n"));
    }

    fn write_value(&mut self, range: TextRange, is_operand: bool, value: impl FnOnce(&mut Self)) {
        if is_operand {
            self.new_text("(", range);
        }
        self.end_segment();
        self.set_place(range);
        let place = self.out.places.len() - 1;
        self.out.body.push(&format!("{OUTPUT}.value({place}, "));
        let at = self.out.body.here();
        self.out.body.types.push(at);
        self.out.body.push("\"\", ");
        value(self);
        self.out.body.push(");\n");
        if is_operand {
            self.new_text(")", range);
        }
    }

    /// The name of the field that `field` computes, with `after`.
    fn write_name(&mut self, range: TextRange, field: AnyNodeId, after: &str) {
        self.end_segment();
        self.set_place(range);
        let place = self.out.places.len() - 1;
        self.out.body.push(&format!("{OUTPUT}.name({place}, "));
        self.run_now(self.range(field));
        self.out.body.push(&format!(", \"{after}\");\n"));
    }

    fn write_if(&mut self, body: AnyComptimeBody) {
        let (kw, condition, then_branch, else_branch): (_, _, _, Option<ElseBranch>) = match body {
            AnyComptimeBody::If(id) => {
                let node = self.tree.get(id);
                let condition = node.cond.map(|node| node.node_id());
                (node.kw.idx, condition, node.then_branch, node.else_branch)
            }
            AnyComptimeBody::IfLet(id) => {
                let node = self.tree.get(id);
                let scrutinee = node.scrutinee.map(|node| node.node_id());
                (node.kw.idx, scrutinee, node.then_branch, node.else_branch)
            }
            AnyComptimeBody::Block(_) | AnyComptimeBody::Bogus(_) => return,
        };
        let (Ok(condition), Ok(then_branch)) = (condition, then_branch) else {
            return;
        };
        let kw = self.tree.tokens().range(kw);
        self.run_now(kw.cover(self.range(condition)));
        self.out.body.push(" {\n");
        self.write_block(then_branch);
        self.end_segment();
        self.out.body.push("}");
        match else_branch.and_then(|branch| branch.body.ok()) {
            None | Some(AnyElse::Bogus(_)) => {}
            Some(AnyElse::Block(block)) => {
                self.out.body.push(" else {\n");
                self.write_block(block);
                self.end_segment();
                self.out.body.push("}");
            }
            Some(AnyElse::If(id)) => {
                self.out.body.push(" else ");
                self.write_if(AnyComptimeBody::If(id));
            }
            Some(AnyElse::IfLet(id)) => {
                self.out.body.push(" else ");
                self.write_if(AnyComptimeBody::IfLet(id));
            }
        }
    }

    fn write_build(&mut self, range: TextRange, ty: AnyType, lambda: Id<LambdaExpr>) {
        let node = *self.tree.get(lambda);
        let params = self.tree.list(self.tree.get(node.params).params);
        let ([param], Ok(body)) = (params, node.body) else {
            self.error(
                self.range_of(lambda),
                "the lambda of `reflect.build` takes one parameter, the field",
            );
            return;
        };
        let Ok(name) = self.tree.get(param.item).name else {
            return;
        };
        let class = self.range(ty.node_id());
        if self.is_run_time_type(&self.tree.text()[class], class.start(), class) {
            let name = &self.tree.text()[class];
            self.error(
                class,
                format!(
                    "`{name}` is only known when the program runs, and `reflect.build` has to know \
                     it at compile time: use `reflect.Class.instantiate<{name}>(…)`, which checks \
                     the fields when it is called"
                ),
            );
            return;
        }
        for id in nodes_under(self.tree, AnyNodeId::of(body)) {
            if let AnyId::ReturnExpr(id) = id
                && self.jump_target(AnyNodeId::of(id), true) == Some(AnyNodeId::of(lambda))
            {
                self.error(
                    self.range_of(id),
                    "the lambda of `reflect.build` cannot use `return`: its code becomes the value \
                     of a field",
                );
            }
        }
        self.new_text("(", range);
        self.write(ty.node_id());
        self.new_text(" { ", range);
        self.end_segment();
        self.set_place(range);
        self.out.body.push("for (let ");
        self.run_now(self.range_of(name));
        self.out.body.push(" in reflect.fields<");
        self.run_now(self.range(ty.node_id()));
        self.out.body.push(">()) {\n");
        self.write_name(range, AnyNodeId::of(name), ": ");
        let block = self.tree.get(body);
        match block.tail {
            Some(tail) if block.stmts.is_empty() => {
                self.new_text("(", range);
                self.write_expression(tail.node_id());
                self.new_text(")", range);
            }
            _ => self.write(AnyNodeId::of(body)),
        }
        self.new_text(", ", range);
        self.end_segment();
        self.out.body.push("}\n");
        self.new_text("})", range);
    }

    fn write_expression(&mut self, node: AnyNodeId) {
        let mut holes = Vec::new();
        self.find_holes(node, false, &mut holes);
        self.write_holes(self.range(node), holes);
    }

    /// The loop or lambda that a jump at `node` is for.
    fn jump_target(&self, node: AnyNodeId, is_return: bool) -> Option<AnyNodeId> {
        self.index.ancestors(node).skip(1).find(|node| {
            matches!(
                node.typed(),
                AnyId::LambdaExpr(_) | AnyId::FunctionDef(_) | AnyId::SpawnExpr(_)
            ) || (!is_return
                && matches!(
                    node.typed(),
                    AnyId::ForStmt(_) | AnyId::WhileStmt(_) | AnyId::WhileLetStmt(_)
                ))
        })
    }

    /// A `comptime for` is no loop when the program runs.
    fn check_jumps(&mut self, body: Id<Block>) {
        let this_loop = self.index.parent(AnyNodeId::of(body));
        for id in nodes_under(self.tree, AnyNodeId::of(body)) {
            let (node, word) = match id {
                AnyId::BreakExpr(id) => (AnyNodeId::of(id), "break"),
                AnyId::ContinueExpr(id) => (AnyNodeId::of(id), "continue"),
                _ => continue,
            };
            if self.jump_target(node, false) == this_loop {
                self.error(
                    self.range(node),
                    format!(
                        "`{word}` cannot leave a `comptime for`: its body is repeated, and there is \
                         no loop when the program runs"
                    ),
                );
            }
        }
    }

    /// Copies code to the evaluator, which runs it.
    fn run_now(&mut self, range: TextRange) {
        // A name on its own is covered by its node, and the path is above that.
        let covering = self.index.covering_node(self.tree, range);
        let node = self
            .index
            .ancestors(covering)
            .take_while(|node| self.range(*node) == self.range(covering))
            .last()
            .unwrap_or(covering);
        let mut edits: Vec<(TextRange, String)> = Vec::new();
        for id in nodes_under(self.tree, node) {
            match id {
                AnyId::ComptimeExpr(id) => {
                    let kw = self.tree.tokens().range(self.tree.get(id).kw.idx);
                    edits.push((kw, String::new()));
                }
                AnyId::ComptimeStmt(id) => {
                    let kw = self.tree.tokens().range(self.tree.get(id).kw.idx);
                    edits.push((kw, String::new()));
                }
                AnyId::PathType(path) => {
                    let token = self.tree.get(self.tree.get(path).head).token.idx;
                    let at = self.tree.tokens().range(token);
                    let name = self.tree.token_text(token);
                    if let Some(text) = self.type_text(name, AnyNodeId::of(path)) {
                        edits.push((at, text));
                    } else if name == "Self" {
                        if let Some(text) = &self.target.self_type {
                            edits.push((at, text.clone()));
                        } else if range.contains_range(at) {
                            self.error(at, "`Self` is not known at compile time here");
                        }
                    } else if self.open_types.iter().any(|open| open == name) {
                        if range.contains_range(at) {
                            self.error(
                                at,
                                format!(
                                    "`{name}` is not known at compile time: `comptime` code can \
                                     only use the type parameters of its own function"
                                ),
                            );
                        }
                    } else if self.is_run_time_type(name, at.start(), range) {
                        if range.contains_range(at) {
                            self.error(at, format!("`{name}` is only known when the program runs"));
                        }
                    } else if let Some(text) = self.name_at_home(id, at) {
                        edits.push((at, text));
                    }
                }
                AnyId::PathExpr(_) | AnyId::ObjectField(_) => {
                    let Some(path) = path_of(self.tree, id) else {
                        continue;
                    };
                    let (name, at) = (path[0].0.as_str(), path[0].1);
                    if !range.contains_range(at) {
                        continue;
                    }
                    let is_field = matches!(id, AnyId::ObjectField(_));
                    if let Some((declared, _)) = self.declaration(name, at.start()) {
                        let has_value = range.contains_range(declared)
                            || self.is_known(name, at.start()) == Some(true);
                        if !has_value {
                            self.error(at, format!("`{name}` has no value at compile time"));
                        }
                    } else if let Some(text) = self
                        .target
                        .types
                        .get(name)
                        .cloned()
                        .or_else(|| self.name_at_home(id, at))
                    {
                        let text = if is_field {
                            format!("{name}: {text}")
                        } else {
                            text
                        };
                        edits.push((at, text));
                    }
                }
                _ => {}
            }
        }
        edits.retain(|(at, _)| range.contains_range(*at));
        edits.sort_by_key(|(at, _)| at.start());
        let mut done = range.start();
        let text = self.tree.text();
        for (at, new) in edits {
            let before = TextRange::new(done, at.start());
            self.out.body.push_from(&text[before], before);
            self.out.body.push_from(&new, at);
            done = at.end();
        }
        let rest = TextRange::new(done, range.end());
        self.out.body.push_from(&text[rest], rest);
    }
}

/// Text in the place of the code at `range` of a function.
pub(super) fn fragment(target: &Target, text: String, range: TextRange) -> Fragment {
    match target.by {
        None => Fragment::Computed(text, range),
        Some(by) => Fragment::ComputedAt(text, by),
    }
}

/// The function that an evaluator is, called `name`.
pub(super) fn function(name: &str, body: &Code) -> Code {
    let mut code = Code::default();
    code.push(&format!(
        "function {name}() -> baml.comptime._Output {{\n\
         let {OUTPUT} = baml.comptime._Output.new();\n{{\n"
    ));
    let start = code.here();
    code.push(&body.text);
    code.map = body
        .map
        .iter()
        .map(|(own, from)| (*own + start, *from))
        .collect();
    code.types = body.types.iter().map(|at| *at + start).collect();
    code.push(&format!(
        "null\n}} catch_all_panics (error) {{\n_ => {{ {OUTPUT}.stopped(error); null }},\n}};\n\
         {OUTPUT}\n}}\n"
    ));
    code
}

/// The functions that are replaced where they are called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Builtin {
    Field,
    Build,
    Error,
}

pub(super) fn builtin(tree: &FileTree, call: Id<CallExpr>) -> Option<Builtin> {
    let mut callee = tree.get(call).callee;
    if let AnyExpr::GenericApply(apply) = callee {
        callee = tree.get(apply).base;
    }
    let AnyExpr::Path(path) = callee else {
        return None;
    };
    let path = path_of(tree, AnyId::PathExpr(path))?;
    let names: Vec<&str> = path.iter().map(|(name, _)| name.as_str()).collect();
    match names[..] {
        ["reflect", "field"] => Some(Builtin::Field),
        ["reflect", "build"] => Some(Builtin::Build),
        ["comptime_error"] | ["baml", "comptime", "error"] => Some(Builtin::Error),
        _ => None,
    }
}

fn arguments(tree: &FileTree, args: Id<ArgList>) -> Vec<AnyExpr> {
    tree.list(tree.get(args).args)
        .iter()
        .filter_map(|arg| tree.get(arg.item).value.ok())
        .collect()
}

/// Whether one of the branches of a `comptime if` is always there.
fn has_every_branch(tree: &FileTree, body: AnyComptimeBody) -> bool {
    let mut rest = match body {
        AnyComptimeBody::If(id) => tree.get(id).else_branch,
        AnyComptimeBody::IfLet(id) => tree.get(id).else_branch,
        AnyComptimeBody::Block(_) | AnyComptimeBody::Bogus(_) => return true,
    };
    while let Some(branch) = rest {
        rest = match branch.body {
            Ok(AnyElse::If(id)) => tree.get(id).else_branch,
            Ok(AnyElse::IfLet(id)) => tree.get(id).else_branch,
            Ok(AnyElse::Block(_) | AnyElse::Bogus(_)) | Err(_) => return true,
        };
    }
    false
}
