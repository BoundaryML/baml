//! The impact graph of one package at one revision.
//!
//! # Nodes
//!
//! One node per top-level declaration of the package: a free function, class,
//! enum, interface, type alias, global (`const` or `client`), `implements`
//! block, or top-level `test`/`testset`. Everything nested in a declaration
//! folds into it: methods and in-body `implements` blocks into their class,
//! default methods into their interface, LLM companions and auto-derived
//! methods into what they were derived from. A node owns its declaration's
//! tokens and the comments and docs before it, back to the end of the previous
//! declaration.
//!
//! A node's fingerprint hashes its tokens without whitespace or plain
//! comments. Doc comments and `//baml:` directives count: they are syntax.
//! A run of newlines counts as one.
//!
//! # Edges
//!
//! An edge `a → b` means running `a` can run, read, construct or dispatch to
//! something in `b`. Edges come from three places, and over-approximating is
//! always safe:
//!
//! - **Names.** Every identifier of `a` that spells the name of a declaration
//!   of the package links to every declaration with that name, in any
//!   namespace. Identifier-shaped parts of string literals and prompt
//!   templates count too. This is the safety net: whatever `a` names, it
//!   reaches.
//! - **Inference.** Every resolution TIR recorded for `a`'s bodies (members,
//!   paths, globals), and every nominal type in the types of its expressions
//!   and patterns: a value of class `C` flowing through `a` links `a` to `C`
//!   even when `a` never spells `C`.
//! - **Dispatch.** A class or enum links to every `implements` block that
//!   mentions it, and an interface to every block that mentions it: virtual
//!   calls, and the runtime's own calls of `ToString`, `Hash` and the
//!   operators, dispatch on the value's type. A block that mentions no
//!   declaration of the package (`implements<T> baml.ToString for T[]`) may
//!   apply to any value, so every root reaches it.
//!
//! Every root also reaches each file's *unowned* node: the code outside every
//! declaration kind above, if any, and the declarations the compiler
//! synthesizes without a source span.
//!
//! # Roots and fingerprints
//!
//! The roots are the tests and the global initializers. A root's fingerprint
//! is a Merkle hash over the strongly connected components of the graph: a
//! component hashes its nodes (each with its key, its own fingerprint and the
//! keys it links to) and the hashes of the components it links to. Any change
//! to anything a root reaches, or to how it reaches it, changes the root's
//! fingerprint. Two whole-program facts adjust it:
//!
//! - A root that reaches `reflect.Package.current()` can look up, call or
//!   compile against any declaration of the package by name, so its
//!   fingerprint covers every node.
//! - A root that reaches the error-context types (`baml.errors.Context`,
//!   `StackTrace`, `StackFrame`) can read source positions, so its
//!   fingerprint also covers the exact text and position of every node it
//!   reaches: a blank line above a function changes a stack frame's line.

use std::collections::BTreeSet;

use baml_base::{LangPackage, Name, SourceFile, SourceRoot, SourceRootKind};
use baml_compiler2_ast::{AstSourceMap, BuiltinKind, FunctionOrigin};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody},
    file_package::{file_package, root_relative_path},
    item_data::{
        class_data, class_source_map, enum_data, enum_source_map, file_classes, file_enums,
        file_functions, file_impls, file_interfaces, file_lets, file_type_aliases, function_data,
        function_source_map, impl_block_source_map, interface_data, interface_source_map, let_data,
        let_source_map, method_owner, type_alias_data, type_alias_source_map,
    },
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
};
use baml_compiler2_hir_ty::{
    callable::{ExternalCallTarget, callable_display_name, callable_owner_type},
    extern_loc::FunctionRef,
    infer::{InferenceResult, MemberResolution, MethodCallee},
};
use baml_syntax::token::TokenKind;
use baml_type::{DeclName, Ty};
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::{TextRange, TextSize};
use xxhash_rust::xxh3::Xxh3;

use crate::snapshot::{Fingerprint, ImpactSnapshot, RootKind, RootSnapshot};

/// The analysis of one package at one revision.
pub struct ImpactGraph {
    nodes: Vec<Node>,
    /// Nodes every root reaches (see the module docs).
    ambient: Vec<usize>,
    /// Why the analysis cannot vouch for a narrowed selection.
    incomplete: Vec<String>,
    init_order: Fingerprint,
    /// A hash of every source file's path and text.
    sources: Fingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NodeKind {
    Function,
    Class,
    Enum,
    Interface,
    TypeAlias,
    Global,
    Impl,
    Test,
    /// A synthesized declaration with no source of its own.
    Synthetic,
}

impl NodeKind {
    fn tag(self) -> &'static str {
        match self {
            NodeKind::Function => "function",
            NodeKind::Class => "class",
            NodeKind::Enum => "enum",
            NodeKind::Interface => "interface",
            NodeKind::TypeAlias => "type",
            NodeKind::Global => "global",
            NodeKind::Impl => "implements",
            NodeKind::Test => "test",
            NodeKind::Synthetic => "synthetic",
        }
    }
}

struct Node {
    key: String,
    kind: NodeKind,
    display: String,
    /// Hash of the node's significant tokens.
    text: Fingerprint,
    /// Hash of the node's exact text, file and position.
    positional: Fingerprint,
    edges: Vec<usize>,
    /// What the node's bodies do that whole-program rules account for.
    flags: Flags,
    /// For a global: whether its value can change after `$init`.
    mutable_global: bool,
    /// For a class or enum: its index among the package's classes (or enums)
    /// in declaration order. The engine numbers them this way, and the
    /// number can show, as in a value's structural hash.
    ordinal: u32,
    /// For a test: its runtime site key.
    site: Option<String>,
    /// The declaration's span in its file; empty for the unowned node.
    span: TextRange,
}

/// A declaration found in a file, before nodes are numbered.
struct Segment {
    kind: NodeKind,
    name: String,
    span: TextRange,
    /// The end of the previous segment: the node also owns the comments and
    /// docs between that and `span`.
    owned_start: TextSize,
    /// For an `implements` block: the end of its header (the first `{`).
    header_end: Option<TextSize>,
    site: Option<String>,
}

/// A file's test registrar (`$init_test`).
struct Registrar<'db> {
    function: FunctionLoc<'db>,
    /// The file, for diagnostics.
    rel: String,
    /// The source range of each test declaration it registers, and that
    /// test's node, sorted.
    tests: Vec<(TextRange, usize)>,
}

/// What an `implements` block's header names.
struct ImplHeader {
    node: usize,
    names: Vec<String>,
}

impl ImpactGraph {
    /// Analyze `package`.
    pub fn build(db: &dyn baml_compiler2_hir::Db, package: SourceRoot) -> Self {
        Builder::new(db, package).build()
    }

    /// The snapshot selection compares.
    pub fn snapshot(&self) -> ImpactSnapshot {
        let condensed = Condensed::new(&self.nodes);
        let ambient_hash = {
            let mut hashes: Vec<u128> = self
                .ambient
                .iter()
                .map(|&n| condensed.hash[condensed.scc_of[n]].0)
                .collect();
            hashes.sort_unstable();
            hashes.dedup();
            let mut h = Xxh3::new();
            for x in hashes {
                h.update(&x.to_le_bytes());
            }
            h.digest128()
        };
        let whole_package = {
            let mut hashes: Vec<u128> = (0..self.nodes.len())
                .map(|n| condensed.node_hash[n].0)
                .collect();
            hashes.sort_unstable();
            let mut h = Xxh3::new();
            for x in hashes {
                h.update(&x.to_le_bytes());
            }
            // Reflection lists declarations in declaration order.
            for node in &self.nodes {
                h.update(node.key.as_bytes());
                h.update(&[0]);
            }
            h.digest128()
        };

        // Per node: its position, keyed by the node, as one value.
        let position: Vec<u128> = self
            .nodes
            .iter()
            .map(|n| {
                let mut h = Xxh3::new();
                h.update(n.key.as_bytes());
                h.update(&[0]);
                h.update(&n.positional.0.to_le_bytes());
                h.digest128()
            })
            .collect();
        let all: Vec<usize> = (0..self.nodes.len()).collect();
        let whole = self.reach_facts(&all, &position);

        let mut roots = Vec::new();
        for (index, node) in self.nodes.iter().enumerate() {
            let kind = match (node.kind, &node.site) {
                (NodeKind::Test, Some(site)) => RootKind::Test { site: site.clone() },
                (NodeKind::Global, _) => RootKind::Initializer,
                _ => continue,
            };
            let closure = self.closure_of(index);
            let current_package = closure.iter().any(|&n| self.nodes[n].flags.current_package);
            // What the root can reach: through the current package, anything.
            let local;
            let facts = if current_package {
                &whole
            } else {
                local = self.reach_facts(&closure, &position);
                &local
            };
            let mut h = Xxh3::new();
            h.update(&condensed.hash[condensed.scc_of[index]].0.to_le_bytes());
            h.update(&ambient_hash.to_le_bytes());
            if current_package {
                h.update(b"current-package");
                h.update(&whole_package.to_le_bytes());
            }
            if let Some(positions) = facts.positions {
                h.update(b"positions");
                h.update(&positions.to_le_bytes());
            }
            let reads_mutable = facts.reads_mutable.clone();
            roots.push(RootSnapshot {
                key: node.key.clone(),
                kind,
                display: node.display.clone(),
                fingerprint: Fingerprint(h.digest128()),
                reads_mutable,
                writes_mutable: facts.writes_mutable.clone(),
                reads_environment: facts.reads_environment,
            });
        }
        roots.sort_by(|a, b| a.key.cmp(&b.key));
        ImpactSnapshot {
            toolchain: toolchain(),
            init_order: self.init_order,
            sources: self.sources,
            roots,
            incomplete: self.incomplete.clone(),
        }
    }

    /// What the whole-program rules need of the nodes `reach`.
    fn reach_facts(&self, reach: &[usize], position: &[u128]) -> ReachFacts {
        let position_sensitive = reach
            .iter()
            .any(|&n| self.nodes[n].flags.position_sensitive);
        let positions = position_sensitive.then(|| {
            let mut values: Vec<u128> = reach.iter().map(|&n| position[n]).collect();
            values.sort_unstable();
            let mut h = Xxh3::new();
            for v in values {
                h.update(&v.to_le_bytes());
            }
            h.digest128()
        });
        let mut reads_mutable: Vec<String> = reach
            .iter()
            .map(|&n| &self.nodes[n])
            .filter(|n| n.kind == NodeKind::Global && n.mutable_global)
            .map(|n| n.key.clone())
            .collect();
        let mut writes_mutable = reads_mutable.clone();
        let flags = |f: fn(&Flags) -> bool| reach.iter().any(|&n| f(&self.nodes[n].flags));
        let external_write = flags(|f| f.external_write);
        if external_write || flags(|f| f.external_read) {
            reads_mutable.push(EXTERNAL_STATE.to_string());
        }
        if external_write {
            writes_mutable.push(EXTERNAL_STATE.to_string());
        }
        reads_mutable.sort();
        writes_mutable.sort();
        let reads_environment = reach.iter().any(|&n| self.nodes[n].flags.reads_environment);
        ReachFacts {
            positions,
            reads_mutable,
            writes_mutable,
            reads_environment,
        }
    }

    /// The keys of every node the root keyed `root` reaches, sorted; `None`
    /// when there is no such node. For diagnostics and tests.
    pub fn closure(&self, root: &str) -> Option<Vec<String>> {
        let index = self.nodes.iter().position(|n| n.key == root)?;
        let mut keys: Vec<String> = self
            .closure_of(index)
            .into_iter()
            .map(|n| self.nodes[n].key.clone())
            .collect();
        keys.sort();
        Some(keys)
    }

    /// The keys of the nodes every root reaches, sorted. For diagnostics and
    /// tests.
    pub fn ambient(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .ambient
            .iter()
            .map(|&n| self.nodes[n].key.clone())
            .collect();
        keys.sort();
        keys
    }

    /// Every node's key, sorted. For diagnostics and tests.
    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.nodes.iter().map(|n| n.key.clone()).collect();
        keys.sort();
        keys
    }

    /// Every declaration node's key and span in its file (the key starts
    /// with the file's root-relative path). For diagnostics and tests.
    pub fn spans(&self) -> Vec<(String, std::ops::Range<u32>)> {
        self.nodes
            .iter()
            .filter(|n| n.kind != NodeKind::Synthetic)
            .map(|n| (n.key.clone(), n.span.start().into()..n.span.end().into()))
            .collect()
    }

    /// Every node's key and the hash of its significant tokens: what an edit
    /// to the node changes. For diagnostics and tests.
    pub fn text_fingerprints(&self) -> Vec<(String, Fingerprint)> {
        self.nodes.iter().map(|n| (n.key.clone(), n.text)).collect()
    }

    /// Whether the root keyed `root` reaches `reflect.Package.current()`, and
    /// so depends on the whole package; `None` when there is no such node.
    pub fn reaches_whole_package(&self, root: &str) -> Option<bool> {
        let index = self.nodes.iter().position(|n| n.key == root)?;
        Some(
            self.closure_of(index)
                .iter()
                .any(|&n| self.nodes[n].flags.current_package),
        )
    }

    /// Why the analysis cannot vouch for a narrowed selection.
    pub fn incomplete(&self) -> &[String] {
        &self.incomplete
    }

    fn closure_of(&self, root: usize) -> Vec<usize> {
        let mut seen = vec![false; self.nodes.len()];
        let mut stack: Vec<usize> = Vec::with_capacity(16);
        stack.push(root);
        stack.extend(self.ambient.iter().copied());
        let mut out = Vec::new();
        while let Some(n) = stack.pop() {
            if std::mem::replace(&mut seen[n], true) {
                continue;
            }
            out.push(n);
            stack.extend(self.nodes[n].edges.iter().copied());
        }
        out
    }
}

/// What a root's reach means for the whole-program rules.
struct ReachFacts {
    /// When the reach handles source positions: a hash of every reached
    /// node's exact text and position.
    positions: Option<u128>,
    /// The mutable globals reached, and [`EXTERNAL_STATE`] if reached.
    reads_mutable: Vec<String>,
    /// What of `reads_mutable` the reach can change: every mutable global
    /// (a method call on one can do either), and [`EXTERNAL_STATE`] if
    /// anything reached writes it.
    writes_mutable: Vec<String>,
    /// Whether anything reached reads environment variables.
    reads_environment: bool,
}

/// The toolchain a snapshot belongs to.
fn toolchain() -> String {
    format!("baml {}", baml_version::CANONICAL_VERSION)
}

// ─────────────────────────────────────────────────────────────────────────────
// Building
// ─────────────────────────────────────────────────────────────────────────────

/// Where a declaration's location lands.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Target<'db> {
    Function(FunctionLoc<'db>),
    Class(ClassLoc<'db>),
    Enum(EnumLoc<'db>),
    Interface(InterfaceLoc<'db>),
    TypeAlias(TypeAliasLoc<'db>),
    Let(LetLoc<'db>),
    Impl(ImplLoc<'db>),
}

struct Builder<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    nodes: Vec<Node>,
    /// Every source location of the package, to its node.
    loc_node: FxHashMap<Target<'db>, usize>,
    /// A declaration's simple name, to every node declaring it.
    by_name: FxHashMap<String, Vec<usize>>,
    /// A declaration's namespace and name, to every node declaring it.
    by_scope: FxHashMap<(Vec<Name>, Name), Vec<usize>>,
    /// Each node's namespace.
    namespaces: Vec<Vec<Name>>,
    /// A nominal type's namespace and name, to its node.
    by_type: FxHashMap<(Vec<Name>, Name), Vec<usize>>,
    /// The bodies each node owns.
    bodies: Vec<Vec<BodyOwnerId<'db>>>,
    /// Each file's test registrar.
    registrars: Vec<Registrar<'db>>,
    /// The paths each node writes: a bare name, or `a.b.c`.
    paths: Vec<Vec<Vec<String>>>,
    impl_headers: Vec<ImplHeader>,
    /// The locations of the file being read, as they are given nodes.
    placed: Vec<(Target<'db>, usize)>,
    incomplete: BTreeSet<String>,
    /// Each standard-library function's own effect and direct callees.
    stdlib_direct: FxHashMap<FunctionLoc<'db>, (Flags, Vec<FunctionRef<'db>>)>,
    /// Each standard-library function's effect, through everything it calls.
    stdlib_totals: FxHashMap<FunctionLoc<'db>, Flags>,
    /// Every standard-library impl method, by the type it is for.
    /// Built on first use.
    stdlib_impls: Option<FxHashMap<DeclName, Vec<FunctionLoc<'db>>>>,
}

impl<'db> Builder<'db> {
    fn new(db: &'db dyn baml_compiler2_hir::Db, package: SourceRoot) -> Self {
        Self {
            db,
            package,
            nodes: Vec::new(),
            loc_node: FxHashMap::default(),
            by_name: FxHashMap::default(),
            by_scope: FxHashMap::default(),
            namespaces: Vec::new(),
            by_type: FxHashMap::default(),
            bodies: Vec::new(),
            registrars: Vec::new(),
            paths: Vec::new(),
            impl_headers: Vec::new(),
            placed: Vec::new(),
            incomplete: BTreeSet::new(),
            stdlib_direct: FxHashMap::default(),
            stdlib_totals: FxHashMap::default(),
            stdlib_impls: None,
        }
    }

    fn build(mut self) -> ImpactGraph {
        let db = self.db;
        let mut files: Vec<(String, SourceFile)> = self
            .package
            .files(db)
            .iter()
            .map(|&file| (path_key(&root_relative_path(db, file)), file))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let mut key_counts: FxHashMap<String, usize> = FxHashMap::default();
        for (rel, file) in &files {
            self.add_file(rel, *file, &mut key_counts);
        }
        // Nodes are numbered in file order, then source order.
        let (mut classes, mut enums) = (0, 0);
        for node in &mut self.nodes {
            let counter = match node.kind {
                NodeKind::Class => &mut classes,
                NodeKind::Enum => &mut enums,
                _ => continue,
            };
            node.ordinal = *counter;
            *counter += 1;
        }
        let sources = {
            let mut h = Xxh3::new();
            for (rel, file) in &files {
                h.update(rel.as_bytes());
                h.update(&[0]);
                h.update(file.text(db).as_bytes());
                h.update(&[0]);
            }
            Fingerprint(h.digest128())
        };

        let mut ambient = Vec::new();
        // Names.
        let mut edges: Vec<FxHashSet<usize>> = (0..self.nodes.len())
            .map(|node| self.named_by(node))
            .collect();
        // Inference.
        for node in 0..self.nodes.len() {
            for owner in std::mem::take(&mut self.bodies[node]) {
                self.add_body_edges(owner, &Route::Node(node), &mut edges)
                    .expect("every part of a body belongs to its node");
            }
        }
        for Registrar {
            function: registrar,
            rel,
            tests,
        } in std::mem::take(&mut self.registrars)
        {
            let map = baml_compiler2_hir::body::function_body_source_map(db, registrar);
            let Some(map) = map else {
                self.incomplete
                    .insert(format!("the tests of `{rel}` have no source map"));
                continue;
            };
            let route = Route::Tests {
                map: &map,
                tests: &tests,
            };
            if let Err(span) =
                self.add_body_edges(BodyOwnerId::Function(registrar), &route, &mut edges)
            {
                self.incomplete.insert(format!(
                    "code at {span:?} in the tests of `{rel}` belongs to no test"
                ));
            }
        }
        // Dispatch.
        for header in std::mem::take(&mut self.impl_headers) {
            let mut mentioned = false;
            for name in &header.names {
                for &target in self.by_name.get(name).into_iter().flatten() {
                    if matches!(
                        self.nodes[target].kind,
                        NodeKind::Class
                            | NodeKind::Enum
                            | NodeKind::Interface
                            | NodeKind::TypeAlias
                    ) {
                        edges[target].insert(header.node);
                        mentioned = true;
                    }
                }
            }
            if !mentioned {
                ambient.push(header.node);
            }
        }
        for (node, set) in edges.into_iter().enumerate() {
            let mut list: Vec<usize> = set.into_iter().filter(|&t| t != node).collect();
            list.sort_unstable();
            self.nodes[node].edges = list;
        }
        for (node, n) in self.nodes.iter().enumerate() {
            if n.kind == NodeKind::Synthetic {
                ambient.push(node);
            }
        }
        ambient.sort_unstable();
        ambient.dedup();

        let init_order = {
            let plan = baml_compiler2_hir_ty::globals::package_global_init_plan(db, self.package);
            let mut h = Xxh3::new();
            for binding in &plan.order {
                if let Some(&node) = self.loc_node.get(&Target::Let(*binding)) {
                    h.update(self.nodes[node].key.as_bytes());
                    h.update(&[0]);
                }
            }
            Fingerprint(h.digest128())
        };

        ImpactGraph {
            nodes: self.nodes,
            ambient,
            incomplete: self.incomplete.into_iter().collect(),
            init_order,
            sources,
        }
    }

    fn add_file(&mut self, rel: &str, file: SourceFile, key_counts: &mut FxHashMap<String, usize>) {
        let db = self.db;
        if !baml_parser::typed_parse_errors(db, file).is_empty() {
            self.incomplete.insert(format!("`{rel}` has syntax errors"));
        }
        let text = file.text(db).as_str();
        let tokens = baml_syntax::lexer::lex(text);
        let namespace = file_package(db, file).namespace_path;

        // Top-level declarations, with the locations that fold into them.
        let mut candidates: Vec<(Segment, Vec<Target<'db>>)> = Vec::new();
        let mut nested: Vec<(TextRange, Target<'db>)> = Vec::new();
        let mut synthetic: Vec<Target<'db>> = Vec::new();
        let mut init_test: Option<FunctionLoc<'db>> = None;

        for &function in file_functions(db, file) {
            let data = function_data(db, function);
            let span = function_source_map(db, function).span;
            if data.metadata.origin == FunctionOrigin::TestInitializer {
                init_test = Some(function);
                continue;
            }
            if span.is_empty() {
                synthetic.push(Target::Function(function));
                continue;
            }
            if method_owner(db, function).is_some()
                || matches!(
                    data.metadata.origin,
                    FunctionOrigin::Companion | FunctionOrigin::AutoDerive
                )
            {
                nested.push((span, Target::Function(function)));
                continue;
            }
            candidates.push((
                segment(NodeKind::Function, data.name.to_string(), span),
                vec![Target::Function(function)],
            ));
        }
        for &class in file_classes(db, file) {
            let span = class_source_map(db, class).span;
            let name = class_data(db, class).name.to_string();
            candidates.push((
                segment(NodeKind::Class, name, span),
                vec![Target::Class(class)],
            ));
        }
        for &item in file_enums(db, file) {
            let span = enum_source_map(db, item).span;
            let name = enum_data(db, item).name.to_string();
            candidates.push((
                segment(NodeKind::Enum, name, span),
                vec![Target::Enum(item)],
            ));
        }
        for &item in file_interfaces(db, file) {
            let span = interface_source_map(db, item).span;
            let name = interface_data(db, item).name.to_string();
            candidates.push((
                segment(NodeKind::Interface, name, span),
                vec![Target::Interface(item)],
            ));
        }
        for &item in file_type_aliases(db, file) {
            let span = type_alias_source_map(db, item).span;
            let name = type_alias_data(db, item).name.to_string();
            candidates.push((
                segment(NodeKind::TypeAlias, name, span),
                vec![Target::TypeAlias(item)],
            ));
        }
        for &item in file_lets(db, file) {
            let span = let_source_map(db, item).span;
            let name = let_data(db, item).name.to_string();
            candidates.push((
                segment(NodeKind::Global, name, span),
                vec![Target::Let(item)],
            ));
        }
        for &item in file_impls(db, file) {
            let span = impl_block_source_map(db, item).span;
            if span.is_empty() {
                synthetic.push(Target::Impl(item));
                continue;
            }
            let header_end = tokens
                .iter()
                .find(|&idx| {
                    let r = tokens.range(idx);
                    r.start() >= span.start()
                        && r.end() <= span.end()
                        && tokens.kind(idx) == TokenKind::LBrace
                })
                .map_or(span.end(), |idx| tokens.range(idx).start());
            let header = significant_text(&tokens, text, TextRange::new(span.start(), header_end));
            let mut seg = segment(NodeKind::Impl, header, span);
            seg.header_end = Some(header_end);
            candidates.push((seg, vec![Target::Impl(item)]));
        }
        let tree = baml_parser::typed_tree(db, file);
        let file_key = baml_compiler2_ast::init_test_key_from_path(&root_relative_path(db, file));
        for (index, decl) in baml_compiler2_ast::lower_tree::test_decls(&tree)
            .into_iter()
            .enumerate()
        {
            let name = text[decl.name_range].trim().to_string();
            let mut seg = segment(NodeKind::Test, name, decl.range);
            seg.site = Some(baml_compiler2_ast::test_site_key(Some(&file_key), index));
            candidates.push((seg, Vec::new()));
        }

        // Outermost spans become nodes; anything inside one folds into it.
        candidates.sort_by(|a, b| {
            a.0.span
                .start()
                .cmp(&b.0.span.start())
                .then(b.0.span.end().cmp(&a.0.span.end()))
                .then(a.0.kind.cmp(&b.0.kind))
        });
        let mut file_nodes: Vec<(TextRange, usize)> = Vec::new();
        let mut tests: Vec<(TextRange, usize)> = Vec::new();
        let mut previous_end = TextSize::from(0);
        for (mut seg, targets) in candidates {
            if let Some(&(outer, node)) = file_nodes.last()
                && outer.contains_range(seg.span)
            {
                for target in targets {
                    self.place(target, node);
                }
                continue;
            }
            seg.owned_start = previous_end.min(seg.span.start());
            previous_end = seg.span.end();
            let node = self.push_node(rel, &namespace, &seg, &tokens, text, key_counts);
            for target in targets {
                self.place(target, node);
            }
            if seg.kind == NodeKind::Test {
                tests.push((seg.span, node));
            }
            file_nodes.push((seg.span, node));
        }
        if let Some(init) = init_test {
            self.registrars.push(Registrar {
                function: init,
                rel: rel.to_string(),
                tests,
            });
        }
        for (span, target) in nested {
            // `file_nodes` is sorted and disjoint: the last one starting at or
            // before `span` is the only one that can contain it.
            let at = file_nodes.partition_point(|(outer, _)| outer.start() <= span.start());
            let node = at
                .checked_sub(1)
                .map(|i| file_nodes[i])
                .filter(|(outer, _)| outer.contains_range(span))
                .map(|(_, node)| node);
            match node {
                Some(node) => {
                    self.place(target, node);
                }
                None => synthetic.push(target),
            }
        }
        // Code outside every declaration this analysis recognizes, and the
        // declarations the compiler synthesizes, go to one node per file that
        // every root reaches: a change to either selects every test.
        let unowned = unowned_tokens(&tokens, &file_nodes);
        if !synthetic.is_empty() || !unowned.is_empty() {
            let seg = Segment {
                kind: NodeKind::Synthetic,
                name: "unowned".to_string(),
                span: TextRange::empty(TextSize::from(0)),
                owned_start: TextSize::from(0),
                header_end: None,
                site: None,
            };
            let node = self.push_node(rel, &namespace, &seg, &tokens, text, key_counts);
            let (fingerprint, paths) = tokens_fingerprint(&tokens, text, &unowned);
            self.nodes[node].text = fingerprint;
            self.paths[node] = paths;
            for target in synthetic {
                self.place(target, node);
            }
        }

        // Bodies, now that every location has a node.
        for (target, node) in std::mem::take(&mut self.placed) {
            match target {
                Target::Function(function) => {
                    self.bodies[node].push(BodyOwnerId::Function(function));
                    let has_defaults =
                        baml_compiler2_hir::signature::function_parameter_defaults(db, function)
                            .params
                            .iter()
                            .any(Option::is_some);
                    if has_defaults {
                        self.bodies[node].push(BodyOwnerId::ParameterDefaults(function));
                    }
                }
                Target::Let(binding) => {
                    self.bodies[node].push(BodyOwnerId::Let(binding));
                    self.nodes[node].mutable_global = global_is_mutable(db, binding);
                }
                _ => {}
            }
        }
    }

    /// The nodes `node`'s paths can name. A bare name, or the first segment
    /// of a path, resolves only in the namespace it is written in; any other
    /// namespace of the package is reachable only as `root.a.b.Item`. No
    /// `use` brings another namespace's names into scope.
    fn named_by(&self, node: usize) -> FxHashSet<usize> {
        let mut out = FxHashSet::default();
        let namespace = &self.namespaces[node];
        let mut key = (Vec::new(), Name::new(""));
        for path in &self.paths[node] {
            key.0.clone_from(namespace);
            key.1 = Name::new(&path[0]);
            if let Some(nodes) = self.by_scope.get(&key) {
                out.extend(nodes.iter().copied());
            }
            if path[0] == "root" {
                // `root.a.b.X.member`: every split into a namespace and an
                // item.
                for i in 1..path.len() {
                    key.0 = path[1..i].iter().map(Name::new).collect();
                    key.1 = Name::new(&path[i]);
                    if let Some(nodes) = self.by_scope.get(&key) {
                        out.extend(nodes.iter().copied());
                    }
                }
            }
        }
        out
    }

    fn place(&mut self, target: Target<'db>, node: usize) {
        self.loc_node.insert(target, node);
        self.placed.push((target, node));
    }

    fn push_node(
        &mut self,
        rel: &str,
        namespace: &[Name],
        seg: &Segment,
        tokens: &baml_syntax::token::Tokens,
        text: &str,
        key_counts: &mut FxHashMap<String, usize>,
    ) -> usize {
        let base_key = format!("{rel}::{}:{}", seg.kind.tag(), seg.name);
        let count = key_counts.entry(base_key.clone()).or_insert(0);
        let key = if *count == 0 {
            base_key
        } else {
            format!("{base_key}#{count}")
        };
        *count += 1;
        let owned = TextRange::new(seg.owned_start, seg.span.end());
        let node = self.nodes.len();
        let (fingerprint, paths) = token_fingerprint(tokens, text, owned, seg.span.start());
        let positional = {
            let mut h = Xxh3::new();
            h.update(rel.as_bytes());
            h.update(&u32::from(seg.span.start()).to_le_bytes());
            let line = text[..usize::from(seg.span.start())].matches('\n').count();
            h.update(&line.to_le_bytes());
            h.update(text[owned].as_bytes());
            Fingerprint(h.digest128())
        };
        let display = match seg.kind {
            NodeKind::Test => format!("{rel}: test {}", seg.name),
            kind => format!("{rel}: {} {}", kind.tag(), seg.name),
        };
        self.nodes.push(Node {
            key,
            kind: seg.kind,
            display,
            text: fingerprint,
            positional,
            edges: Vec::new(),
            flags: Flags::default(),
            mutable_global: false,
            ordinal: 0,
            site: seg.site.clone(),
            span: seg.span,
        });
        self.bodies.push(Vec::new());
        self.paths.push(paths);
        self.namespaces.push(namespace.to_vec());
        // An `implements` block's header names are recorded for dispatch.
        if let Some(header_end) = seg.header_end {
            let header = TextRange::new(seg.span.start(), header_end);
            let names = identifiers(tokens, text, header);
            self.impl_headers.push(ImplHeader { node, names });
        }
        match seg.kind {
            NodeKind::Function
            | NodeKind::Class
            | NodeKind::Enum
            | NodeKind::Interface
            | NodeKind::TypeAlias
            | NodeKind::Global => {
                self.by_name.entry(seg.name.clone()).or_default().push(node);
                self.by_scope
                    .entry((namespace.to_vec(), Name::new(&seg.name)))
                    .or_default()
                    .push(node);
            }
            NodeKind::Impl | NodeKind::Test | NodeKind::Synthetic => {}
        }
        if matches!(
            seg.kind,
            NodeKind::Class | NodeKind::Enum | NodeKind::Interface | NodeKind::TypeAlias
        ) {
            self.by_type
                .entry((namespace.to_vec(), Name::new(&seg.name)))
                .or_default()
                .push(node);
        }
        node
    }

    /// The edges and flags `owner`'s inference gives the nodes `route` sends
    /// its expressions and patterns to. `Err` with the span of an expression
    /// or pattern no node owns.
    fn add_body_edges(
        &mut self,
        owner: BodyOwnerId<'db>,
        route: &Route<'_>,
        edges: &mut [FxHashSet<usize>],
    ) -> Result<(), TextRange> {
        let db = self.db;
        let inference: &InferenceResult<'db> = baml_compiler2_hir_ty::infer::infer_body(db, owner);
        let mut flags: FxHashMap<usize, Flags> = FxHashMap::default();
        let mut stray = None;
        let mut sink = |node: Result<Option<usize>, TextRange>| match node {
            Ok(node) => node,
            Err(span) => {
                stray.get_or_insert(span);
                None
            }
        };

        for (&expr, ty) in &inference.type_of_expr {
            if let Some(node) = sink(route.expr(expr)) {
                self.add_type(ty, &mut edges[node], flags.entry(node).or_default());
            }
        }
        for (&pat, ty) in &inference.type_of_pat {
            if let Some(node) = sink(route.pat(pat)) {
                self.add_type(ty, &mut edges[node], flags.entry(node).or_default());
            }
        }
        for (&expr, resolution) in &inference.member_resolutions {
            if let Some(node) = sink(route.expr(expr)) {
                self.add_resolution(resolution, &mut edges[node], flags.entry(node).or_default());
            }
        }
        for (&expr, path) in &inference.path_resolutions {
            if let Some(node) = sink(route.expr(expr)) {
                let node_flags = flags.entry(node).or_default();
                for segment in &path.segments {
                    self.add_type(&segment.ty, &mut edges[node], node_flags);
                    if let Some(resolution) = &segment.resolution {
                        self.add_resolution(resolution, &mut edges[node], node_flags);
                    }
                }
            }
        }
        for (&expr, root) in &inference.global_roots {
            if let Some(node) = sink(route.expr(expr)) {
                match root.binding {
                    DeclRef::Source(binding) => {
                        self.add_target(Target::Let(binding), &mut edges[node]);
                    }
                    DeclRef::External(binding) => {
                        self.check_external_root(binding.head(db).root());
                    }
                }
            }
        }
        for (node, f) in flags {
            let n = &mut self.nodes[node].flags;
            n.current_package |= f.current_package;
            n.position_sensitive |= f.position_sensitive;
            n.external_read |= f.external_read;
            n.external_write |= f.external_write;
            n.reads_environment |= f.reads_environment;
        }
        stray.map_or(Ok(()), Err)
    }

    fn add_resolution(
        &mut self,
        resolution: &MemberResolution<'db>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
    ) {
        let db = self.db;
        match resolution {
            MemberResolution::Field { class, .. } => match class {
                DeclRef::Source(class) => self.add_target(Target::Class(*class), edges),
                DeclRef::External(class) => self.check_external_root(class.head(db).root()),
            },
            MemberResolution::Variant { enum_loc, .. } => match enum_loc {
                DeclRef::Source(item) => self.add_target(Target::Enum(*item), edges),
                DeclRef::External(item) => self.check_external_root(item.head(db).root()),
            },
            MemberResolution::Free { func } => self.add_function(*func, edges, flags),
            MemberResolution::Method { callee, .. } => {
                match callee {
                    MethodCallee::Inherent(func) => self.add_function(*func, edges, flags),
                    MethodCallee::Virtual {
                        interface, view, ..
                    } => {
                        self.add_interface(*interface, edges);
                        self.add_type(view, edges, flags);
                    }
                    MethodCallee::Concrete {
                        impl_block,
                        func,
                        frame_type_args,
                    } => {
                        match impl_block {
                            DeclRef::Source(block) => self.add_target(Target::Impl(*block), edges),
                            DeclRef::External(block) => self.check_external_root(block.package(db)),
                        }
                        self.add_function(*func, edges, flags);
                        for ty in frame_type_args {
                            self.add_type(ty, edges, flags);
                        }
                    }
                }
                if let Some(callable) = callee.callable(db) {
                    self.add_function(callable, edges, flags);
                }
            }
            MemberResolution::InterfaceVirtualField {
                interface, view, ..
            } => {
                self.add_interface(*interface, edges);
                self.add_type(view, edges, flags);
            }
        }
    }

    fn add_interface(
        &mut self,
        interface: baml_compiler2_hir_ty::extern_loc::InterfaceRef<'db>,
        edges: &mut FxHashSet<usize>,
    ) {
        match interface {
            DeclRef::Source(item) => self.add_target(Target::Interface(item), edges),
            DeclRef::External(item) => self.check_external_root(item.head(self.db).root()),
        }
    }

    fn add_function(
        &mut self,
        func: FunctionRef<'db>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
    ) {
        let db = self.db;
        let (root, namespace) = match func {
            DeclRef::Source(function) => {
                let file = function.file(db);
                let root = file.source_root(db);
                if root == self.package {
                    self.add_target(Target::Function(function), edges);
                    return;
                }
                (root, file_package(db, file).namespace_path)
            }
            DeclRef::External(function) => {
                let head = match function.slot(db) {
                    ExternalCallTarget::Free { function } => function,
                    ExternalCallTarget::Method { class, .. } => class,
                    ExternalCallTarget::Interface { interface, .. } => interface,
                };
                (function.package(db), head.namespace().clone())
            }
        };
        self.check_external_root(root);
        flags.merge(namespace_flags(db, func, root, &namespace));
        if let DeclRef::Source(function) = func {
            if root.kind(db) == SourceRootKind::Stdlib {
                flags.merge(self.stdlib_effects(function));
            }
        }
        if is_current_package(db, func) {
            flags.current_package = true;
            // Through the package, any function can run, including ones that
            // reach files or the network only through reflection.
            flags.external_write = true;
        }
        if is_runtime_compile(db, func) {
            // Code compiled from a string at run time is not analyzed, and it
            // can do anything: write files, read environment variables.
            flags.external_write = true;
            flags.reads_environment = true;
        }
    }

    /// What calling `function`, a standard-library function, can do: the
    /// effects of every standard-library function it can call, followed down
    /// to the builtins. Interface calls inside the standard library are not
    /// followed; their receivers come from the caller, whose own calls (such
    /// as opening the file) already carry the effect.
    fn stdlib_effects(&mut self, function: FunctionLoc<'db>) -> Flags {
        if let Some(&total) = self.stdlib_totals.get(&function) {
            return total;
        }
        let db = self.db;
        let mut total = Flags::default();
        let mut seen = FxHashSet::default();
        let mut stack = vec![function];
        while let Some(next) = stack.pop() {
            if !seen.insert(next) {
                continue;
            }
            let (own, callees) = self.stdlib_direct(next);
            total.merge(own);
            for callee in callees {
                match callee {
                    DeclRef::Source(callee) => {
                        // A call back into the package is reached through the
                        // package's own edges.
                        if callee.file(db).source_root(db).kind(db) == SourceRootKind::Stdlib {
                            stack.push(callee);
                        }
                    }
                    DeclRef::External(_) => {
                        let (root, namespace) = external_function_scope(db, callee);
                        total.merge(namespace_flags(db, callee, root, &namespace));
                    }
                }
            }
        }
        self.stdlib_totals.insert(function, total);
        total
    }

    /// The methods of every standard-library `implements` block for the
    /// class or enum `name`. A virtual call lands in one of them only on a
    /// value of that type, and whatever produced the value names the type,
    /// so code that names a type reaches its implementations.
    fn stdlib_type_impls(&mut self, name: &DeclName) -> Vec<FunctionLoc<'db>> {
        let db = self.db;
        let index = self.stdlib_impls.get_or_insert_with(|| {
            let lang = baml_compiler2_hir::package::lang_roots(db);
            let mut index: FxHashMap<DeclName, Vec<FunctionLoc<'db>>> = FxHashMap::default();
            for root in LangPackage::ALL.into_iter().filter_map(|p| lang.get(p)) {
                for &block in baml_compiler2_hir_ty::interfaces::package_impl_locs(db, root) {
                    let Ok(data) = baml_compiler2_hir_ty::interfaces::impl_data(db, block).as_ref()
                    else {
                        continue;
                    };
                    if let Ty::Class(for_name, _) | Ty::Enum(for_name) = &data.for_ty_pattern {
                        index
                            .entry(for_name.clone())
                            .or_default()
                            .extend(data.methods.iter().copied());
                    }
                }
            }
            index
        });
        index.get(name).cloned().unwrap_or_default()
    }

    /// One standard-library function's own effect and the functions it calls.
    fn stdlib_direct(&mut self, function: FunctionLoc<'db>) -> (Flags, Vec<FunctionRef<'db>>) {
        if let Some(direct) = self.stdlib_direct.get(&function) {
            return direct.clone();
        }
        let db = self.db;
        let func = DeclRef::Source(function);
        let mut own = Flags::default();
        let mut callees = Vec::new();
        match &*baml_compiler2_hir::body::function_body(db, function) {
            FunctionBody::Builtin(BuiltinKind::Io) => {
                let root = function.file(db).source_root(db);
                let lang = baml_compiler2_hir::package::lang_roots(db);
                let package = LangPackage::ALL
                    .into_iter()
                    .find(|&package| lang.is(package, root));
                let namespace = file_package(db, function.file(db)).namespace_path;
                let name = callable_display_name(db, func);
                own.merge(match package {
                    Some(package) => io_builtin_effect(package, &namespace, name.as_str()).flags(),
                    None => IoEffect::OutsideWrite.flags(),
                });
            }
            FunctionBody::Builtin(_) | FunctionBody::Missing => {}
            FunctionBody::Expr(_) => {
                for owner in [
                    BodyOwnerId::Function(function),
                    BodyOwnerId::ParameterDefaults(function),
                ] {
                    let inference = baml_compiler2_hir_ty::infer::infer_body(db, owner);
                    // A function that handles error contexts can hand their
                    // source lines to its caller inside another value (the
                    // `Panicked` that `future.all_settled` returns).
                    let lang = baml_compiler2_hir::package::lang_roots(db);
                    let mut named = FxHashSet::default();
                    for ty in inference
                        .type_of_expr
                        .values()
                        .chain(inference.type_of_pat.values())
                    {
                        walk_ty(ty, &mut |ty| {
                            if let Ty::Class(name, _) | Ty::Enum(name) = ty {
                                if is_position_type(lang, name) {
                                    own.position_sensitive = true;
                                }
                                named.insert(name.clone());
                            }
                        });
                    }
                    // `int.random` calls `Rng.random_int` on the
                    // `SystemRandom` its default argument makes.
                    for name in named {
                        callees.extend(
                            self.stdlib_type_impls(&name)
                                .into_iter()
                                .map(DeclRef::Source),
                        );
                    }
                    for resolution in inference.member_resolutions.values() {
                        resolution_callees(db, resolution, &mut callees);
                    }
                    for path in inference.path_resolutions.values() {
                        for segment in &path.segments {
                            if let Some(resolution) = &segment.resolution {
                                resolution_callees(db, resolution, &mut callees);
                            }
                        }
                    }
                }
            }
        }
        if is_current_package(db, func) {
            own.current_package = true;
            own.external_write = true;
        }
        if is_runtime_compile(db, func) {
            own.external_write = true;
            own.reads_environment = true;
        }
        self.stdlib_direct.insert(function, (own, callees.clone()));
        (own, callees)
    }

    fn add_target(&mut self, target: Target<'db>, edges: &mut FxHashSet<usize>) {
        let db = self.db;
        if let Some(&node) = self.loc_node.get(&target) {
            edges.insert(node);
            return;
        }
        let file = target_file(db, target);
        let root = file.source_root(db);
        if root == self.package {
            // Every location of this package was given a node when its file
            // was read, and every file is read before edges are built.
            self.incomplete.insert(format!(
                "a declaration in `{}` has no node",
                path_key(&root_relative_path(db, file))
            ));
        } else {
            self.check_external_root(root);
        }
    }

    /// A reference out of the package: the standard library is part of the
    /// toolchain; anything else is a dependency the snapshot does not cover.
    fn check_external_root(&mut self, root: SourceRoot) {
        if root == self.package {
            return;
        }
        if root.kind(self.db) != SourceRootKind::Stdlib {
            self.incomplete.insert(format!(
                "the package depends on `{}`, which is not analyzed",
                root.path(self.db).display()
            ));
        }
    }

    fn add_type(&mut self, ty: &Ty<DeclName>, edges: &mut FxHashSet<usize>, flags: &mut Flags) {
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        let mut external = Vec::new();
        let mut stdlib = Vec::new();
        walk_ty(ty, &mut |ty| {
            if let Ty::Class(name, _) | Ty::Enum(name) = ty
                && name.root() != self.package
            {
                stdlib.push(name.clone());
            }
            let name: Option<&DeclName> = match ty {
                Ty::Class(name, _)
                | Ty::Interface(name, _, _)
                | Ty::Enum(name)
                | Ty::EnumVariant(name, _)
                | Ty::TypeAlias(name) => Some(name),
                _ => None,
            };
            let Some(name) = name else {
                return;
            };
            if name.root() == self.package {
                if let Some(nodes) = self
                    .by_type
                    .get(&(name.namespace().clone(), name.name().clone()))
                {
                    edges.extend(nodes.iter().copied());
                } else if let Some(nodes) = self.by_name.get(name.name().as_str()) {
                    // Not where its namespace says: by name, wherever.
                    edges.extend(nodes.iter().copied());
                }
            } else if lang.is(LangPackage::Baml, name.root()) {
                // A type alone changes nothing; the calls that use it do.
                if is_external_state_namespace(name.namespace()) {
                    flags.external_read = true;
                }
                if is_environment_namespace(name.namespace()) {
                    flags.reads_environment = true;
                }
                if is_position_type(lang, name) {
                    flags.position_sensitive = true;
                }
            } else {
                external.push(name.root());
            }
        });
        for root in external {
            self.check_external_root(root);
        }
        // A standard-library value's implementations are not nodes; a virtual
        // call on it can land in one, so their effects count where the type
        // is named.
        for name in stdlib {
            for function in self.stdlib_type_impls(&name) {
                flags.merge(self.stdlib_effects(function));
            }
        }
    }
}

/// Which node an expression or pattern of a body belongs to.
enum Route<'a> {
    /// All of it belongs to one node.
    Node(usize),
    /// A file's test registrar: each part belongs to the test declaration
    /// whose source range contains it. Parts with no source (the
    /// registration glue the compiler synthesizes) belong to none.
    Tests {
        map: &'a AstSourceMap,
        tests: &'a [(TextRange, usize)],
    },
}

impl Route<'_> {
    fn expr(&self, expr: baml_compiler2_ast::ExprId) -> Result<Option<usize>, TextRange> {
        match self {
            Route::Node(node) => Ok(Some(*node)),
            Route::Tests { map, tests } => Self::test_at(tests, map.expr_span(expr)),
        }
    }

    fn pat(&self, pat: baml_compiler2_ast::PatId) -> Result<Option<usize>, TextRange> {
        match self {
            Route::Node(node) => Ok(Some(*node)),
            Route::Tests { map, tests } => Self::test_at(tests, map.pattern_span(pat)),
        }
    }

    fn test_at(tests: &[(TextRange, usize)], span: TextRange) -> Result<Option<usize>, TextRange> {
        if span.is_empty() {
            return Ok(None);
        }
        let at = tests.partition_point(|(range, _)| range.start() <= span.start());
        at.checked_sub(1)
            .map(|i| tests[i])
            .filter(|(range, _)| range.contains_range(span))
            .map(|(_, node)| Some(node))
            .ok_or(span)
    }
}

/// Independent facts about what a function does; each is a separate bit.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Default)]
struct Flags {
    /// Calls `reflect.Package.current()`.
    current_package: bool,
    /// Handles error-context values, which carry source positions.
    position_sensitive: bool,
    /// Reads state outside the engine (see [`EXTERNAL_STATE`]) without
    /// changing it: reading a file, listing a directory.
    external_read: bool,
    /// Can change state outside the engine: writing files, network requests,
    /// subprocesses, named locks.
    external_write: bool,
    /// Reads environment variables through `baml.env`, which can change
    /// between runs without any source change.
    reads_environment: bool,
}

/// The pseudo-global standing for state outside the engine that tests share
/// within one run: files, subprocesses, sockets, and the named locks of
/// `baml.sync`. A root that touches any of it shares it with every other.
pub(crate) const EXTERNAL_STATE: &str = "$external-state";

/// The namespaces of the `baml` package whose functions and types reach
/// [`EXTERNAL_STATE`].
const EXTERNAL_STATE_NAMESPACES: &[&str] = &[
    "fs", "io", "net", "http", "ws", "sys", "sync", "host", "glob", "archive",
];

/// Functions of those namespaces that read external state without changing
/// it. A test that only reads cannot affect another test; anything not listed
/// here counts as a write.
const READ_ONLY_FUNCTIONS: &[(&str, &str)] = &[
    ("fs", "exists"),
    ("fs", "size"),
    ("fs", "read"),
    ("fs", "read_dir"),
    ("fs", "metadata"),
    ("fs", "canonicalize"),
    // `File` methods; opening a file already counts as a write.
    ("fs", "text"),
    ("fs", "bytes"),
    ("glob", "new"),
    ("glob", "scan"),
    ("glob", "matches"),
    ("archive", "read_file"),
    ("archive", "entries"),
];

/// Functions of those namespaces that leave no state another test can read:
/// output, sleeping, and reading facts about the process.
const STATELESS_FUNCTIONS: &[(&str, &str)] = &[
    ("io", "print"),
    ("io", "println"),
    ("io", "eprint"),
    ("io", "eprintln"),
    ("sys", "sleep"),
    ("sys", "panic"),
    ("sys", "exit"),
    ("sys", "argv"),
    ("sys", "pid"),
    ("sys", "current_dir"),
    ("sys", "current_exe"),
    ("sys", "home_dir"),
    ("sys", "platform"),
    ("sys", "host_target"),
    ("sys", "host_info"),
    ("sys", "collect_garbage"),
];

/// What one `$rust_io_function` of the standard library does that another
/// test, or a later run, can observe. The standard library's own functions
/// are followed down to these builtins, so a wrapper such as `baml.csv.write`
/// counts as the file write it performs.
///
/// Anything not listed counts as [`IoEffect::OutsideWrite`], so a new builtin
/// makes its callers run on every edit until it is classified here.
fn io_builtin_effect(package: LangPackage, namespace: &[Name], name: &str) -> IoEffect {
    let ns = match namespace {
        [] => "",
        [ns, ..] => ns.as_str(),
    };
    match (package, ns, name) {
        // Output, sleeping, facts about the process, pure helpers that are
        // builtins for speed, and compiling for diagnostics.
        (LangPackage::Baml, "io", "print" | "println" | "eprint" | "eprintln")
        | (
            LangPackage::Baml,
            "sys",
            "_sleep" | "collect_garbage" | "current_dir" | "current_exe" | "home_dir" | "host_info"
            | "host_target" | "pid" | "platform",
        )
        | (LangPackage::Baml, "path", "_absolute" | "is_absolute" | "join" | "parent")
        | (LangPackage::Baml, "json", "_schema")
        | (
            LangPackage::Ai,
            _,
            "_render"
            | "build_output_format"
            | "get_return_type"
            | "reaches_media"
            | "render_output_format",
        )
        | (LangPackage::Reflect, _, "_compile") => IoEffect::None,
        // Reading files without changing them.
        (
            LangPackage::Baml,
            "fs",
            "exists" | "size" | "read" | "read_dir" | "metadata" | "canonicalize" | "bytes",
        )
        | (LangPackage::Baml, "glob", "matches" | "new" | "scan")
        | (LangPackage::Baml, "archive", "entries" | "read_file") => IoEffect::Read,
        // Changing files and named locks, which other tests in the run see.
        (LangPackage::Baml, "fs" | "archive" | "sync", _) => IoEffect::Write,
        // Inputs that can differ on the next run with no source change: the
        // environment, the clock, randomness, standard input, and the
        // engine's table of every test's running tasks (with source lines).
        (LangPackage::Baml, "env" | "random", _)
        | (
            LangPackage::Baml,
            "time",
            "now" | "_tz_offset_at" | "_tz_to_instant" | "system_timezone",
        )
        | (LangPackage::Baml, "io", "input")
        | (LangPackage::Baml, "future", "_task_report" | "_task_stack") => IoEffect::Outside,
        // Processes, sockets, HTTP and the host: both an outside input and
        // state other tests share. So is everything not classified above.
        _ => IoEffect::OutsideWrite,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IoEffect {
    None,
    Read,
    Write,
    Outside,
    OutsideWrite,
}

impl IoEffect {
    fn flags(self) -> Flags {
        let mut flags = Flags::default();
        match self {
            IoEffect::None => {}
            IoEffect::Read => flags.external_read = true,
            IoEffect::Write => flags.external_write = true,
            IoEffect::Outside => flags.reads_environment = true,
            IoEffect::OutsideWrite => {
                flags.external_write = true;
                flags.reads_environment = true;
            }
        }
        flags
    }
}

impl Flags {
    fn merge(&mut self, other: Flags) {
        self.current_package |= other.current_package;
        self.position_sensitive |= other.position_sensitive;
        self.external_read |= other.external_read;
        self.external_write |= other.external_write;
        self.reads_environment |= other.reads_environment;
    }
}

/// The functions a resolved member or path can call.
fn resolution_callees<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    resolution: &MemberResolution<'db>,
    out: &mut Vec<FunctionRef<'db>>,
) {
    match resolution {
        MemberResolution::Free { func } => out.push(*func),
        MemberResolution::Method { callee, .. } => {
            match callee {
                MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => {
                    out.push(*func);
                }
                MethodCallee::Virtual { .. } => {}
            }
            if let Some(callable) = callee.callable(db) {
                out.push(callable);
            }
        }
        MemberResolution::Field { .. }
        | MemberResolution::Variant { .. }
        | MemberResolution::InterfaceVirtualField { .. } => {}
    }
}

/// `baml.errors.Context`, `StackTrace` or `StackFrame`: values that carry
/// source positions.
fn is_position_type(lang: baml_base::LangRoots, name: &DeclName) -> bool {
    lang.is(LangPackage::Baml, name.root())
        && name.namespace().len() == 1
        && name.namespace()[0].as_str() == "errors"
        && matches!(
            name.name().as_str(),
            "Context" | "StackTrace" | "StackFrame"
        )
}

/// The package and namespace of a function served from a package interface.
fn external_function_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> (SourceRoot, Vec<Name>) {
    match func {
        DeclRef::Source(function) => {
            let file = function.file(db);
            (file.source_root(db), file_package(db, file).namespace_path)
        }
        DeclRef::External(function) => {
            let head = match function.slot(db) {
                ExternalCallTarget::Free { function } => function,
                ExternalCallTarget::Method { class, .. } => class,
                ExternalCallTarget::Interface { interface, .. } => interface,
            };
            (function.package(db), head.namespace().clone())
        }
    }
}

/// The effect of calling `func` judged by its namespace alone: the rule for
/// the function a call names directly, and for standard-library functions
/// whose bodies are not available.
fn namespace_flags(
    db: &dyn baml_compiler2_hir::Db,
    func: FunctionRef<'_>,
    root: SourceRoot,
    namespace: &[Name],
) -> Flags {
    let mut flags = Flags::default();
    let lang = baml_compiler2_hir::package::lang_roots(db);
    if lang.is(LangPackage::Baml, root) {
        let name = callable_display_name(db, func);
        if is_external_state_namespace(namespace)
            && !is_stateless_function(namespace, name.as_str())
        {
            if is_read_only_function(namespace, name.as_str()) {
                flags.external_read = true;
            } else {
                flags.external_write = true;
            }
        }
        if is_environment_namespace(namespace) {
            flags.reads_environment = true;
        }
    }
    flags
}

fn is_external_state_namespace(namespace: &[Name]) -> bool {
    namespace
        .first()
        .is_some_and(|ns| EXTERNAL_STATE_NAMESPACES.contains(&ns.as_str()))
}

/// `baml.env`: environment variables. `env.X` desugars to `baml.env.ref("X")`.
fn is_environment_namespace(namespace: &[Name]) -> bool {
    namespace.first().is_some_and(|ns| ns.as_str() == "env")
}

fn is_read_only_function(namespace: &[Name], name: &str) -> bool {
    matches!(namespace, [ns] if READ_ONLY_FUNCTIONS.contains(&(ns.as_str(), name)))
}

fn is_stateless_function(namespace: &[Name], name: &str) -> bool {
    matches!(namespace, [ns] if STATELESS_FUNCTIONS.contains(&(ns.as_str(), name)))
}

fn segment(kind: NodeKind, name: String, span: TextRange) -> Segment {
    Segment {
        kind,
        name,
        span,
        owned_start: span.start(),
        header_end: None,
        site: None,
    }
}

fn path_key(path: &std::path::Path) -> String {
    path.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn target_file(db: &dyn baml_compiler2_hir::Db, target: Target<'_>) -> SourceFile {
    match target {
        Target::Function(x) => x.file(db),
        Target::Class(x) => x.file(db),
        Target::Enum(x) => x.file(db),
        Target::Interface(x) => x.file(db),
        Target::TypeAlias(x) => x.file(db),
        Target::Let(x) => x.file(db),
        Target::Impl(x) => x.file(db),
    }
}

/// Whether `func` is `reflect.Package.current`.
fn is_current_package(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    callable_display_name(db, func).as_str() == "current"
        && callable_owner_type(db, func).is_some_and(|owner| {
            owner.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                LangPackage::Reflect,
                "Package",
            )
        })
}

/// The reflection calls that run code compiled at run time, which the analysis
/// never sees: `Package.compile` and `Session.eval`, and the `_finish` step
/// each uses to run what was compiled. `Package._compile` alone only compiles
/// and reports diagnostics, so it is not one of them.
fn is_runtime_compile(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    let name = callable_display_name(db, func);
    let lang = baml_compiler2_hir::package::lang_roots(db);
    callable_owner_type(db, func).is_some_and(|owner| {
        (matches!(name.as_str(), "compile" | "_finish")
            && owner.is_lang_root_type(lang, LangPackage::Reflect, "Package"))
            || (matches!(name.as_str(), "eval" | "_finish")
                && owner.is_lang_root_type(lang, LangPackage::Reflect, "Session"))
    })
}

/// Whether a global's value can change after `$init`: anything but a value
/// built only of immutable scalars (numbers, strings, booleans, `null` and
/// enum values). A function value is mutable: a closure can capture a list
/// or a counter its initializer built, and a bound method carries its
/// receiver, so tests calling it share whatever it changes.
fn global_is_mutable(db: &dyn baml_compiler2_hir::Db, binding: LetLoc<'_>) -> bool {
    match baml_compiler2_hir_ty::globals::global_value_type(db, binding) {
        Some(ty) => !is_immutable(&ty),
        None => true,
    }
}

fn is_immutable(ty: &Ty<DeclName>) -> bool {
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::Never => true,
        Ty::Union(members) => members.iter().all(is_immutable),
        _ => false,
    }
}

fn walk_ty(ty: &Ty<DeclName>, f: &mut dyn FnMut(&Ty<DeclName>)) {
    f(ty);
    ty.visit_children(&mut |child| walk_ty(child, f));
}

/// The fingerprint of `range`'s significant tokens, and the paths they
/// write. Newlines count only from `body_start` on, and a run of them counts
/// once.
fn token_fingerprint(
    tokens: &baml_syntax::token::Tokens,
    text: &str,
    range: TextRange,
    body_start: TextSize,
) -> (Fingerprint, Vec<Vec<String>>) {
    let mut h = Xxh3::new();
    let mut paths = Paths::default();
    let mut last_newline = true;
    // Whether a space or comment separates the next token from the previous
    // one on its line. The parser reads `a\n- 1` and `a\n-1` differently, so
    // whether tokens touch counts; how much space is between them does not.
    let mut gap = false;
    for idx in tokens.iter() {
        let r = tokens.range(idx);
        if r.start() < range.start() || r.end() > range.end() || r.is_empty() {
            continue;
        }
        let kind = tokens.kind(idx);
        // The parser counts a block comment that spans lines as a line break
        // (`a /* c\n */ -1` is two statements), so it hashes as one.
        let breaks_line = matches!(
            kind,
            TokenKind::BlockComment | TokenKind::UnclosedBlockComment
        ) && text[r].contains('\n');
        match kind {
            _ if breaks_line => {
                gap = false;
                if r.start() >= body_start && !last_newline {
                    h.update(b"\n");
                    last_newline = true;
                }
            }
            TokenKind::Whitespace
            | TokenKind::LineComment
            | TokenKind::BlockComment
            | TokenKind::UnclosedBlockComment => gap = true,
            TokenKind::Newline => {
                gap = false;
                if r.start() >= body_start && !last_newline {
                    h.update(b"\n");
                    last_newline = true;
                }
            }
            _ => {
                let s = &text[r];
                if gap && !last_newline {
                    h.update(b" ");
                }
                gap = false;
                h.update(&[kind as u8]);
                h.update(s.as_bytes());
                h.update(&[0xff]);
                last_newline = false;
                // A keyword after a dot is a namespace segment:
                // `root.class.Al` names the alias `Al` in `ns_class/`.
                let keyword_segment =
                    paths.after_dot && s.chars().all(|c| c.is_alphanumeric() || c == '_');
                if kind == TokenKind::Word
                    || baml_syntax::lexer::is_identifier(s)
                    || keyword_segment
                {
                    paths.segment(s);
                } else if kind == TokenKind::Dot {
                    paths.dot();
                } else {
                    paths.end();
                    // Comments and strings can name declarations too: a
                    // trace hook (`//baml:$trace=a.b`), a name in a string.
                    // Every path-shaped part counts.
                    paths.scan(s);
                }
            }
        }
    }
    (Fingerprint(h.digest128()), paths.finish())
}

/// The paths a run of tokens writes: identifiers joined by dots.
#[derive(Default)]
struct Paths {
    done: Vec<Vec<String>>,
    current: Vec<String>,
    after_dot: bool,
}

impl Paths {
    fn segment(&mut self, name: &str) {
        if !self.after_dot {
            self.end();
        }
        self.current.push(name.to_string());
        self.after_dot = false;
    }

    fn dot(&mut self) {
        if self.current.is_empty() || self.after_dot {
            self.end();
        } else {
            self.after_dot = true;
        }
    }

    fn end(&mut self) {
        if !self.current.is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
        self.after_dot = false;
    }

    /// The path-shaped parts of free text.
    fn scan(&mut self, text: &str) {
        let mut start = None;
        for (i, c) in text
            .char_indices()
            .chain(std::iter::once((text.len(), ' ')))
        {
            let ident = c.is_alphanumeric() || c == '_' || c == '$';
            match (start, ident) {
                (None, true) => start = Some(i),
                (Some(at), false) => {
                    let part = &text[at..i];
                    if part.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$') {
                        self.segment(part);
                    } else {
                        self.end();
                    }
                    start = None;
                    if c == '.' {
                        self.dot();
                    } else {
                        self.end();
                    }
                }
                _ => {}
            }
        }
        self.end();
    }

    fn finish(mut self) -> Vec<Vec<String>> {
        self.end();
        self.done.sort();
        self.done.dedup();
        self.done
    }
}

/// The significant tokens of a file that no declaration in `spans` (sorted,
/// disjoint) covers. Comments, doc comments (owned by the declaration they
/// precede) and separators do not count.
fn unowned_tokens(
    tokens: &baml_syntax::token::Tokens,
    spans: &[(TextRange, usize)],
) -> Vec<baml_syntax::token::TokenIdx> {
    let mut out = Vec::new();
    let mut next = 0;
    for idx in tokens.iter() {
        let range = tokens.range(idx);
        while next < spans.len() && spans[next].0.end() <= range.start() {
            next += 1;
        }
        if spans
            .get(next)
            .is_some_and(|(span, _)| span.contains_range(range))
        {
            continue;
        }
        let kind = tokens.kind(idx);
        if kind.is_trivia()
            || matches!(
                kind,
                TokenKind::DocComment
                    | TokenKind::DirectiveComment
                    | TokenKind::HeaderComment
                    | TokenKind::Semicolon
                    | TokenKind::Comma
            )
            || range.is_empty()
        {
            continue;
        }
        out.push(idx);
    }
    out
}

/// The fingerprint and the path-shaped parts of the tokens `indices`.
fn tokens_fingerprint(
    tokens: &baml_syntax::token::Tokens,
    text: &str,
    indices: &[baml_syntax::token::TokenIdx],
) -> (Fingerprint, Vec<Vec<String>>) {
    let mut h = Xxh3::new();
    let mut paths = Paths::default();
    for &idx in indices {
        let s = &text[tokens.range(idx)];
        h.update(&[tokens.kind(idx) as u8]);
        h.update(s.as_bytes());
        h.update(&[0xff]);
        paths.scan(s);
        paths.end();
    }
    (Fingerprint(h.digest128()), paths.finish())
}

/// The identifier tokens in `range`, in order.
fn identifiers(tokens: &baml_syntax::token::Tokens, text: &str, range: TextRange) -> Vec<String> {
    tokens
        .iter()
        .filter(|&idx| range.contains_range(tokens.range(idx)))
        .filter(|&idx| !tokens.kind(idx).is_trivia())
        .map(|idx| &text[tokens.range(idx)])
        .filter(|s| baml_syntax::lexer::is_identifier(s))
        .map(str::to_string)
        .collect()
}

/// `range`'s significant tokens joined by single spaces.
fn significant_text(tokens: &baml_syntax::token::Tokens, text: &str, range: TextRange) -> String {
    tokens
        .iter()
        .filter(|&idx| range.contains_range(tokens.range(idx)))
        .filter(|&idx| !tokens.kind(idx).is_trivia())
        .map(|idx| &text[tokens.range(idx)])
        .collect::<Vec<_>>()
        .join(" ")
}

// ─────────────────────────────────────────────────────────────────────────────
// Merkle hashing over strongly connected components
// ─────────────────────────────────────────────────────────────────────────────

struct Condensed {
    scc_of: Vec<usize>,
    /// Per component: the hash of it and everything it reaches.
    hash: Vec<Fingerprint>,
    /// Per node: its own key, fingerprint and the keys it links to.
    node_hash: Vec<Fingerprint>,
}

impl Condensed {
    fn new(nodes: &[Node]) -> Self {
        let node_hash: Vec<Fingerprint> = nodes
            .iter()
            .map(|n| {
                let mut h = Xxh3::new();
                h.update(n.kind.tag().as_bytes());
                h.update(&[0]);
                h.update(n.key.as_bytes());
                h.update(&[0]);
                h.update(&n.text.0.to_le_bytes());
                h.update(&[u8::from(n.mutable_global)]);
                h.update(&n.ordinal.to_le_bytes());
                let mut targets: Vec<&str> =
                    n.edges.iter().map(|&t| nodes[t].key.as_str()).collect();
                targets.sort_unstable();
                for t in targets {
                    h.update(t.as_bytes());
                    h.update(&[0]);
                }
                Fingerprint(h.digest128())
            })
            .collect();
        let (scc_of, components) = tarjan(nodes);
        // Tarjan emits components successors-first, so every component a
        // component links to is hashed before it.
        let mut hash = vec![Fingerprint(0); components.len()];
        for (c, members) in components.iter().enumerate() {
            let mut own: Vec<u128> = members.iter().map(|&n| node_hash[n].0).collect();
            own.sort_unstable();
            let mut succ: Vec<u128> = members
                .iter()
                .flat_map(|&n| nodes[n].edges.iter())
                .map(|&t| scc_of[t])
                .filter(|&s| s != c)
                .map(|s| hash[s].0)
                .collect();
            succ.sort_unstable();
            succ.dedup();
            let mut h = Xxh3::new();
            for x in own {
                h.update(&x.to_le_bytes());
            }
            h.update(b"->");
            for x in succ {
                h.update(&x.to_le_bytes());
            }
            hash[c] = Fingerprint(h.digest128());
        }
        Self {
            scc_of,
            hash,
            node_hash,
        }
    }
}

/// Iterative Tarjan: each node's component, and the components in the order
/// Tarjan completes them (every component after the ones it links to).
fn tarjan(nodes: &[Node]) -> (Vec<usize>, Vec<Vec<usize>>) {
    const UNVISITED: usize = usize::MAX;
    let n = nodes.len();
    let mut index = vec![UNVISITED; n];
    let mut low = vec![0; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut scc_of = vec![UNVISITED; n];
    let mut components: Vec<Vec<usize>> = Vec::new();
    let mut next = 0;
    for start in 0..n {
        if index[start] != UNVISITED {
            continue;
        }
        let mut work: Vec<(usize, usize)> = vec![(start, 0)];
        index[start] = next;
        low[start] = next;
        next += 1;
        stack.push(start);
        on_stack[start] = true;
        while let Some(&mut (v, ref mut edge)) = work.last_mut() {
            if let Some(&w) = nodes[v].edges.get(*edge) {
                *edge += 1;
                if index[w] == UNVISITED {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    work.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let c = components.len();
                let mut members = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    scc_of[w] = c;
                    members.push(w);
                    if w == v {
                        break;
                    }
                }
                components.push(members);
            }
        }
    }
    (scc_of, components)
}
