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

use std::collections::{BTreeMap, BTreeSet};

use baml_base::{LangPackage, Name, SourceFile, SourceRoot, SourceRootKind, line_index::LineIndex};
use baml_compiler2_ast::{
    AstSourceMap, BuiltinKind, EffectTags, Expr, FunctionOrigin, RustDirective, Stmt,
};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody},
    file_package::file_package,
    item_data::{
        MethodOwner, class_data, class_source_map, enum_data, enum_source_map, file_classes,
        file_enums, file_functions, file_impls, file_interfaces, file_lets, file_type_aliases,
        function_data, function_source_map, impl_block_source_map, interface_data,
        interface_source_map, let_data, let_source_map, method_owner, type_alias_data,
        type_alias_source_map,
    },
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    semantic_index::BindingId,
};
use baml_compiler2_hir_ty::{
    callable::{callable_display_name, callable_owner_type},
    effects::{Effects, Hole},
    extern_loc::FunctionRef,
    infer::{InferenceResult, MemberResolution, MethodCallee},
};
use baml_syntax::token::TokenKind;
use baml_type::{DeclName, Ty};
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::{TextRange, TextSize};
use xxhash_rust::xxh3::Xxh3;

use crate::{
    select::USES_OTHER_PACKAGES,
    snapshot::{
        Fingerprint, ImpactSnapshot, RootKind, RootSnapshot, UNKNOWN_EFFECTS, io_of_effects,
    },
};

/// Rust-code dirtiness for one package between two revisions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PackageRustImpact {
    /// No Rust inputs for this package changed.
    #[default]
    Clean,
    /// Rust inputs changed without item-level narrowing (Tier 1): every
    /// `rust function` and `rust class` in this package counts as changed.
    DirtyAll,
    /// Compiled symbol-closure diff (Tier 2): only these canonical BAML item
    /// paths within the package changed (for example `"root.parse_uuid"` or
    /// `"root.Counter.inc"`).
    DirtyItems(BTreeSet<String>),
}

/// Rust-code dirtiness across the packages of a database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RustImpact {
    /// Per-package Rust dirtiness, keyed by each package's [`SourceRoot`].
    /// Packages absent from the map are treated as [`PackageRustImpact::Clean`].
    pub packages: FxHashMap<SourceRoot, PackageRustImpact>,
}

impl RustImpact {
    /// Whether any package has dirty Rust code.
    pub fn is_empty(&self) -> bool {
        self.packages.values().all(|impact| {
            matches!(impact, PackageRustImpact::Clean)
                || matches!(impact, PackageRustImpact::DirtyItems(items) if items.is_empty())
        })
    }
}

/// Static facts about a package's test declarations, used to decide whether a
/// package with 0 selected tests can safely skip compilation and execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StaticTestFacts {
    /// Number of top-level `test` / `testset` declarations in this package.
    pub test_decl_count: usize,
    /// Whether any global initializer in this package (or its transitive
    /// dependencies) can reach `testing.registry` or `testing.TestRegistry`,
    /// which could register tests outside top-level `test`/`testset` blocks.
    pub has_dynamic_test_registration: bool,
    /// Whether any global initializer in this package (or its transitive
    /// dependencies) executes non-trivial code that could panic or throw at
    /// `$init` time (function call, throw, index, division/modulo, or effect).
    pub has_potentially_failing_init: bool,
    /// Whether test discovery (`baml test --list`) for this package could
    /// perform any impure side effect or invoke Rust code.
    ///
    /// True when `$init` or registration can fail, dynamic registration is
    /// reachable, analysis of the package closure is incomplete, or any
    /// `$init` (`Global`) or `TestSet` collector (or dynamically registered
    /// `Test`) transitively reaches an effect, Rust item, custom runner, or
    /// escaping collector. When `false`, `--list` runs only pure BAML (leaf
    /// `test` bodies do not execute during `--list`) and cannot mutate disk.
    pub has_impure_discovery: bool,
}

/// Coarse mutable type family tracked by typed-AST write analysis.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum MutatedKind {
    Class(DeclName),
    Array,
    Map,
    /// Conservative wildcard (unknown/generic/closure/unannotated-Rust write):
    /// intersects every mutable type.
    Any,
}

fn mut_kinds_intersect(a: &BTreeSet<MutatedKind>, b: &BTreeSet<MutatedKind>) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a.contains(&MutatedKind::Any) || b.contains(&MutatedKind::Any) {
        return true;
    }
    a.iter().any(|k| b.contains(k))
}

/// The analysis of one package (and its source-available dependencies) at one revision.
pub struct ImpactGraph {
    nodes: Vec<Node>,
    /// Nodes every root reaches (see the module docs).
    ambient: Vec<usize>,
    /// Why the analysis cannot vouch for a narrowed selection.
    incomplete: Vec<String>,
    init_order: Fingerprint,
    /// A hash of every source file's path and text.
    sources: Fingerprint,
    static_facts: StaticTestFacts,
}

/// One shared impact graph built over `1..N` target packages and all of their
/// transitive source-backed dependencies. Every unique [`SourceRoot`] in the
/// workspace is parsed, fingerprinted, and body-walked at most once, while
/// [`Self::snapshot_for`] projects a strictly isolated [`ImpactSnapshot`] over
/// a single target package's transitive closure.
pub struct WorkspaceImpactGraph {
    /// Direct non-stdlib dependency edges for every analyzed `SourceRoot`.
    deps: FxHashMap<SourceRoot, Vec<(String, SourceRoot)>>,
    /// All nodes across all analyzed `SourceRoot`s + reachable stdlib nodes.
    nodes: Vec<Node>,
    /// Owning `SourceRoot` of each node (`None` for stdlib nodes).
    node_roots: Vec<Option<SourceRoot>>,
    /// Base key suffix (`"{rel}::{kind}:{name}[#ord]"`) for remapping dep vs
    /// target keys in `snapshot_for`.
    node_local_keys: Vec<String>,
    /// Base display suffix (`"{rel}: {kind} {name}"`) for remapping dep vs
    /// target displays in `snapshot_for`.
    node_local_displays: Vec<String>,
    /// Label-independent positional digest (`rel`, span start, line, owned text)
    /// so `snapshot_for` recomputes `Node::positional` with the projected
    /// dependency label consistently across baseline and head graphs.
    node_local_positionals: Vec<u128>,
    /// Pre-computed `implements` headers tagged with their owning `SourceRoot`.
    impl_headers: Vec<(SourceRoot, ImplHeader)>,
    /// Per-`SourceRoot` incompleteness reasons.
    incomplete_by_root: FxHashMap<SourceRoot, BTreeSet<String>>,
    /// Per-`SourceRoot` source file digests `(rel, file_text_hash)` in sorted order.
    sources_by_root: FxHashMap<SourceRoot, Vec<(String, Fingerprint)>>,
    /// Per-`SourceRoot` global init order (node indices of `Global`s in plan order).
    init_order_by_root: FxHashMap<SourceRoot, Vec<usize>>,
    /// Per-target-root top-level test declaration count.
    test_decl_count_by_root: FxHashMap<SourceRoot, usize>,
    /// Target roots whose top-level `test`/`testset` registration (`$init_test`)
    /// could fail at discovery time (reserved `::` in literal name, non-literal
    /// name expression, or `with <runner>` expression).
    failing_registration_by_root: FxHashSet<SourceRoot>,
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
    TestSet,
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
            NodeKind::TestSet => "testset",
            NodeKind::Test => "test",
            NodeKind::Synthetic => "synthetic",
        }
    }
}

#[derive(Clone)]
#[allow(clippy::struct_excessive_bools)]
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
    /// What the calls in the node's code do outside the engine.
    effects: NodeEffects,
    /// The interface methods the node implements, by name: the node's code
    /// answers a virtual call to one.
    implements: BTreeSet<String>,
    /// For a global: whether its type can hold mutable state after `$init`.
    mutable_global: bool,
    /// For a mutable global: all mutable type families reachable from its type.
    global_mut_kinds: BTreeSet<MutatedKind>,
    /// Mutable type families mutated by this node's own expressions/calls.
    mutated: BTreeSet<MutatedKind>,
    /// Global nodes directly reassigned (`G = ...`) by this node.
    direct_global_writes: BTreeSet<usize>,
    /// Captured-local keys (`"$capture:..."`) read by this nested test/testset.
    captured_reads: BTreeSet<String>,
    /// Captured-local keys (`"$capture:..."`) directly written by this nested test/testset.
    captured_writes: BTreeSet<String>,
    /// Mutable type families associated with each captured-local key read by
    /// this node, checked against transitive `reach_mutated` in `compute_reach_facts`.
    captured_read_kinds: BTreeMap<String, BTreeSet<MutatedKind>>,
    /// For a class or enum: its index among the package's classes (or enums)
    /// in declaration order. The engine numbers them this way, and the
    /// number can show, as in a value's structural hash.
    ordinal: u32,
    /// For a test or testset: its runtime site key.
    site: Option<String>,
    /// For a nested test or testset: index of its enclosing `TestSet` node.
    parent: Option<usize>,
    /// For a testset: whether a `with <runner>` clause is attached.
    custom_runner: bool,
    /// For a testset: whether its collector parameter escapes or calls
    /// `testing.registry()` directly.
    collector_escapes: bool,
    /// For a test: whether its name expression is non-literal or a `with <runner>`
    /// clause is attached (evaluated during Phase 1 registration).
    dynamic_registration: bool,
    /// The declaration's span in its file; empty for the unowned node.
    span: TextRange,
    /// Its file, for a package node.
    file: Option<SourceFile>,
    /// Why it links to each of `edges`: a bit per [`EdgeKind`], parallel.
    kinds: Vec<u8>,
    /// A standard-library declaration the package reaches: part of the
    /// reach graph, never of a fingerprint (the toolchain covers the
    /// standard library) or of what the accessors list.
    stdlib: bool,
    /// Whether this node owns any user `rust function` or `rust class`.
    has_rust: bool,
    /// Canonical BAML paths within the owning package for any user
    /// `rust function` or `rust class` in this node (e.g. `"root.parse_uuid"`,
    /// `"root.Counter"`, `"root.Counter.inc"`).
    rust_items: BTreeSet<String>,
    /// Unannotated user `rust function`s directly called or referenced by this
    /// node's bodies (formatted for user display, e.g. `"root.parse_uuid"` or
    /// `"crypto.hash"`).
    unannotated_rust: BTreeSet<String>,
}

/// Why a node links to another. Selection ignores kinds (any edge is a
/// dependency); prioritization weighs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeKind {
    /// A call of the target.
    Call = 0,
    /// The target function named as a value, or a member of it read.
    Value = 1,
    /// A global the code reads.
    Global = 2,
    /// An implementation a value of a type can dispatch to.
    Dispatch = 3,
    /// A type the code mentions.
    Type = 4,
    /// A name the source spells, matched by text.
    Name = 5,
}

impl EdgeKind {
    pub const ALL: [EdgeKind; 6] = [
        EdgeKind::Call,
        EdgeKind::Value,
        EdgeKind::Global,
        EdgeKind::Dispatch,
        EdgeKind::Type,
        EdgeKind::Name,
    ];
}

/// One node's out-edges, by kind, while the graph is built.
type KindedEdges = [FxHashSet<usize>; 6];

/// A declaration of the package, as [`ImpactGraph::package_graph`] shows it.
pub struct PackageNode {
    /// `function`, `class`, `test`, …
    pub kind: &'static str,
    pub file: SourceFile,
    pub span: std::ops::Range<u32>,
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
    /// For a `TestSet` with nested test/testset children: direct child spans
    /// excluded from the parent collector's token fingerprint.
    excluded_spans: Vec<TextRange>,
    /// For a `TestSet`: whether a `with <runner>` clause is attached.
    custom_runner: bool,
    /// For a `Test`: whether its name expression is non-literal or a `with <runner>`
    /// clause is attached (evaluated in Phase 1 registration).
    dynamic_registration: bool,
    /// For a `Test`/`TestSet`: the full `TestDecl` tree when splitting nested
    /// testsets recursively.
    test_decl: Option<baml_compiler2_ast::lower_tree::TestDecl>,
}

/// A file's test registrar (`$init_test`).
struct Registrar<'db> {
    root: SourceRoot,
    file: SourceFile,
    function: FunctionLoc<'db>,
    /// The file, for diagnostics.
    rel: String,
    /// The source range of each test and testset declaration it registers, and
    /// that declaration's node. Sorted by start offset (outer before inner).
    tests: Vec<(TextRange, usize)>,
}

/// What an `implements` block's header names.
#[derive(Clone)]
struct ImplHeader {
    node: usize,
    names: Vec<String>,
}

impl ImpactGraph {
    /// Analyze `package`.
    pub fn build(db: &dyn baml_compiler2_hir::Db, package: SourceRoot) -> Self {
        Self::build_with_rust(db, package, &RustImpact::default())
    }

    /// Analyze `package`, applying `rust_impact` to salt nodes whose Rust
    /// implementations changed since the base revision.
    pub fn build_with_rust(
        db: &dyn baml_compiler2_hir::Db,
        package: SourceRoot,
        rust_impact: &RustImpact,
    ) -> Self {
        Builder::new(db, vec![package], rust_impact).build_single(package)
    }

    /// Static test facts about the analyzed package.
    pub fn static_facts(&self) -> StaticTestFacts {
        self.static_facts
    }

    /// The snapshot selection compares.
    pub fn snapshot(&self) -> ImpactSnapshot {
        snapshot_from_graph(
            &self.nodes,
            &self.ambient,
            &self.incomplete,
            self.init_order,
            self.sources,
        )
    }

    /// The keys of every node the root keyed `root` reaches, sorted; `None`
    /// when there is no such node. For diagnostics and tests.
    pub fn closure(&self, root: &str) -> Option<Vec<String>> {
        let index = self.nodes.iter().position(|n| n.key == root)?;
        let mut keys: Vec<String> = self
            .closure_of(index)
            .into_iter()
            .filter(|&n| !self.nodes[n].stdlib)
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
        let mut keys: Vec<String> = self
            .nodes
            .iter()
            .filter(|n| !n.stdlib)
            .map(|n| n.key.clone())
            .collect();
        keys.sort();
        keys
    }

    /// Every declaration node's key and span in its file (the key starts
    /// with the file's root-relative path). For diagnostics and tests.
    pub fn spans(&self) -> Vec<(String, std::ops::Range<u32>)> {
        self.nodes
            .iter()
            .filter(|n| n.kind != NodeKind::Synthetic && !n.stdlib)
            .map(|n| (n.key.clone(), n.span.start().into()..n.span.end().into()))
            .collect()
    }

    /// Every node's key and the hash of its significant tokens: what an edit
    /// to the node changes. For diagnostics and tests.
    pub fn text_fingerprints(&self) -> Vec<(String, Fingerprint)> {
        self.nodes
            .iter()
            .filter(|n| !n.stdlib)
            .map(|n| (n.key.clone(), n.text))
            .collect()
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

    /// The package's declarations and the links among them, for ranking:
    /// every node of the package but the per-file unowned nodes and the
    /// nodes every root reaches (which carry no signal), each out-edge with
    /// why it exists. Indices are into the returned nodes.
    #[allow(clippy::type_complexity)]
    pub fn package_graph(&self) -> (Vec<PackageNode>, Vec<Vec<(usize, Vec<EdgeKind>)>>) {
        let ambient: FxHashSet<usize> = self.ambient.iter().copied().collect();
        let mut index: FxHashMap<usize, usize> = FxHashMap::default();
        let mut nodes = Vec::new();
        for (n, node) in self.nodes.iter().enumerate() {
            let Some(file) = node.file else { continue };
            if node.stdlib || node.kind == NodeKind::Synthetic || ambient.contains(&n) {
                continue;
            }
            index.insert(n, nodes.len());
            nodes.push(PackageNode {
                kind: node.kind.tag(),
                file,
                span: node.span.start().into()..node.span.end().into(),
            });
        }
        let mut edges = vec![Vec::new(); nodes.len()];
        for (n, node) in self.nodes.iter().enumerate() {
            let Some(&from) = index.get(&n) else { continue };
            for (&to, &bits) in node.edges.iter().zip(&node.kinds) {
                let Some(&to) = index.get(&to) else { continue };
                let kinds = EdgeKind::ALL
                    .into_iter()
                    .filter(|kind| bits & (1 << (*kind as u8)) != 0)
                    .collect();
                edges[from].push((to, kinds));
            }
        }
        (nodes, edges)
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
    /// The mutable state keys reached (mutable globals, captured locals, and
    /// split external resource domains).
    reads_mutable: Vec<String>,
    /// The subset of mutable state keys the reach can modify.
    writes_mutable: Vec<String>,
    /// The effects reached, by name, sorted, or [`UNKNOWN_EFFECTS`].
    effects: Vec<String>,
    /// Unannotated user `rust function`s reached, sorted.
    unannotated_rust: Vec<String>,
}

fn closure_of_nodes(nodes: &[Node], ambient: &[usize], root: usize) -> Vec<usize> {
    let mut seen = vec![false; nodes.len()];
    let mut stack: Vec<usize> = Vec::with_capacity(16);
    stack.push(root);
    stack.extend(ambient.iter().copied());
    let mut out = Vec::new();
    while let Some(n) = stack.pop() {
        if std::mem::replace(&mut seen[n], true) {
            continue;
        }
        out.push(n);
        stack.extend(nodes[n].edges.iter().copied());
    }
    out
}

fn resolve_node_effects(nodes: &[Node], own: &NodeEffects, reach: &[usize]) -> NodeEffects {
    let mut out = own.clone();
    let mut filled_indirect = false;
    let mut filled_calls: BTreeSet<String> = BTreeSet::new();
    loop {
        let before = out.clone();
        if out.indirect && !filled_indirect {
            filled_indirect = true;
            for &n in reach {
                out.join(&nodes[n].effects);
            }
        }
        let calls: Vec<String> = out.calls.difference(&filled_calls).cloned().collect();
        for method in calls {
            for &n in reach {
                if nodes[n].implements.contains(&method) {
                    out.join(&nodes[n].effects);
                }
            }
            filled_calls.insert(method);
        }
        if out == before {
            return out;
        }
    }
}

fn compute_reach_facts(
    nodes: &[Node],
    root_idx: Option<usize>,
    own: &NodeEffects,
    reach: &[usize],
    position: &[u128],
    collector_globals: &FxHashMap<usize, Vec<usize>>,
) -> ReachFacts {
    let position_sensitive = reach.iter().any(|&n| nodes[n].flags.position_sensitive);
    let positions = position_sensitive.then(|| {
        let mut values: Vec<u128> = reach
            .iter()
            .filter(|&&n| !nodes[n].stdlib)
            .map(|&n| position[n])
            .collect();
        values.sort_unstable();
        let mut h = Xxh3::new();
        for v in values {
            h.update(&v.to_le_bytes());
        }
        h.digest128()
    });

    // Aggregate all types mutated and globals directly reassigned anywhere in `reach`.
    let mut reach_mutated: BTreeSet<MutatedKind> = BTreeSet::new();
    let mut direct_writes: FxHashSet<usize> = FxHashSet::default();
    for &n in reach {
        reach_mutated.extend(nodes[n].mutated.iter().cloned());
        direct_writes.extend(nodes[n].direct_global_writes.iter().copied());
    }
    let resolved = resolve_node_effects(nodes, own, reach);
    if resolved.top {
        reach_mutated.insert(MutatedKind::Any);
    }

    let mut reads_mutable: BTreeSet<String> = BTreeSet::new();
    let mut writes_mutable: BTreeSet<String> = BTreeSet::new();
    let mut reached_mut_globals: Vec<usize> = Vec::new();
    let mut written_container_kinds: BTreeSet<MutatedKind> = BTreeSet::new();
    for &n in reach {
        let node = &nodes[n];
        if node.kind == NodeKind::Global && node.mutable_global {
            reads_mutable.insert(node.key.clone());
            reached_mut_globals.push(n);
            // A global's own initializer always creates/populates it; any other
            // root only writes `node` if it reassigns `node` or mutates a type
            // family reachable from `node`'s type!
            let is_own_init = root_idx == Some(n);
            if is_own_init
                || direct_writes.contains(&n)
                || mut_kinds_intersect(&reach_mutated, &node.global_mut_kinds)
            {
                writes_mutable.insert(node.key.clone());
                written_container_kinds.extend(node.global_mut_kinds.iter().cloned());
            }
        }
    }

    // Captured locals (`$capture:...`) owned by enclosing `testset` collectors.
    // Check transitive `reach_mutated` against each captured local's mutable
    // type families so helper calls (e.g. `push_one(shared)`) mark writes too.
    // Also link captured mutable aliases to any mutable globals reachable from
    // enclosing `testset` collectors (e.g. `const G: int[] = [0]; testset {
    // let a = G; test { a[0] = 1; } }`) so writers/readers through an alias
    // couple with top-level readers/writers of `G`.
    let mut ancestor_linked_globals: Vec<usize> = Vec::new();
    if let Some(r_idx) = root_idx {
        let root_node = &nodes[r_idx];
        reads_mutable.extend(root_node.captured_reads.iter().cloned());
        writes_mutable.extend(root_node.captured_writes.iter().cloned());
        let mut all_cap_kinds: BTreeSet<MutatedKind> = BTreeSet::new();
        let mut written_cap_kinds: BTreeSet<MutatedKind> = BTreeSet::new();
        for (cap_key, cap_kinds) in &root_node.captured_read_kinds {
            all_cap_kinds.extend(cap_kinds.iter().cloned());
            let mutates_cap = root_node.captured_writes.contains(cap_key)
                || mut_kinds_intersect(&reach_mutated, cap_kinds);
            if mutates_cap {
                writes_mutable.insert(cap_key.clone());
                written_cap_kinds.extend(cap_kinds.iter().cloned());
            }
        }
        if reach_mutated.contains(&MutatedKind::Any) {
            writes_mutable.extend(root_node.captured_reads.iter().cloned());
            written_cap_kinds.insert(MutatedKind::Any);
        }
        written_container_kinds.extend(written_cap_kinds.iter().cloned());
        if !all_cap_kinds.is_empty() {
            let mut anc = root_node.parent;
            while let Some(a) = anc {
                if let Some(globals) = collector_globals.get(&a) {
                    for &g_idx in globals {
                        let g = &nodes[g_idx];
                        if mut_kinds_intersect(&all_cap_kinds, &g.global_mut_kinds) {
                            ancestor_linked_globals.push(g_idx);
                            reads_mutable.insert(g.key.clone());
                            if mut_kinds_intersect(&written_cap_kinds, &g.global_mut_kinds)
                                || mut_kinds_intersect(&reach_mutated, &g.global_mut_kinds)
                            {
                                writes_mutable.insert(g.key.clone());
                                written_container_kinds.extend(g.global_mut_kinds.iter().cloned());
                            }
                        }
                    }
                }
                anc = nodes[a].parent;
            }
        }
    }

    // Alias-publication bridge: if this reach mutates a mutable container
    // (global or captured local) whose reachable mutable type families overlap
    // another reached mutable global, ancestor-collector-linked global, or
    // captured local (e.g. `BOXES["k"] = ITEMS` or `let a = ITEMS; BOXES["k"] = a`),
    // this reach can publish an alias into that container so a later writer
    // mutates the aliased value. Propagate write marks to fixed point while
    // keeping ordinary non-escaping readers read-only.
    if !written_container_kinds.is_empty() {
        loop {
            let mut grew = false;
            for &n in reached_mut_globals
                .iter()
                .chain(ancestor_linked_globals.iter())
            {
                let node = &nodes[n];
                if !writes_mutable.contains(&node.key)
                    && mut_kinds_intersect(&written_container_kinds, &node.global_mut_kinds)
                {
                    writes_mutable.insert(node.key.clone());
                    written_container_kinds.extend(node.global_mut_kinds.iter().cloned());
                    grew = true;
                }
            }
            if let Some(r_idx) = root_idx {
                let root_node = &nodes[r_idx];
                for (cap_key, cap_kinds) in &root_node.captured_read_kinds {
                    if !writes_mutable.contains(cap_key)
                        && mut_kinds_intersect(&written_container_kinds, cap_kinds)
                    {
                        writes_mutable.insert(cap_key.clone());
                        written_container_kinds.extend(cap_kinds.iter().cloned());
                        grew = true;
                    }
                }
            }
            if !grew {
                break;
            }
        }
    }

    // Split external resource domains from resolved BEP-91 effects.
    let effects = effect_names(&resolved);
    let io = io_of_effects(effects.iter().map(String::as_str));
    if io.reads_fs || io.writes_fs {
        reads_mutable.insert(EXTERNAL_FS.to_string());
    }
    if io.writes_fs {
        writes_mutable.insert(EXTERNAL_FS.to_string());
    }
    if io.reads_net || io.writes_net {
        reads_mutable.insert(EXTERNAL_NET.to_string());
    }
    if io.writes_net {
        writes_mutable.insert(EXTERNAL_NET.to_string());
    }
    if io.reads_lock || io.writes_lock {
        reads_mutable.insert(EXTERNAL_LOCK.to_string());
    }
    if io.writes_lock {
        writes_mutable.insert(EXTERNAL_LOCK.to_string());
    }
    if io.reads_process || io.writes_process {
        reads_mutable.insert(EXTERNAL_PROCESS.to_string());
    }
    if io.writes_process {
        writes_mutable.insert(EXTERNAL_PROCESS.to_string());
    }

    let mut unannotated_rust: Vec<String> = reach
        .iter()
        .flat_map(|&n| nodes[n].unannotated_rust.iter().cloned())
        .collect();
    unannotated_rust.sort();
    unannotated_rust.dedup();
    ReachFacts {
        positions,
        reads_mutable: reads_mutable.into_iter().collect(),
        writes_mutable: writes_mutable.into_iter().collect(),
        effects,
        unannotated_rust,
    }
}

fn snapshot_from_graph(
    nodes: &[Node],
    ambient: &[usize],
    incomplete: &[String],
    init_order: Fingerprint,
    sources: Fingerprint,
) -> ImpactSnapshot {
    let condensed = Condensed::new(nodes);
    let ambient_hash = {
        let mut hashes: Vec<u128> = ambient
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
        let mut hashes: Vec<u128> = (0..nodes.len())
            .filter(|&n| !nodes[n].stdlib)
            .map(|n| condensed.node_hash[n].0)
            .collect();
        hashes.sort_unstable();
        let mut h = Xxh3::new();
        for x in hashes {
            h.update(&x.to_le_bytes());
        }
        // Reflection lists declarations in declaration order.
        for node in nodes.iter().filter(|n| !n.stdlib) {
            h.update(node.key.as_bytes());
            h.update(&[0]);
        }
        h.digest128()
    };

    // Per node: its position, keyed by the node, as one value.
    let position: Vec<u128> = nodes
        .iter()
        .map(|n| {
            let mut h = Xxh3::new();
            h.update(n.key.as_bytes());
            h.update(&[0]);
            h.update(&n.positional.0.to_le_bytes());
            h.digest128()
        })
        .collect();
    let all: Vec<usize> = (0..nodes.len()).collect();
    let everything = {
        let mut effects = NodeEffects::default();
        for node in nodes {
            effects.join(&node.effects);
        }
        effects
    };
    let empty_collector_globals: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    let mut collector_globals: FxHashMap<usize, Vec<usize>> = FxHashMap::default();
    for (index, node) in nodes.iter().enumerate() {
        if node.kind != NodeKind::TestSet {
            continue;
        }
        let globals: Vec<usize> = closure_of_nodes(nodes, ambient, index)
            .into_iter()
            .filter(|&n| nodes[n].kind == NodeKind::Global && nodes[n].mutable_global)
            .collect();
        if !globals.is_empty() {
            collector_globals.insert(index, globals);
        }
    }
    let whole = compute_reach_facts(
        nodes,
        None,
        &everything,
        &all,
        &position,
        &empty_collector_globals,
    );

    let mut roots = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        let kind = match (node.kind, &node.site) {
            (NodeKind::Test, Some(site)) => RootKind::Test {
                site: site.clone(),
                dynamic_registration: node.dynamic_registration,
            },
            (NodeKind::TestSet, Some(site)) => RootKind::TestSet {
                site: site.clone(),
                custom_runner: node.custom_runner,
                collector_escapes: node.collector_escapes,
            },
            (NodeKind::Global, _) => RootKind::Initializer,
            _ => continue,
        };
        let closure = closure_of_nodes(nodes, ambient, index);
        let current_package = closure.iter().any(|&n| nodes[n].flags.current_package);
        // What the root can reach: through the current package, anything.
        let local;
        let facts = if current_package {
            &whole
        } else {
            local = compute_reach_facts(
                nodes,
                Some(index),
                &node.effects,
                &closure,
                &position,
                &collector_globals,
            );
            &local
        };
        let mut reads_mutable = facts.reads_mutable.clone();
        let mut writes_mutable = facts.writes_mutable.clone();
        // `whole` has `root_idx = None`, so merge this root's own captured
        // locals (conservatively marking captured reads as written too since
        // reflection can reach arbitrary package functions).
        if current_package && (!node.captured_reads.is_empty() || !node.captured_writes.is_empty())
        {
            let mut r: BTreeSet<String> = reads_mutable.into_iter().collect();
            let mut w: BTreeSet<String> = writes_mutable.into_iter().collect();
            r.extend(node.captured_reads.iter().cloned());
            w.extend(node.captured_writes.iter().cloned());
            w.extend(node.captured_reads.iter().cloned());
            reads_mutable = r.into_iter().collect();
            writes_mutable = w.into_iter().collect();
        }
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
        let parent = node.parent.map(|p| nodes[p].key.clone());
        roots.push(RootSnapshot {
            key: node.key.clone(),
            kind,
            parent,
            display: node.display.clone(),
            fingerprint: Fingerprint(h.digest128()),
            reads_mutable,
            writes_mutable,
            effects: facts.effects.clone(),
            unannotated_rust: facts.unannotated_rust.clone(),
        });
    }

    // Strip any captured-local key that has zero writers across all roots
    // (read-only captured locals create zero sibling coupling).
    let mut written_captures: FxHashSet<String> = FxHashSet::default();
    for root in &roots {
        for key in &root.writes_mutable {
            if key.starts_with(crate::select::CAPTURED_LOCAL_PREFIX) {
                written_captures.insert(key.clone());
            }
        }
    }
    for root in &mut roots {
        root.reads_mutable.retain(|k| {
            !k.starts_with(crate::select::CAPTURED_LOCAL_PREFIX) || written_captures.contains(k)
        });
        root.writes_mutable.retain(|k| {
            !k.starts_with(crate::select::CAPTURED_LOCAL_PREFIX) || written_captures.contains(k)
        });
    }

    roots.sort_by(|a, b| a.key.cmp(&b.key));
    ImpactSnapshot {
        toolchain: toolchain(),
        init_order,
        sources,
        roots,
        incomplete: incomplete.to_vec(),
    }
}

impl WorkspaceImpactGraph {
    /// Build one shared impact graph across `1..N` target `roots` and all of
    /// their transitive source-backed dependencies. Every unique [`SourceRoot`]
    /// is parsed, fingerprinted, and body-walked at most once.
    pub fn build(
        db: &dyn baml_compiler2_hir::Db,
        roots: &[SourceRoot],
        rust_impact: &RustImpact,
    ) -> Self {
        Builder::new(db, roots.to_vec(), rust_impact).build_workspace()
    }

    /// Discover `target` and all of its transitive non-stdlib dependencies in
    /// deterministic BFS order, matching [`Builder::discover_packages`].
    fn closure_packages(&self, target: SourceRoot) -> Vec<(SourceRoot, Option<String>)> {
        let mut packages: Vec<(SourceRoot, Option<String>)> = vec![(target, None)];
        let mut seen: FxHashSet<SourceRoot> = FxHashSet::default();
        seen.insert(target);
        let mut next = 0;
        while next < packages.len() {
            let (root, prefix) = packages[next].clone();
            next += 1;
            if let Some(deps) = self.deps.get(&root) {
                for (edge_name, dep_root) in deps {
                    if !seen.insert(*dep_root) {
                        continue;
                    }
                    let label = match &prefix {
                        Some(parent) => format!("{parent}/{edge_name}"),
                        None => edge_name.clone(),
                    };
                    packages.push((*dep_root, Some(label)));
                }
            }
        }
        packages
    }

    /// Static test facts for `target` (safe short-circuit predicate).
    pub fn static_facts(&self, target: SourceRoot) -> StaticTestFacts {
        let packages = self.closure_packages(target);
        let allowed_roots: FxHashSet<SourceRoot> = packages.iter().map(|(r, _)| *r).collect();
        let mut has_dynamic_test_registration = false;
        let mut has_potentially_failing_init = self.failing_registration_by_root.contains(&target);
        // Walk from every Global in `target`'s closure to see if any reaches
        // `testing.registry` / `testing.TestRegistry` or can fail during `$init`.
        let mut seen = vec![false; self.nodes.len()];
        let mut stack = Vec::new();
        for (idx, node) in self.nodes.iter().enumerate() {
            if node.kind == NodeKind::Global
                && self.node_roots[idx].is_some_and(|r| allowed_roots.contains(&r))
            {
                if node.flags.can_fail_init
                    || !node.effects.is_empty()
                    || node
                        .edges
                        .iter()
                        .any(|&e| matches!(self.nodes[e].kind, NodeKind::Function | NodeKind::Impl))
                {
                    has_potentially_failing_init = true;
                }
                stack.push(idx);
            }
        }
        while let Some(idx) = stack.pop() {
            if std::mem::replace(&mut seen[idx], true) {
                continue;
            }
            if self.nodes[idx].flags.testing_registry {
                has_dynamic_test_registration = true;
            }
            for &edge in &self.nodes[idx].edges {
                if self.node_roots[edge].is_none_or(|r| allowed_roots.contains(&r)) {
                    stack.push(edge);
                }
            }
        }
        let mut has_impure_discovery = has_potentially_failing_init
            || has_dynamic_test_registration
            || packages
                .iter()
                .any(|(r, _)| self.incomplete_by_root.contains_key(r));
        if !has_impure_discovery {
            let mut d_seen = vec![false; self.nodes.len()];
            let mut d_stack = Vec::new();
            for (idx, node) in self.nodes.iter().enumerate() {
                let in_closure = self.node_roots[idx].is_some_and(|r| allowed_roots.contains(&r));
                let in_target = self.node_roots[idx] == Some(target);
                let is_seed = (node.kind == NodeKind::Global && in_closure)
                    || (node.kind == NodeKind::TestSet && in_target)
                    || (node.kind == NodeKind::Test
                        && in_target
                        && (node.dynamic_registration || node.custom_runner));
                if is_seed {
                    d_stack.push(idx);
                }
            }
            while let Some(idx) = d_stack.pop() {
                if std::mem::replace(&mut d_seen[idx], true) {
                    continue;
                }
                let node = &self.nodes[idx];
                if !node.effects.is_empty()
                    || node.has_rust
                    || !node.unannotated_rust.is_empty()
                    || node.flags.testing_registry
                    || node.custom_runner
                    || node.collector_escapes
                    || node.dynamic_registration
                {
                    has_impure_discovery = true;
                    break;
                }
                for &edge in &node.edges {
                    let target_node = &self.nodes[edge];
                    if target_node.kind == NodeKind::Test
                        && !target_node.dynamic_registration
                        && !target_node.custom_runner
                    {
                        continue;
                    }
                    if self.node_roots[edge].is_none_or(|r| allowed_roots.contains(&r)) {
                        d_stack.push(edge);
                    }
                }
            }
        }
        StaticTestFacts {
            test_decl_count: self
                .test_decl_count_by_root
                .get(&target)
                .copied()
                .unwrap_or(0),
            has_dynamic_test_registration,
            has_potentially_failing_init,
            has_impure_discovery,
        }
    }

    /// Project a strictly isolated [`ImpactSnapshot`] for `target`, covering
    /// only `target` and its transitive dependencies. Sibling workspace
    /// packages' syntax errors, blanket `implements` blocks, `test` blocks,
    /// `init_order`, and `sources` never leak into `target`.
    pub fn snapshot_for(&self, target: SourceRoot) -> ImpactSnapshot {
        let packages = self.closure_packages(target);
        let label_by_root: FxHashMap<SourceRoot, Option<String>> =
            packages.iter().cloned().collect();
        let allowed_roots: FxHashSet<SourceRoot> = packages.iter().map(|(r, _)| *r).collect();

        // Map workspace node indices -> projected node indices.
        // Include:
        //   • non-test/non-testset nodes in `allowed_roots`,
        //   • test/testset nodes owned strictly by `target`,
        //   • stdlib nodes reachable from those nodes.
        let mut old_to_new: Vec<Option<usize>> = vec![None; self.nodes.len()];
        let mut projected: Vec<Node> = Vec::new();
        let mut by_name_in_closure: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        // Keep package BFS order so class/enum ordinals match single-package builds.
        for (root, dep_label) in &packages {
            let is_main = dep_label.is_none();
            for (old_idx, node) in self.nodes.iter().enumerate() {
                if self.node_roots[old_idx] != Some(*root) {
                    continue;
                }
                if !is_main && matches!(node.kind, NodeKind::Test | NodeKind::TestSet) {
                    continue;
                }
                let new_idx = projected.len();
                old_to_new[old_idx] = Some(new_idx);
                let mut cloned = node.clone();
                let local_key = &self.node_local_keys[old_idx];
                let local_display = &self.node_local_displays[old_idx];
                cloned.key = match dep_label {
                    Some(label) => format!("dep::{label}::{local_key}"),
                    None => local_key.clone(),
                };
                cloned.display = match dep_label {
                    Some(label) => format!("{label}/{local_display}"),
                    None => local_display.clone(),
                };
                cloned.positional = positional_with_dep_label(
                    dep_label.as_deref(),
                    self.node_local_positionals[old_idx],
                );
                cloned.edges.clear();
                cloned.kinds.clear();
                cloned.direct_global_writes.clear();
                cloned.parent = None;
                if matches!(
                    cloned.kind,
                    NodeKind::Class | NodeKind::Enum | NodeKind::Interface | NodeKind::TypeAlias
                ) {
                    // Extract simple declaration name after the last `:` before `#`.
                    if let Some(name) = simple_name_from_local_key(local_key) {
                        by_name_in_closure
                            .entry(name.to_string())
                            .or_default()
                            .push(new_idx);
                    }
                }
                projected.push(cloned);
            }
        }
        // Include stdlib nodes reachable from any projected node.
        let mut stdlib_stack: Vec<usize> = Vec::new();
        for (old_idx, mapped) in old_to_new.iter().enumerate() {
            if mapped.is_some() {
                for &edge in &self.nodes[old_idx].edges {
                    if self.nodes[edge].stdlib {
                        stdlib_stack.push(edge);
                    }
                }
            }
        }
        while let Some(old_idx) = stdlib_stack.pop() {
            if old_to_new[old_idx].is_some() {
                continue;
            }
            let new_idx = projected.len();
            old_to_new[old_idx] = Some(new_idx);
            let mut cloned = self.nodes[old_idx].clone();
            cloned.edges.clear();
            cloned.kinds.clear();
            cloned.direct_global_writes.clear();
            cloned.parent = None;
            projected.push(cloned);
            for &edge in &self.nodes[old_idx].edges {
                if self.nodes[edge].stdlib && old_to_new[edge].is_none() {
                    stdlib_stack.push(edge);
                }
            }
        }

        // Re-number class & enum ordinals strictly within `target`'s closure.
        let (mut classes, mut enums) = (0u32, 0u32);
        for node in &mut projected {
            if node.stdlib {
                continue;
            }
            match node.kind {
                NodeKind::Class => {
                    node.ordinal = classes;
                    classes += 1;
                }
                NodeKind::Enum => {
                    node.ordinal = enums;
                    enums += 1;
                }
                _ => {}
            }
        }

        // Remap edges, direct_global_writes, and parent indices.
        for (old_idx, mapped) in old_to_new.iter().enumerate() {
            let Some(new_idx) = *mapped else { continue };
            let src = &self.nodes[old_idx];
            for (&old_to, &kind_bits) in src.edges.iter().zip(&src.kinds) {
                if let Some(new_to) = old_to_new[old_to]
                    && new_to != new_idx
                {
                    projected[new_idx].edges.push(new_to);
                    projected[new_idx].kinds.push(kind_bits);
                }
            }
            for &old_g in &src.direct_global_writes {
                if let Some(new_g) = old_to_new[old_g] {
                    projected[new_idx].direct_global_writes.insert(new_g);
                }
            }
            if let Some(old_p) = src.parent {
                projected[new_idx].parent = old_to_new[old_p];
            }
        }

        // Scoped `implements` dispatch + ambient nodes (strictly within `allowed_roots`).
        let mut ambient: Vec<usize> = Vec::new();
        for (owner_root, header) in &self.impl_headers {
            if !allowed_roots.contains(owner_root) {
                continue;
            }
            let Some(new_impl) = old_to_new[header.node] else {
                continue;
            };
            let mut mentioned = false;
            for name in &header.names {
                for &target_node in by_name_in_closure.get(name).into_iter().flatten() {
                    if !projected[target_node].edges.contains(&new_impl) {
                        projected[target_node].edges.push(new_impl);
                        projected[target_node]
                            .kinds
                            .push(1 << (EdgeKind::Dispatch as u8));
                    }
                    mentioned = true;
                }
            }
            if !mentioned {
                ambient.push(new_impl);
            }
        }
        for (idx, n) in projected.iter().enumerate() {
            if n.kind == NodeKind::Synthetic {
                ambient.push(idx);
            }
        }
        ambient.sort_unstable();
        ambient.dedup();

        // Scoped `incomplete`, `sources`, and `init_order`.
        let mut incomplete: BTreeSet<String> = BTreeSet::new();
        for (root, _) in &packages {
            if let Some(reasons) = self.incomplete_by_root.get(root) {
                incomplete.extend(reasons.iter().cloned());
            }
        }
        let sources = {
            let mut h = Xxh3::new();
            for (root, dep_label) in &packages {
                if let Some(files) = self.sources_by_root.get(root) {
                    for (rel, file_hash) in files {
                        let source_key = match dep_label {
                            Some(label) => format!("dep::{label}::{rel}"),
                            None => rel.clone(),
                        };
                        h.update(source_key.as_bytes());
                        h.update(&[0]);
                        h.update(&file_hash.0.to_le_bytes());
                        h.update(&[0]);
                    }
                }
            }
            Fingerprint(h.digest128())
        };
        let init_order = {
            let mut h = Xxh3::new();
            for (root, dep_label) in &packages {
                if let Some(label) = dep_label {
                    h.update(label.as_bytes());
                }
                h.update(&[0xff]);
                if let Some(order) = self.init_order_by_root.get(root) {
                    for &old_node in order {
                        if let Some(new_node) = old_to_new[old_node] {
                            h.update(projected[new_node].key.as_bytes());
                            h.update(&[0]);
                        }
                    }
                }
            }
            Fingerprint(h.digest128())
        };
        let _ = label_by_root;
        let incomplete_vec: Vec<String> = incomplete.into_iter().collect();
        snapshot_from_graph(&projected, &ambient, &incomplete_vec, init_order, sources)
    }
}

fn simple_name_from_local_key(local_key: &str) -> Option<&str> {
    let after_colon = local_key.rsplit_once(':')?.1;
    Some(after_colon.split('#').next().unwrap_or(after_colon))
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

struct Builder<'db, 'a> {
    db: &'db dyn baml_compiler2_hir::Db,
    /// The `1..N` target packages whose tests are analyzed.
    target_roots: Vec<SourceRoot>,
    target_set: FxHashSet<SourceRoot>,
    rust_impact: &'a RustImpact,
    /// `target_roots` plus every transitive non-stdlib dependency root loaded
    /// into this graph.
    analyzed_roots: FxHashSet<SourceRoot>,
    /// Direct non-stdlib dependency edges for each analyzed root.
    deps: FxHashMap<SourceRoot, Vec<(String, SourceRoot)>>,
    /// Canonical label for each dependency root (when building a single package).
    root_labels: FxHashMap<SourceRoot, String>,
    nodes: Vec<Node>,
    /// Which analyzed `SourceRoot` owns each node (`None` for stdlib nodes).
    node_roots: Vec<Option<SourceRoot>>,
    /// Root-local key suffix (`"{rel}::{kind}:{name}[#n]"`) parallel to `nodes`.
    node_local_keys: Vec<String>,
    /// Root-local display suffix (`"{rel}: {kind} {name}"`) parallel to `nodes`.
    node_local_displays: Vec<String>,
    /// Label-independent positional digest parallel to `nodes`.
    node_local_positionals: Vec<u128>,
    /// Every source location of every analyzed package, to its node.
    loc_node: FxHashMap<Target<'db>, usize>,
    /// A declaration's simple name within a root, to every node declaring it.
    by_name: FxHashMap<(SourceRoot, String), Vec<usize>>,
    /// A declaration's simple name across all analyzed roots, for `implements`
    /// header dispatch across package boundaries.
    by_name_all: FxHashMap<String, Vec<usize>>,
    /// A declaration's root, namespace and name, to every node declaring it.
    by_scope: FxHashMap<(SourceRoot, Vec<Name>, Name), Vec<usize>>,
    /// Each node's namespace.
    namespaces: Vec<Vec<Name>>,
    /// A nominal type's root, namespace and name, to its node.
    by_type: FxHashMap<(SourceRoot, Vec<Name>, Name), Vec<usize>>,
    /// All analyzed `ClassLoc`s by their `DeclName`, for walking field types
    /// when computing reachable mutable type families of globals/captures.
    class_locs: FxHashMap<DeclName, ClassLoc<'db>>,
    /// The bodies each node owns.
    bodies: Vec<Vec<BodyOwnerId<'db>>>,
    /// Each file's test registrar.
    registrars: Vec<Registrar<'db>>,
    /// The paths each node writes: a bare name, or `a.b.c`.
    paths: Vec<Vec<Vec<String>>>,
    impl_headers: Vec<(SourceRoot, ImplHeader)>,
    /// The locations of the file being read, as they are given nodes.
    placed: Vec<(Target<'db>, usize)>,
    incomplete_by_root: FxHashMap<SourceRoot, BTreeSet<String>>,
    sources_by_root: FxHashMap<SourceRoot, Vec<(String, Fingerprint)>>,
    test_decl_count_by_root: FxHashMap<SourceRoot, usize>,
    failing_registration_by_root: FxHashSet<SourceRoot>,
    /// Every standard-library impl method, by the type it is for.
    /// Built on first use.
    stdlib_impls: Option<FxHashMap<DeclName, Vec<FunctionLoc<'db>>>>,
    /// Each standard-library class or enum the package reaches, to its node.
    stdlib_types: FxHashMap<DeclName, usize>,
    /// Standard-library nodes whose bodies are not read yet.
    pending: Vec<usize>,
    /// Edges out of standard-library nodes found while creating them.
    deferred_edges: Vec<(usize, usize)>,
}

impl<'db, 'a> Builder<'db, 'a> {
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        target_roots: Vec<SourceRoot>,
        rust_impact: &'a RustImpact,
    ) -> Self {
        let target_set: FxHashSet<SourceRoot> = target_roots.iter().copied().collect();
        Self {
            db,
            target_roots,
            target_set,
            rust_impact,
            analyzed_roots: FxHashSet::default(),
            deps: FxHashMap::default(),
            root_labels: FxHashMap::default(),
            nodes: Vec::new(),
            node_roots: Vec::new(),
            node_local_keys: Vec::new(),
            node_local_displays: Vec::new(),
            node_local_positionals: Vec::new(),
            loc_node: FxHashMap::default(),
            by_name: FxHashMap::default(),
            by_name_all: FxHashMap::default(),
            by_scope: FxHashMap::default(),
            namespaces: Vec::new(),
            by_type: FxHashMap::default(),
            class_locs: FxHashMap::default(),
            bodies: Vec::new(),
            registrars: Vec::new(),
            paths: Vec::new(),
            impl_headers: Vec::new(),
            placed: Vec::new(),
            incomplete_by_root: FxHashMap::default(),
            sources_by_root: FxHashMap::default(),
            test_decl_count_by_root: FxHashMap::default(),
            failing_registration_by_root: FxHashSet::default(),
            stdlib_impls: None,
            stdlib_types: FxHashMap::default(),
            pending: Vec::new(),
            deferred_edges: Vec::new(),
        }
    }

    fn record_incomplete(&mut self, root: SourceRoot, reason: String) {
        self.incomplete_by_root
            .entry(root)
            .or_default()
            .insert(reason);
    }

    /// Discover all `target_roots` and every transitive non-stdlib dependency
    /// reachable via `SourceRoot::dependencies`, in deterministic BFS order.
    fn discover_packages(&mut self) -> Vec<(SourceRoot, Option<String>)> {
        let db = self.db;
        let mut packages: Vec<(SourceRoot, Option<String>)> = Vec::new();
        for &target in &self.target_roots {
            if self.analyzed_roots.insert(target) {
                packages.push((target, None));
            }
        }
        let mut next = 0;
        while next < packages.len() {
            let (root, prefix) = packages[next].clone();
            next += 1;
            let mut deps: Vec<(String, SourceRoot)> = root
                .dependencies(db)
                .iter()
                .filter(|edge| edge.root.kind(db) != SourceRootKind::Stdlib)
                .map(|edge| (edge.name.to_string(), edge.root))
                .collect();
            deps.sort_by(|a, b| a.0.cmp(&b.0));
            self.deps.insert(root, deps.clone());
            for (edge_name, dep_root) in deps {
                if !self.analyzed_roots.insert(dep_root) {
                    continue;
                }
                let label = match &prefix {
                    Some(parent) => format!("{parent}/{edge_name}"),
                    None => edge_name,
                };
                self.root_labels.insert(dep_root, label.clone());
                packages.push((dep_root, Some(label)));
            }
        }
        packages
    }

    /// Core shared build pass used by both [`Self::build_single`] and
    /// [`Self::build_workspace`].
    fn build_core(&mut self) -> Vec<(SourceRoot, Option<String>)> {
        let db = self.db;
        let packages = self.discover_packages();
        for (root, dep_label) in &packages {
            let mut key_counts: FxHashMap<String, usize> = FxHashMap::default();
            let mut files: Vec<(String, SourceFile)> = root
                .files(db)
                .iter()
                .map(|&file| (file.path(db).to_string(), file))
                .collect();
            files.sort_by(|a, b| a.0.cmp(&b.0));
            let mut root_sources = Vec::with_capacity(files.len());
            for (rel, file) in &files {
                let is_target = self.target_set.contains(root);
                self.add_file(
                    *root,
                    is_target,
                    dep_label.as_deref(),
                    rel,
                    *file,
                    &mut key_counts,
                );
                let mut h = Xxh3::new();
                h.update(file.text(db).as_bytes());
                root_sources.push((rel.clone(), Fingerprint(h.digest128())));
            }
            self.sources_by_root.insert(*root, root_sources);
        }
        // Compute reachable mutable type families for every mutable global now
        // that `self.class_locs` is populated across all analyzed packages.
        let global_entries: Vec<(usize, LetLoc<'db>)> = self
            .loc_node
            .iter()
            .filter_map(|(&target, &node)| match target {
                Target::Let(binding) if self.nodes[node].mutable_global => Some((node, binding)),
                _ => None,
            })
            .collect();
        for (node, binding) in global_entries {
            self.nodes[node].global_mut_kinds = self.global_mutable_kinds(binding);
        }
        // Apply Rust-code dirtiness salt to nodes owning dirty Rust items.
        for (idx, node) in self.nodes.iter_mut().enumerate() {
            if !node.has_rust {
                continue;
            }
            let Some(root) = self.node_roots[idx] else {
                continue;
            };
            match self.rust_impact.packages.get(&root) {
                None | Some(PackageRustImpact::Clean) => {}
                Some(PackageRustImpact::DirtyAll) => {
                    let mut h = Xxh3::new();
                    h.update(&node.text.0.to_le_bytes());
                    h.update(b"\0rust:dirty-all");
                    node.text = Fingerprint(h.digest128());
                }
                Some(PackageRustImpact::DirtyItems(dirty)) => {
                    let matched: Vec<&str> = node
                        .rust_items
                        .iter()
                        .filter(|item| dirty.contains(item.as_str()))
                        .map(String::as_str)
                        .collect();
                    if !matched.is_empty() {
                        let mut h = Xxh3::new();
                        h.update(&node.text.0.to_le_bytes());
                        h.update(b"\0rust:dirty-items");
                        for item in matched {
                            h.update(&[0]);
                            h.update(item.as_bytes());
                        }
                        node.text = Fingerprint(h.digest128());
                    }
                }
            }
        }
        // Names.
        let mut edges: Vec<KindedEdges> = (0..self.nodes.len())
            .map(|node| {
                let mut kinded = KindedEdges::default();
                kinded[EdgeKind::Name as usize] = self.named_by(node);
                kinded
            })
            .collect();
        // Inference.
        for node in 0..self.nodes.len() {
            let owner_root = self.node_roots[node].unwrap_or(self.target_roots[0]);
            for owner in std::mem::take(&mut self.bodies[node]) {
                self.add_body_edges(owner_root, owner, &Route::Node(node), &mut edges)
                    .expect("every part of a body belongs to its node");
            }
        }
        for Registrar {
            root: reg_root,
            file,
            function: registrar,
            rel,
            tests,
        } in std::mem::take(&mut self.registrars)
        {
            let map = baml_compiler2_hir::body::function_body_source_map(db, registrar);
            let Some(map) = map else {
                self.record_incomplete(
                    reg_root,
                    format!("the tests of `{rel}` have no source map"),
                );
                continue;
            };
            let parents = compute_enclosing_parents(&tests);
            let route = Route::Tests {
                map: &map,
                tests: &tests,
                parents: &parents,
            };
            if let Err(span) = self.add_body_edges(
                reg_root,
                BodyOwnerId::Function(registrar),
                &route,
                &mut edges,
            ) {
                self.record_incomplete(
                    reg_root,
                    format!("code at {span:?} in the tests of `{rel}` belongs to no test"),
                );
            }
            self.analyze_registrar_captures(file, registrar, &map, &tests, &parents);
        }
        // The standard library the workspace reaches, as it is reached.
        let fallback_root = self.target_roots[0];
        loop {
            let pending = std::mem::take(&mut self.pending);
            let deferred = std::mem::take(&mut self.deferred_edges);
            if pending.is_empty() && deferred.is_empty() {
                break;
            }
            edges.resize_with(self.nodes.len(), KindedEdges::default);
            for (from, to) in deferred {
                edges[from][EdgeKind::Dispatch as usize].insert(to);
            }
            for node in pending {
                for owner in std::mem::take(&mut self.bodies[node]) {
                    self.add_body_edges(fallback_root, owner, &Route::Node(node), &mut edges)
                        .expect("every part of a body belongs to its node");
                }
            }
        }
        edges.resize_with(self.nodes.len(), KindedEdges::default);
        for (node, kinded) in edges.into_iter().enumerate() {
            let mut bits: FxHashMap<usize, u8> = FxHashMap::default();
            for kind in EdgeKind::ALL {
                for &target in &kinded[kind as usize] {
                    if target != node {
                        *bits.entry(target).or_default() |= 1 << (kind as u8);
                    }
                }
            }
            let mut list: Vec<(usize, u8)> = bits.into_iter().collect();
            list.sort_unstable();
            self.nodes[node].edges = list.iter().map(|&(t, _)| t).collect();
            self.nodes[node].kinds = list.iter().map(|&(_, k)| k).collect();
        }
        packages
    }

    fn build_workspace(mut self) -> WorkspaceImpactGraph {
        let db = self.db;
        let packages = self.build_core();
        let mut init_order_by_root: FxHashMap<SourceRoot, Vec<usize>> = FxHashMap::default();
        for (root, _) in &packages {
            let plan = baml_compiler2_hir_ty::globals::package_global_init_plan(db, *root);
            let mut order = Vec::new();
            for binding in &plan.order {
                if let Some(&node) = self.loc_node.get(&Target::Let(*binding)) {
                    order.push(node);
                }
            }
            init_order_by_root.insert(*root, order);
        }
        WorkspaceImpactGraph {
            deps: self.deps,
            nodes: self.nodes,
            node_roots: self.node_roots,
            node_local_keys: self.node_local_keys,
            node_local_displays: self.node_local_displays,
            node_local_positionals: self.node_local_positionals,
            impl_headers: self.impl_headers,
            incomplete_by_root: self.incomplete_by_root,
            sources_by_root: self.sources_by_root,
            init_order_by_root,
            test_decl_count_by_root: self.test_decl_count_by_root,
            failing_registration_by_root: self.failing_registration_by_root,
        }
    }

    fn build_single(mut self, package: SourceRoot) -> ImpactGraph {
        let db = self.db;
        let packages = self.build_core();
        // Number class/enum ordinals in package order, file order, source order.
        let (mut classes, mut enums) = (0u32, 0u32);
        for node in &mut self.nodes {
            let counter = match node.kind {
                NodeKind::Class => &mut classes,
                NodeKind::Enum => &mut enums,
                _ => continue,
            };
            node.ordinal = *counter;
            *counter += 1;
        }
        // Dispatch + ambient.
        let mut ambient = Vec::new();
        for (_, header) in std::mem::take(&mut self.impl_headers) {
            let mut mentioned = false;
            for name in &header.names {
                for &target in self.by_name_all.get(name).into_iter().flatten() {
                    if matches!(
                        self.nodes[target].kind,
                        NodeKind::Class
                            | NodeKind::Enum
                            | NodeKind::Interface
                            | NodeKind::TypeAlias
                    ) {
                        if !self.nodes[target].edges.contains(&header.node) {
                            self.nodes[target].edges.push(header.node);
                            self.nodes[target]
                                .kinds
                                .push(1 << (EdgeKind::Dispatch as u8));
                        }
                        mentioned = true;
                    }
                }
            }
            if !mentioned {
                ambient.push(header.node);
            }
        }
        for (node, n) in self.nodes.iter().enumerate() {
            if n.kind == NodeKind::Synthetic {
                ambient.push(node);
            }
        }
        ambient.sort_unstable();
        ambient.dedup();

        let sources = {
            let mut h = Xxh3::new();
            for (root, dep_label) in &packages {
                if let Some(files) = self.sources_by_root.get(root) {
                    for (rel, file_hash) in files {
                        let source_key = match dep_label {
                            Some(label) => format!("dep::{label}::{rel}"),
                            None => rel.clone(),
                        };
                        h.update(source_key.as_bytes());
                        h.update(&[0]);
                        h.update(&file_hash.0.to_le_bytes());
                        h.update(&[0]);
                    }
                }
            }
            Fingerprint(h.digest128())
        };
        let init_order = {
            let mut h = Xxh3::new();
            for (root, dep_label) in &packages {
                if let Some(label) = dep_label {
                    h.update(label.as_bytes());
                }
                h.update(&[0xff]);
                let plan = baml_compiler2_hir_ty::globals::package_global_init_plan(db, *root);
                for binding in &plan.order {
                    if let Some(&node) = self.loc_node.get(&Target::Let(*binding)) {
                        h.update(self.nodes[node].key.as_bytes());
                        h.update(&[0]);
                    }
                }
            }
            Fingerprint(h.digest128())
        };
        let mut incomplete: BTreeSet<String> = BTreeSet::new();
        for (root, _) in &packages {
            if let Some(reasons) = self.incomplete_by_root.get(root) {
                incomplete.extend(reasons.iter().cloned());
            }
        }
        let mut has_dynamic_test_registration = false;
        let mut has_potentially_failing_init = self.failing_registration_by_root.contains(&package);
        let mut seen = vec![false; self.nodes.len()];
        let mut stack: Vec<usize> = Vec::new();
        for (idx, node) in self.nodes.iter().enumerate() {
            if node.kind == NodeKind::Global {
                if node.flags.can_fail_init
                    || !node.effects.is_empty()
                    || node
                        .edges
                        .iter()
                        .any(|&e| matches!(self.nodes[e].kind, NodeKind::Function | NodeKind::Impl))
                {
                    has_potentially_failing_init = true;
                }
                stack.push(idx);
            }
        }
        while let Some(idx) = stack.pop() {
            if std::mem::replace(&mut seen[idx], true) {
                continue;
            }
            if self.nodes[idx].flags.testing_registry {
                has_dynamic_test_registration = true;
            }
            stack.extend(self.nodes[idx].edges.iter().copied());
        }
        let mut has_impure_discovery =
            has_potentially_failing_init || has_dynamic_test_registration || !incomplete.is_empty();
        if !has_impure_discovery {
            let mut d_seen = vec![false; self.nodes.len()];
            let mut d_stack = Vec::new();
            for (idx, node) in self.nodes.iter().enumerate() {
                let is_seed = node.kind == NodeKind::Global
                    || node.kind == NodeKind::TestSet
                    || (node.kind == NodeKind::Test
                        && (node.dynamic_registration || node.custom_runner));
                if is_seed {
                    d_stack.push(idx);
                }
            }
            while let Some(idx) = d_stack.pop() {
                if std::mem::replace(&mut d_seen[idx], true) {
                    continue;
                }
                let node = &self.nodes[idx];
                if !node.effects.is_empty()
                    || node.has_rust
                    || !node.unannotated_rust.is_empty()
                    || node.flags.testing_registry
                    || node.custom_runner
                    || node.collector_escapes
                    || node.dynamic_registration
                {
                    has_impure_discovery = true;
                    break;
                }
                for &edge in &node.edges {
                    let target_node = &self.nodes[edge];
                    if target_node.kind == NodeKind::Test
                        && !target_node.dynamic_registration
                        && !target_node.custom_runner
                    {
                        continue;
                    }
                    d_stack.push(edge);
                }
            }
        }
        let static_facts = StaticTestFacts {
            test_decl_count: self
                .test_decl_count_by_root
                .get(&package)
                .copied()
                .unwrap_or(0),
            has_dynamic_test_registration,
            has_potentially_failing_init,
            has_impure_discovery,
        };
        ImpactGraph {
            nodes: self.nodes,
            ambient,
            incomplete: incomplete.into_iter().collect(),
            init_order,
            sources,
            static_facts,
        }
    }

    fn add_file(
        &mut self,
        root: SourceRoot,
        is_target: bool,
        dep_label: Option<&str>,
        rel: &str,
        file: SourceFile,
        key_counts: &mut FxHashMap<String, usize>,
    ) {
        let db = self.db;
        let display_rel = match dep_label {
            Some(label) => format!("{label}/{rel}"),
            None => rel.to_string(),
        };
        if !baml_parser::typed_parse_errors(db, file).is_empty() {
            self.record_incomplete(root, format!("`{display_rel}` has syntax errors"));
        }
        let text = file.text(db).as_str();
        let tokens = baml_syntax::lexer::lex(text);
        let lines = LineIndex::new(text);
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
                if is_target {
                    init_test = Some(function);
                }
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
            let name = class_data(db, class).name.clone();
            let decl_name = DeclName::in_root(root, namespace.clone(), name.clone());
            self.class_locs.insert(decl_name, class);
            candidates.push((
                segment(NodeKind::Class, name.to_string(), span),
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
            let data = let_data(db, item);
            // The compiler's `$tests_<file>` and `$tests` globals only hand the
            // registrar to the testing package; like the registrar itself
            // (handled above), they are not a declaration any test depends on.
            if matches!(
                data.origin,
                baml_compiler2_ast::LetOrigin::TestFile | baml_compiler2_ast::LetOrigin::TestList
            ) {
                continue;
            }
            let span = let_source_map(db, item).span;
            let name = data.name.to_string();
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
        let file_key = baml_compiler2_ast::init_test_key_from_path(file.path(db).as_path());
        // Dependency packages' `test`/`testset` blocks are never executed when
        // running `self.package`'s tests, so we skip creating test roots for
        // them while still preserving their ownership boundary (`previous_end`)
        // so the following declaration does not absorb their tokens into its
        // prefix fingerprint, and marking their spans as covered so
        // `unowned_tokens` does not treat dependency tests as ambient code.
        let mut ignored_test_spans: Vec<TextRange> = Vec::new();
        for (index, decl) in baml_compiler2_ast::lower_tree::test_decls(&tree)
            .into_iter()
            .enumerate()
        {
            if is_target {
                *self.test_decl_count_by_root.entry(root).or_insert(0) += 1;
                if registration_can_fail(&tokens, text, &decl) {
                    self.failing_registration_by_root.insert(root);
                }
            }
            let name = text[decl.name_range].trim().to_string();
            let kind = if decl.is_set {
                NodeKind::TestSet
            } else {
                NodeKind::Test
            };
            let mut seg = segment(kind, name, decl.range);
            seg.custom_runner = decl.runner_range.is_some();
            if kind == NodeKind::Test {
                seg.dynamic_registration = decl.runner_range.is_some()
                    || !is_single_string_literal(&tokens, decl.name_range);
            }
            if is_target {
                seg.site = Some(baml_compiler2_ast::test_site_key(Some(&file_key), index));
                seg.excluded_spans = decl.children.iter().map(|c| c.range).collect();
                seg.test_decl = Some(decl);
            }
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
            if !is_target && matches!(seg.kind, NodeKind::Test | NodeKind::TestSet) {
                previous_end = previous_end.max(seg.span.end());
                ignored_test_spans.push(seg.span);
                continue;
            }
            seg.owned_start = previous_end.min(seg.span.start());
            previous_end = seg.span.end();
            let line = lines.line(seg.span.start().into()) as usize;
            let test_decl = seg.test_decl.take();
            let node = self.push_node(
                root,
                dep_label,
                rel,
                &namespace,
                &seg,
                None,
                &tokens,
                (text, line),
                key_counts,
            );
            self.nodes[node].file = Some(file);
            for target in targets {
                self.place(target, node);
            }
            if matches!(seg.kind, NodeKind::Test | NodeKind::TestSet) {
                tests.push((seg.span, node));
                if let Some(decl) = test_decl
                    && !decl.children.is_empty()
                {
                    let parent_site = seg.site.as_deref().unwrap_or_default().to_string();
                    self.push_nested_test_decls(
                        root,
                        dep_label,
                        rel,
                        file,
                        &namespace,
                        node,
                        &parent_site,
                        decl.body_range,
                        &decl.children,
                        &tokens,
                        text,
                        &lines,
                        key_counts,
                        &mut tests,
                    );
                }
            }
            file_nodes.push((seg.span, node));
        }
        if let Some(init) = init_test {
            // Sort by start offset ascending, then span length descending so
            // outer spans precede inner spans deterministically.
            tests.sort_by(|a, b| {
                a.0.start()
                    .cmp(&b.0.start())
                    .then(b.0.end().cmp(&a.0.end()))
            });
            self.registrars.push(Registrar {
                root,
                file,
                function: init,
                rel: display_rel,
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
        let mut covered: Vec<(TextRange, usize)> = file_nodes;
        if !ignored_test_spans.is_empty() {
            covered.extend(ignored_test_spans.into_iter().map(|r| (r, usize::MAX)));
            covered.sort_by_key(|(r, _)| (r.start(), std::cmp::Reverse(r.end())));
            // Merge any nested spans so `covered` stays sorted and disjoint.
            let mut merged: Vec<(TextRange, usize)> = Vec::with_capacity(covered.len());
            for item in covered {
                if let Some(last) = merged.last()
                    && last.0.contains_range(item.0)
                {
                    continue;
                }
                merged.push(item);
            }
            covered = merged;
        }
        let unowned = unowned_tokens(&tokens, &covered);
        if !synthetic.is_empty() || !unowned.is_empty() {
            let seg = Segment {
                kind: NodeKind::Synthetic,
                name: "unowned".to_string(),
                span: TextRange::empty(TextSize::from(0)),
                owned_start: TextSize::from(0),
                header_end: None,
                site: None,
                excluded_spans: Vec::new(),
                custom_runner: false,
                dynamic_registration: false,
                test_decl: None,
            };
            let node = self.push_node(
                root,
                dep_label,
                rel,
                &namespace,
                &seg,
                None,
                &tokens,
                (text, 0),
                key_counts,
            );
            self.nodes[node].file = Some(file);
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
                    if is_user_rust_function(db, function) {
                        self.nodes[node].has_rust = true;
                        self.nodes[node]
                            .rust_items
                            .insert(rust_item_path(db, function));
                        if self.nodes[node].kind == NodeKind::Impl
                            && function_data(db, function).effects.is_none()
                        {
                            let display = self.rust_display_path(function);
                            self.nodes[node].unannotated_rust.insert(display);
                        }
                    }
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
                Target::Class(class) => {
                    if class_data(db, class).rust_type.is_some() {
                        self.nodes[node].has_rust = true;
                        self.nodes[node]
                            .rust_items
                            .insert(rust_class_path(db, class));
                    }
                }
                Target::Let(binding) => {
                    self.bodies[node].push(BodyOwnerId::Let(binding));
                    self.nodes[node].mutable_global = global_is_mutable(db, binding);
                }
                Target::Impl(block) => {
                    for &method in
                        &baml_compiler2_hir::item_data::impl_block_data(db, block).methods
                    {
                        self.nodes[node]
                            .implements
                            .insert(function_data(db, method).name.to_string());
                    }
                }
                Target::Interface(item) => {
                    for &method in &interface_data(db, item).default_methods {
                        self.nodes[node]
                            .implements
                            .insert(function_data(db, method).name.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    /// The nodes `node`'s paths can name. A bare name, or the first segment
    /// of a path, resolves only in the namespace it is written in; any other
    /// namespace of the package is reachable only as `root.a.b.Item`, and any
    /// direct dependency package as `<dep>.a.b.Item`.
    fn named_by(&self, node: usize) -> FxHashSet<usize> {
        let mut out = FxHashSet::default();
        let Some(root) = self.node_roots[node] else {
            return out;
        };
        let deps = root.dependencies(self.db);
        let namespace = &self.namespaces[node];
        let mut key = (root, Vec::new(), Name::new(""));
        for path in &self.paths[node] {
            key.0 = root;
            key.1.clone_from(namespace);
            key.2 = Name::new(&path[0]);
            if let Some(nodes) = self.by_scope.get(&key) {
                out.extend(nodes.iter().copied());
            }
            if path[0] == "root" {
                // `root.a.b.X.member`: every split into a namespace and an
                // item in the node's own package.
                for i in 1..path.len() {
                    key.0 = root;
                    key.1 = path[1..i].iter().map(Name::new).collect();
                    key.2 = Name::new(&path[i]);
                    if let Some(nodes) = self.by_scope.get(&key) {
                        out.extend(nodes.iter().copied());
                    }
                }
            } else if path.len() > 1
                && let Some(edge) = deps.iter().find(|edge| edge.name.as_str() == path[0])
                && self.analyzed_roots.contains(&edge.root)
            {
                // `<dep>.a.b.X.member`: every split in the dependency package.
                for i in 1..path.len() {
                    key.0 = edge.root;
                    key.1 = path[1..i].iter().map(Name::new).collect();
                    key.2 = Name::new(&path[i]);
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

    #[allow(clippy::too_many_arguments)]
    fn push_nested_test_decls(
        &mut self,
        root: SourceRoot,
        dep_label: Option<&str>,
        rel: &str,
        file: SourceFile,
        namespace: &[Name],
        parent_node: usize,
        parent_site: &str,
        parent_body_range: TextRange,
        children: &[baml_compiler2_ast::lower_tree::TestDecl],
        tokens: &baml_syntax::token::Tokens,
        text: &str,
        lines: &LineIndex,
        key_counts: &mut FxHashMap<String, usize>,
        tests: &mut Vec<(TextRange, usize)>,
    ) {
        // Precompute the enclosing control-flow header hash for every child in a
        // single O(tokens) scan of `parent_body_range` instead of rescanning from
        // `parent_body_range.start()` per child.
        let child_starts: Vec<TextSize> = children.iter().map(|c| c.range.start()).collect();
        let cf_salts = enclosing_cf_header_hashes(tokens, text, parent_body_range, &child_starts);
        for (child, cf_salt) in children.iter().zip(cf_salts) {
            let name = text[child.name_range].trim().to_string();
            let kind = if child.is_set {
                NodeKind::TestSet
            } else {
                NodeKind::Test
            };
            // Matches `lower_tree/body.rs:326` + `TestCollector._nested_site`.
            let site = format!("{parent_site}@{}", u32::from(child.range.start()));
            let mut seg = segment(kind, name, child.range);
            seg.site = Some(site.clone());
            seg.custom_runner = child.runner_range.is_some();
            if kind == NodeKind::Test {
                seg.dynamic_registration = child.runner_range.is_some()
                    || !is_single_string_literal(tokens, child.name_range);
            }
            seg.excluded_spans = child.children.iter().map(|c| c.range).collect();
            let line = lines.line(child.range.start().into()) as usize;
            let node = self.push_node(
                root,
                dep_label,
                rel,
                namespace,
                &seg,
                Some(parent_node),
                tokens,
                (text, line),
                key_counts,
            );
            // Salt the nested node's fingerprint with any enclosing control-flow
            // headers (`if`/`for`/`while`/`match`) inside its parent collector,
            // so moving a test into/out of a conditional marks it changed while
            // inserting sibling tests before it does not.
            if cf_salt != 0 {
                let mut h = Xxh3::new();
                h.update(&self.nodes[node].text.0.to_le_bytes());
                h.update(b"\0cf:");
                h.update(&cf_salt.to_le_bytes());
                self.nodes[node].text = Fingerprint(h.digest128());
            }
            self.nodes[node].file = Some(file);
            tests.push((child.range, node));
            if !child.children.is_empty() {
                self.push_nested_test_decls(
                    root,
                    dep_label,
                    rel,
                    file,
                    namespace,
                    node,
                    &site,
                    child.body_range,
                    &child.children,
                    tokens,
                    text,
                    lines,
                    key_counts,
                    tests,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_node(
        &mut self,
        root: SourceRoot,
        dep_label: Option<&str>,
        rel: &str,
        namespace: &[Name],
        seg: &Segment,
        parent: Option<usize>,
        tokens: &baml_syntax::token::Tokens,
        (text, line): (&str, usize),
        key_counts: &mut FxHashMap<String, usize>,
    ) -> usize {
        let local_base_key = match parent {
            Some(p) => format!(
                "{}::{}:{}",
                self.node_local_keys[p],
                seg.kind.tag(),
                seg.name
            ),
            None => format!("{rel}::{}:{}", seg.kind.tag(), seg.name),
        };
        let count = key_counts.entry(local_base_key.clone()).or_insert(0);
        let local_key = if *count == 0 {
            local_base_key
        } else {
            format!("{local_base_key}#{count}")
        };
        *count += 1;
        let key = match dep_label {
            Some(label) => format!("dep::{label}::{local_key}"),
            None => local_key.clone(),
        };
        let owned = TextRange::new(seg.owned_start, seg.span.end());
        let node = self.nodes.len();
        let (fingerprint, paths) =
            token_fingerprint_excluding(tokens, text, owned, seg.span.start(), &seg.excluded_spans);
        let local_positional = {
            let mut h = Xxh3::new();
            h.update(rel.as_bytes());
            h.update(&u32::from(seg.span.start()).to_le_bytes());
            h.update(&line.to_le_bytes());
            h.update(text[owned].as_bytes());
            h.digest128()
        };
        let positional = positional_with_dep_label(dep_label, local_positional);
        let local_display = match seg.kind {
            NodeKind::Test => format!("{rel}: test {}", seg.name),
            NodeKind::TestSet => format!("{rel}: testset {}", seg.name),
            kind => format!("{rel}: {} {}", kind.tag(), seg.name),
        };
        let display = match dep_label {
            Some(label) => format!("{label}/{local_display}"),
            None => local_display.clone(),
        };
        self.nodes.push(Node {
            key,
            kind: seg.kind,
            display,
            text: fingerprint,
            positional,
            edges: Vec::new(),
            flags: Flags::default(),
            effects: NodeEffects::default(),
            implements: BTreeSet::new(),
            mutable_global: false,
            global_mut_kinds: BTreeSet::new(),
            mutated: BTreeSet::new(),
            direct_global_writes: BTreeSet::new(),
            captured_reads: BTreeSet::new(),
            captured_writes: BTreeSet::new(),
            captured_read_kinds: BTreeMap::new(),
            ordinal: 0,
            site: seg.site.clone(),
            parent,
            custom_runner: seg.custom_runner,
            collector_escapes: false,
            dynamic_registration: seg.dynamic_registration,
            span: seg.span,
            stdlib: false,
            file: None,
            kinds: Vec::new(),
            has_rust: false,
            rust_items: BTreeSet::new(),
            unannotated_rust: BTreeSet::new(),
        });
        self.node_roots.push(Some(root));
        self.node_local_keys.push(local_key);
        self.node_local_displays.push(local_display);
        self.node_local_positionals.push(local_positional);
        self.bodies.push(Vec::new());
        self.paths.push(paths);
        self.namespaces.push(namespace.to_vec());
        // An `implements` block's header names are recorded for dispatch.
        if let Some(header_end) = seg.header_end {
            let header = TextRange::new(seg.span.start(), header_end);
            let names = identifiers(tokens, text, header);
            self.impl_headers.push((root, ImplHeader { node, names }));
        }
        match seg.kind {
            NodeKind::Function
            | NodeKind::Class
            | NodeKind::Enum
            | NodeKind::Interface
            | NodeKind::TypeAlias
            | NodeKind::Global => {
                self.by_name
                    .entry((root, seg.name.clone()))
                    .or_default()
                    .push(node);
                self.by_name_all
                    .entry(seg.name.clone())
                    .or_default()
                    .push(node);
                self.by_scope
                    .entry((root, namespace.to_vec(), Name::new(&seg.name)))
                    .or_default()
                    .push(node);
            }
            NodeKind::Impl | NodeKind::Test | NodeKind::TestSet | NodeKind::Synthetic => {}
        }
        if matches!(
            seg.kind,
            NodeKind::Class | NodeKind::Enum | NodeKind::Interface | NodeKind::TypeAlias
        ) {
            self.by_type
                .entry((root, namespace.to_vec(), Name::new(&seg.name)))
                .or_default()
                .push(node);
        }
        node
    }

    /// All mutable type families reachable from a global's inferred type
    /// (walking class fields recursively so e.g. `Cache { entries: map<...> }`
    /// yields `{ Class(Cache), Map }`).
    fn global_mutable_kinds(&self, binding: LetLoc<'db>) -> BTreeSet<MutatedKind> {
        let Some(ty) = baml_compiler2_hir_ty::globals::global_value_type(self.db, binding) else {
            return BTreeSet::from([MutatedKind::Any]);
        };
        let mut out = BTreeSet::new();
        let mut visited = FxHashSet::default();
        self.collect_mutable_kinds(&ty, &mut out, &mut visited);
        if out.is_empty() && !is_immutable(&ty) {
            out.insert(MutatedKind::Any);
        }
        out
    }

    fn collect_mutable_kinds(
        &self,
        root_ty: &Ty<DeclName>,
        out: &mut BTreeSet<MutatedKind>,
        visited: &mut FxHashSet<DeclName>,
    ) {
        // Explicit worklist instead of recursion so arbitrarily long class-field
        // chains cannot exhaust the caller stack.
        let mut pending: Vec<Ty<DeclName>> = vec![root_ty.clone()];
        while let Some(ty) = pending.pop() {
            walk_ty(&ty, &mut |sub| match sub {
                Ty::Int
                | Ty::Bigint
                | Ty::Float
                | Ty::String
                | Ty::Bool
                | Ty::Null
                | Ty::Literal(..)
                | Ty::Enum(_)
                | Ty::EnumVariant(..)
                | Ty::Never
                | Ty::Union(_)
                | Ty::Tuple(_) => {}
                Ty::List(_) => {
                    out.insert(MutatedKind::Array);
                }
                Ty::Map { .. } => {
                    out.insert(MutatedKind::Map);
                }
                Ty::Class(name, _) => {
                    out.insert(MutatedKind::Class(name.clone()));
                    if visited.insert(name.clone()) {
                        if let Some(&class_loc) = self.class_locs.get(name) {
                            let fields = baml_compiler2_hir_ty::lower::resolve_class_fields(
                                self.db, class_loc,
                            );
                            for (_fname, field_ty, _attrs) in fields {
                                pending.push(field_ty.clone());
                            }
                        } else {
                            // Stdlib or external class whose fields are not indexed in
                            // `class_locs`: conservatively allow nested mutations of any kind.
                            out.insert(MutatedKind::Any);
                        }
                    }
                }
                // Function values, interfaces, type vars, unknown, media, etc.
                _ => {
                    out.insert(MutatedKind::Any);
                }
            });
        }
    }

    /// Analyze `$init_test` registrar captures:
    /// 1. Detect locals declared inside a `TestSet` collector that are read or
    ///    written by nested `Test`/`TestSet` nodes (directly, via local lambdas,
    ///    or via `MutatedKind` on captured mutable types).
    /// 2. Detect `collector_escapes` when a `TestSet` passes its `testset`
    ///    parameter to an arbitrary helper or calls `testing.registry()`.
    fn analyze_registrar_captures(
        &mut self,
        file: SourceFile,
        registrar: FunctionLoc<'db>,
        map: &AstSourceMap,
        tests: &[(TextRange, usize)],
        parents: &[Option<usize>],
    ) {
        struct CollectorBindingInfo {
            owner_set: usize,
            /// State keys for this binding: its own `$capture:<owner>::<name>#<ord>`
            /// plus collector-scoped mutable-family keys (`$capture:<owner>::@kind::<k>`)
            /// so aliases (`let ys = xs; ys[0] = 1; xs[0]`) and collector lambdas
            /// mutating shared mutable objects are always coupled soundly.
            keys: Vec<String>,
            /// Mutable type families reachable from this binding's type (empty for
            /// purely immutable primitives).
            mut_kinds: BTreeSet<MutatedKind>,
            /// True when this binding's type can hold a closure/callable (including
            /// `Ty::Function`, structs containing lambdas, `Unknown`, `TypeVar`).
            may_hold_callable: bool,
        }
        let db = self.db;
        let owner = BodyOwnerId::Function(registrar);
        let owner_body = baml_compiler2_hir::body::body(db, owner);
        let Some(expr_body) = owner_body.expr_body() else {
            return;
        };
        let index = baml_compiler2_hir::file_semantic_index(db, file);
        let inference = baml_compiler2_hir_ty::infer::infer_body(db, owner);
        let route = Route::Tests {
            map,
            tests,
            parents,
        };

        // Resolve local `Expr::Path` (single-segment `xs` OR dotted `xs.push(...)`
        // / `xs.length()`) -> `BindingId` via `FileSemanticIndex`.
        let resolve_local = |expr_id: baml_compiler2_ast::ExprId| -> Option<BindingId> {
            let Expr::Path(path) = &expr_body.exprs[expr_id] else {
                return None;
            };
            let first = path.segments().first()?;
            let span = map.expr_span(expr_id);
            if span.is_empty() {
                return None;
            }
            let scope = index.scope_at_offset(span.start(), None);
            index.visible_binding_at(scope, span.start(), first)
        };

        // 1. Identify ALL bindings declared directly in each `TestSet` collector
        //    scope (covers `Stmt::Let` including destructuring, `Stmt::For`,
        //    `Stmt::WhileLet`, `match` arms, etc. via `FileSemanticIndex::scope_bindings`).
        let mut binding_owner: FxHashMap<BindingId, CollectorBindingInfo> = FxHashMap::default();
        let mut bindings_by_owner: FxHashMap<usize, Vec<BindingId>> = FxHashMap::default();
        let mut name_ordinals: FxHashMap<(usize, Name), usize> = FxHashMap::default();
        for (scope_idx, sb) in index.scope_bindings.iter().enumerate() {
            let scope_id = baml_compiler2_hir::scope::FileScopeId::new(
                u32::try_from(scope_idx).expect("scope index fits in u32"),
            );
            for (b_idx, local) in sb.bindings.iter().enumerate() {
                let Ok(Some(node)) = Route::test_at(tests, parents, local.name_range) else {
                    continue;
                };
                if self.nodes[node].kind != NodeKind::TestSet {
                    continue;
                }
                let bid = BindingId::local(scope_id, b_idx);
                let ty = inference
                    .type_of_pat
                    .get(&local.bind_pattern)
                    .or_else(|| inference.type_of_pat.get(&local.pattern))
                    .cloned();
                let ord = name_ordinals.entry((node, local.name.clone())).or_insert(0);
                let per_binding_key = format!(
                    "{}{}::{}#{}",
                    crate::select::CAPTURED_LOCAL_PREFIX,
                    self.nodes[node].key,
                    local.name,
                    *ord
                );
                *ord += 1;

                // Scope mutable-family capture keys to the outermost enclosing
                // `testset` tree so an alias declared in a nested `testset`
                // (`let b = a`) shares its family key with the outer binding `a`
                // while keeping independent top-level `testset`s decoupled.
                let root_owner = outermost_testset(&self.nodes, node);
                let mut mut_kinds = BTreeSet::new();
                let mut keys = vec![per_binding_key];
                let may_hold_callable = match &ty {
                    Some(ty) if !is_immutable(ty) => {
                        let mut visited = FxHashSet::default();
                        self.collect_mutable_kinds(ty, &mut mut_kinds, &mut visited);
                        if mut_kinds.is_empty() {
                            mut_kinds.insert(MutatedKind::Any);
                        }
                        for kind in &mut_kinds {
                            keys.push(format!(
                                "{}{}::@kind::{}",
                                crate::select::CAPTURED_LOCAL_PREFIX,
                                self.nodes[root_owner].key,
                                mutated_kind_key(kind),
                            ));
                        }
                        mut_kinds.contains(&MutatedKind::Any)
                    }
                    Some(_) => false,
                    None => {
                        mut_kinds.insert(MutatedKind::Any);
                        keys.push(format!(
                            "{}{}::@kind::any",
                            crate::select::CAPTURED_LOCAL_PREFIX,
                            self.nodes[root_owner].key,
                        ));
                        true
                    }
                };
                binding_owner.insert(
                    bid,
                    CollectorBindingInfo {
                        owner_set: node,
                        keys,
                        mut_kinds,
                        may_hold_callable,
                    },
                );
                bindings_by_owner.entry(node).or_default().push(bid);
            }
        }

        // Track `ExprId`s that are receivers of compiler-synthesized
        // `testset._register_test` / `testset._register_test_set` calls.
        let mut synth_register_receivers: FxHashSet<baml_compiler2_ast::ExprId> =
            FxHashSet::default();
        for (_expr_id, expr) in expr_body.exprs.iter() {
            if let Expr::MemberAccess { base, member } = expr
                && matches!(member.as_str(), "_register_test" | "_register_test_set")
            {
                synth_register_receivers.insert(*base);
            }
        }
        // Check for `testset` collector parameter escaping or `testing.registry()`.
        for (expr_id, expr) in expr_body.exprs.iter() {
            let Ok(Some(node)) = route.expr(expr_id) else {
                continue;
            };
            let is_testset = self.nodes[node].kind == NodeKind::TestSet;
            let is_test = self.nodes[node].kind == NodeKind::Test;
            if !is_testset && !is_test {
                continue;
            }
            if is_testset && self.nodes[node].flags.testing_registry {
                self.nodes[node].collector_escapes = true;
            }
            if let Expr::Path(path) = expr
                && let Some(first) = path.segments().first()
                && first.as_str() == "testset"
                && !synth_register_receivers.contains(&expr_id)
                && !(path.segments().len() == 2
                    && matches!(
                        path.segments()[1].as_str(),
                        "_register_test" | "_register_test_set"
                    ))
                && resolve_local(expr_id).is_some_and(|bid| !binding_owner.contains_key(&bid))
            {
                if is_testset {
                    self.nodes[node].collector_escapes = true;
                } else {
                    let mut anc = self.nodes[node].parent;
                    while let Some(a) = anc {
                        if self.nodes[a].kind == NodeKind::TestSet {
                            self.nodes[a].collector_escapes = true;
                        }
                        anc = self.nodes[a].parent;
                    }
                }
            }
        }

        if binding_owner.is_empty() {
            return;
        }

        // 2. Find direct assignments to collector-owned bindings across the registrar.
        //    Track BOTH writes inside nested tests AND writes inside collector code
        //    / local lambdas (e.g. `let bump = () -> { count += 1 }`).
        let mut collector_lambda_writes: FxHashMap<usize, BTreeSet<String>> = FxHashMap::default();
        for (_stmt_id, stmt) in expr_body.stmts.iter() {
            let target = match stmt {
                Stmt::Assign { target, .. } | Stmt::AssignOp { target, .. } => *target,
                _ => continue,
            };
            let Ok(Some(node)) = route.expr(target) else {
                continue;
            };
            let root_target = peel_place_base(expr_body, target);
            if let Some(bid) = resolve_local(root_target)
                && let Some(info) = binding_owner.get(&bid)
            {
                if node != info.owner_set {
                    for cap_key in &info.keys {
                        self.nodes[node].captured_reads.insert(cap_key.clone());
                        self.nodes[node].captured_writes.insert(cap_key.clone());
                        if self.nodes[node].kind == NodeKind::TestSet {
                            collector_lambda_writes
                                .entry(node)
                                .or_default()
                                .insert(cap_key.clone());
                        }
                    }
                } else {
                    for cap_key in &info.keys {
                        collector_lambda_writes
                            .entry(info.owner_set)
                            .or_default()
                            .insert(cap_key.clone());
                    }
                }
            }
        }
        // Also record mutable collector bindings that can be mutated by a local
        // lambda in the collector (e.g. `let add = () -> { xs.push(1) }` or
        // `let add = () -> { push_one(xs) }`). Any binding captured by a lambda
        // inside `owner_set` (outside child tests) whose type is mutable is
        // recorded so calling that lambda from a child test couples cleanly.
        let mut collector_lambda_mutable_caps: FxHashMap<
            usize,
            Vec<(String, BTreeSet<MutatedKind>)>,
        > = FxHashMap::default();
        for (&owner_set, bids) in &bindings_by_owner {
            let owner_mutated = self.nodes[owner_set].mutated.clone();
            for bid in bids {
                let info = &binding_owner[bid];
                if info.mut_kinds.is_empty() {
                    continue;
                }
                if mut_kinds_intersect(&owner_mutated, &info.mut_kinds) {
                    for cap_key in &info.keys {
                        collector_lambda_writes
                            .entry(owner_set)
                            .or_default()
                            .insert(cap_key.clone());
                    }
                }
                for cap_key in &info.keys {
                    collector_lambda_mutable_caps
                        .entry(owner_set)
                        .or_default()
                        .push((cap_key.clone(), info.mut_kinds.clone()));
                }
            }
        }

        // 3. Find every read of a collector-owned binding inside a descendant
        //    `Test`/`TestSet` node, recording its mutable type families so
        //    `compute_reach_facts` checks transitive helper mutations too.
        let mut node_callable_owners: FxHashMap<usize, BTreeSet<usize>> = FxHashMap::default();
        for (expr_id, _) in expr_body.exprs.iter() {
            let Ok(Some(node)) = route.expr(expr_id) else {
                continue;
            };
            if let Some(bid) = resolve_local(expr_id)
                && let Some(info) = binding_owner.get(&bid)
                && node != info.owner_set
                && is_descendant(&self.nodes, node, info.owner_set)
            {
                for cap_key in &info.keys {
                    self.nodes[node].captured_reads.insert(cap_key.clone());
                    if !info.mut_kinds.is_empty() {
                        self.nodes[node]
                            .captured_read_kinds
                            .entry(cap_key.clone())
                            .or_default()
                            .extend(info.mut_kinds.iter().cloned());
                    }
                }
                if self.nodes[node].kind == NodeKind::TestSet && !info.mut_kinds.is_empty() {
                    let node_mutated = &self.nodes[node].mutated;
                    for cap_key in &info.keys {
                        if mut_kinds_intersect(node_mutated, &info.mut_kinds) {
                            collector_lambda_writes
                                .entry(node)
                                .or_default()
                                .insert(cap_key.clone());
                        }
                        collector_lambda_mutable_caps
                            .entry(node)
                            .or_default()
                            .push((cap_key.clone(), info.mut_kinds.clone()));
                    }
                }
                if info.may_hold_callable {
                    node_callable_owners
                        .entry(node)
                        .or_default()
                        .insert(info.owner_set);
                }
            }
        }
        // Any descendant reading a captured callable (or struct/container that
        // may hold a collector lambda) inherits collector lambda writes and
        // mutable capture kinds from every collector in the same outermost
        // `testset` tree (so a nested alias `let f = bump` carries `bump`'s
        // writes from the outer collector).
        for (node, owners) in node_callable_owners {
            let trees: BTreeSet<usize> = owners
                .iter()
                .map(|&o| outermost_testset(&self.nodes, o))
                .collect();
            let linked: BTreeSet<usize> = collector_lambda_writes
                .keys()
                .chain(collector_lambda_mutable_caps.keys())
                .copied()
                .filter(|&o| trees.contains(&outermost_testset(&self.nodes, o)))
                .collect();
            for owner_set in owners.into_iter().chain(linked) {
                if let Some(lwrites) = collector_lambda_writes.get(&owner_set) {
                    for lw in lwrites {
                        self.nodes[node].captured_reads.insert(lw.clone());
                        self.nodes[node].captured_writes.insert(lw.clone());
                    }
                }
                if let Some(mcaps) = collector_lambda_mutable_caps.get(&owner_set) {
                    for (cap_key, cap_kinds) in mcaps {
                        self.nodes[node].captured_reads.insert(cap_key.clone());
                        self.nodes[node]
                            .captured_read_kinds
                            .entry(cap_key.clone())
                            .or_default()
                            .extend(cap_kinds.iter().cloned());
                    }
                }
            }
        }
    }

    /// The edges and flags `owner`'s inference gives the nodes `route` sends
    /// its expressions and patterns to. `Err` with the span of an expression
    /// or pattern no node owns.
    fn add_body_edges(
        &mut self,
        owner_root: SourceRoot,
        owner: BodyOwnerId<'db>,
        route: &Route<'_>,
        edges: &mut [KindedEdges],
    ) -> Result<(), TextRange> {
        const TYPE: usize = EdgeKind::Type as usize;
        let db = self.db;
        let inference: &InferenceResult<'db> = baml_compiler2_hir_ty::infer::infer_body(db, owner);
        // The callee expressions: a resolution there is a call, anywhere else
        // a value.
        let owner_body = baml_compiler2_hir::body::body(db, owner);
        let callees: FxHashSet<baml_compiler2_ast::ExprId> = owner_body
            .expr_body()
            .map(|body| {
                body.exprs
                    .iter()
                    .filter_map(|(_, expr)| match expr {
                        baml_compiler2_ast::Expr::Call { callee, .. }
                        | baml_compiler2_ast::Expr::OptionalCall { callee, .. } => {
                            Some(baml_compiler2_hir_ty::effects::peel(body, *callee))
                        }
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let use_kind = |expr: &baml_compiler2_ast::ExprId| {
            if callees.contains(expr) {
                EdgeKind::Call as usize
            } else {
                EdgeKind::Value as usize
            }
        };
        let mut flags: FxHashMap<usize, Flags> = FxHashMap::default();
        let mut unannotated: FxHashMap<usize, BTreeSet<String>> = FxHashMap::default();
        let mut mutated: FxHashMap<usize, BTreeSet<MutatedKind>> = FxHashMap::default();
        let mut direct_global_writes: FxHashMap<usize, BTreeSet<usize>> = FxHashMap::default();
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
                self.add_type(
                    owner_root,
                    ty,
                    &mut edges[node][TYPE],
                    flags.entry(node).or_default(),
                );
            }
        }
        for (&pat, ty) in &inference.type_of_pat {
            if let Some(node) = sink(route.pat(pat)) {
                self.add_type(
                    owner_root,
                    ty,
                    &mut edges[node][TYPE],
                    flags.entry(node).or_default(),
                );
            }
        }
        for (&expr, resolution) in &inference.member_resolutions {
            if let Some(node) = sink(route.expr(expr)) {
                let kind = use_kind(&expr);
                self.add_resolution(
                    owner_root,
                    resolution,
                    &mut edges[node][kind],
                    flags.entry(node).or_default(),
                    unannotated.entry(node).or_default(),
                );
            }
        }
        for (&expr, path) in &inference.path_resolutions {
            if let Some(node) = sink(route.expr(expr)) {
                let kind = use_kind(&expr);
                let node_flags = flags.entry(node).or_default();
                let node_unannotated = unannotated.entry(node).or_default();
                for segment in &path.segments {
                    self.add_type(owner_root, &segment.ty, &mut edges[node][TYPE], node_flags);
                    if let Some(resolution) = &segment.resolution {
                        self.add_resolution(
                            owner_root,
                            resolution,
                            &mut edges[node][kind],
                            node_flags,
                            node_unannotated,
                        );
                    }
                }
            }
        }
        for (&expr, root) in &inference.global_roots {
            if let Some(node) = sink(route.expr(expr)) {
                match root.binding {
                    DeclRef::Source(binding) => {
                        self.add_target(
                            owner_root,
                            Target::Let(binding),
                            &mut edges[node][EdgeKind::Global as usize],
                        );
                    }
                    DeclRef::External(binding) => {
                        self.mark_external_interface(owner_root, binding.head(db).root());
                    }
                }
            }
        }
        // Typed-AST mutation scan: record field/index assignments, direct
        // global reassignments, `ObjectWrites`/`trust_me_bro` mutating methods
        // (e.g. `list.push`, `map.set`), and user Rust calls receiving mutable args.
        let is_stdlib_body = matches!(route, Route::Node(n) if self.nodes[*n].stdlib);
        let is_self_place = |expr_body: &baml_compiler2_ast::ExprBody,
                             expr: baml_compiler2_ast::ExprId|
         -> bool {
            let root = peel_place_base(expr_body, expr);
            matches!(&expr_body.exprs[root], Expr::Path(p) if p.segments().len() == 1 && p.segments()[0].as_str() == "self")
        };
        if let Some(expr_body) = owner_body.expr_body() {
            if matches!(owner, BodyOwnerId::Let(_)) {
                let can_fail = expr_body.stmts.iter().any(|(_, s)| {
                    matches!(
                        s,
                        Stmt::Throw { .. }
                            | Stmt::While { .. }
                            | Stmt::WhileLet { .. }
                            | Stmt::For { .. }
                            | Stmt::AssignOp {
                                op: baml_compiler2_ast::AssignOp::Div
                                    | baml_compiler2_ast::AssignOp::Mod
                                    | baml_compiler2_ast::AssignOp::Shl
                                    | baml_compiler2_ast::AssignOp::Shr,
                                ..
                            }
                    )
                }) || expr_body.exprs.iter().any(|(_, e)| {
                    matches!(
                        e,
                        Expr::Throw { .. }
                            | Expr::Call { .. }
                            | Expr::OptionalCall { .. }
                            | Expr::Index { .. }
                            | Expr::OptionalIndex { .. }
                            | Expr::Binary {
                                op: baml_compiler2_ast::BinaryOp::Div
                                    | baml_compiler2_ast::BinaryOp::Mod
                                    | baml_compiler2_ast::BinaryOp::Shl
                                    | baml_compiler2_ast::BinaryOp::Shr,
                                ..
                            }
                    )
                });
                if can_fail && let Route::Node(node) = route {
                    self.nodes[*node].flags.can_fail_init = true;
                }
            }
            for (_stmt_id, stmt) in expr_body.stmts.iter() {
                let target = match stmt {
                    Stmt::Assign { target, .. } | Stmt::AssignOp { target, .. } => *target,
                    _ => continue,
                };
                let Some(node) = sink(route.expr(target)) else {
                    continue;
                };
                match &expr_body.exprs[target] {
                    Expr::MemberAccess { base, .. }
                    | Expr::OptionalMemberAccess { base, .. }
                    | Expr::Index { base, .. }
                    | Expr::OptionalIndex { base, .. } => {
                        // In stdlib bodies, local scratch mutations (`parts.push`
                        // inside `assert.equal`) cannot mutate user globals; only
                        // mutations rooted at `self` (like `Array.sort_by`) can.
                        if is_stdlib_body && !is_self_place(expr_body, *base) {
                            continue;
                        }
                        let kind = inference
                            .type_of_expr
                            .get(base)
                            .map_or(MutatedKind::Any, mutated_kind_of_ty);
                        mutated.entry(node).or_default().insert(kind);
                    }
                    Expr::Path(path) => {
                        if let Some(root) = inference.global_roots.get(&target)
                            && let DeclRef::Source(binding) = root.binding
                            && let Some(&g_node) = self.loc_node.get(&Target::Let(binding))
                        {
                            direct_global_writes.entry(node).or_default().insert(g_node);
                        }
                        // Dotted field assignments (`b.value = 1`, `a.b.c = 2`)
                        // lower to multi-segment `Expr::Path`, not `MemberAccess`.
                        // Record the receiver's mutation family so helper
                        // functions mutating a class parameter (e.g. `set_box(b)`)
                        // couple callers that pass mutable globals or captures!
                        if path.segments().len() >= 2
                            && (!is_stdlib_body || path.segments()[0].as_str() == "self")
                        {
                            let recv_ty =
                                inference.path_resolutions.get(&target).and_then(|pres| {
                                    pres.segments
                                        .len()
                                        .checked_sub(2)
                                        .map(|idx| &pres.segments[idx].ty)
                                });
                            let kind = recv_ty.map_or(MutatedKind::Any, mutated_kind_of_ty);
                            mutated.entry(node).or_default().insert(kind);
                        }
                    }
                    _ => {
                        if !is_stdlib_body {
                            mutated.entry(node).or_default().insert(MutatedKind::Any);
                        }
                    }
                }
            }
            for (expr_id, expr) in expr_body.exprs.iter() {
                let (callee, args) = match expr {
                    Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args, .. } => {
                        (*callee, args)
                    }
                    _ => continue,
                };
                let Some(node) = sink(route.expr(expr_id)) else {
                    continue;
                };
                let peeled = baml_compiler2_hir_ty::effects::peel(expr_body, callee);
                let resolved_fn = resolved_call_function(db, inference, peeled);
                if let Some(func_ref) = resolved_fn {
                    match func_ref {
                        DeclRef::Source(func) => {
                            let fdata = function_data(db, func);
                            let is_object_writes =
                                fdata.directives.has(RustDirective::ObjectWrites);
                            let is_mutating_trust_me_bro = fdata.trust_me_bro.is_some()
                                && !matches!(
                                    fdata.name.as_str(),
                                    "at" | "slice"
                                        | "concat"
                                        | "entries"
                                        | "entry_at"
                                        | "length"
                                        | "len"
                                        | "get"
                                        | "has"
                                        | "keys"
                                        | "values"
                                        | "contains"
                                        | "index_of"
                                        | "clone"
                                        | "copy"
                                        | "is_empty"
                                        | "from"
                                        | "to_string"
                                        | "display"
                                        | "eq"
                                        | "ne"
                                        | "cmp"
                                        | "hash"
                                        | "_is_primitive_array"
                                );
                            let (recv_ty, recv_is_self) = match &expr_body.exprs[peeled] {
                                Expr::MemberAccess { base, .. }
                                | Expr::OptionalMemberAccess { base, .. } => (
                                    inference.type_of_expr.get(base),
                                    is_self_place(expr_body, *base),
                                ),
                                Expr::Path(path) if path.segments().len() >= 2 => {
                                    if let Some(pres) = inference.path_resolutions.get(&peeled)
                                        && pres.segments.len() >= 2
                                        && matches!(
                                            pres.segments
                                                .last()
                                                .and_then(|s| s.resolution.as_ref()),
                                            Some(MemberResolution::Method {
                                                receiver:
                                                    baml_compiler2_hir_ty::infer::Receiver::Bound,
                                                ..
                                            })
                                        )
                                    {
                                        let recv_seg = &pres.segments[pres.segments.len() - 2];
                                        (Some(&recv_seg.ty), path.segments()[0].as_str() == "self")
                                    } else {
                                        let first = args.first().map(|a| a.expr);
                                        (
                                            first.and_then(|e| inference.type_of_expr.get(&e)),
                                            first.is_some_and(|e| is_self_place(expr_body, e)),
                                        )
                                    }
                                }
                                _ => {
                                    let first = args.first().map(|a| a.expr);
                                    (
                                        first.and_then(|e| inference.type_of_expr.get(&e)),
                                        first.is_some_and(|e| is_self_place(expr_body, e)),
                                    )
                                }
                            };
                            if is_object_writes || is_mutating_trust_me_bro {
                                if is_stdlib_body && !recv_is_self {
                                    continue;
                                }
                                let receiver_can_mutate = if is_object_writes {
                                    recv_ty.is_none_or(|ty| !is_immutable(ty))
                                } else {
                                    // `//baml:trust_me_bro` marks inline-MIR stdlib
                                    // ops; treat them as mutating when called on a
                                    // mutable container/class (including nullable
                                    // unions like `arr?.push(1)`).
                                    recv_ty.is_some_and(ty_may_be_mutable_receiver)
                                };
                                if receiver_can_mutate {
                                    let kind = recv_ty.map_or(MutatedKind::Any, mutated_kind_of_ty);
                                    mutated.entry(node).or_default().insert(kind);
                                }
                            }
                            if is_user_rust_function(db, func) {
                                // User Rust code can mutate any mutable object passed
                                // to it (and unannotated Rust can mutate anything).
                                if fdata.effects.is_none() {
                                    mutated.entry(node).or_default().insert(MutatedKind::Any);
                                } else {
                                    let entry = mutated.entry(node).or_default();
                                    if let Some(ty) = recv_ty
                                        && !is_immutable(ty)
                                    {
                                        let mut visited = FxHashSet::default();
                                        self.collect_mutable_kinds(ty, entry, &mut visited);
                                    }
                                    for arg in args {
                                        if let Some(ty) = inference.type_of_expr.get(&arg.expr)
                                            && !is_immutable(ty)
                                        {
                                            let mut visited = FxHashSet::default();
                                            self.collect_mutable_kinds(ty, entry, &mut visited);
                                        }
                                    }
                                }
                            }
                        }
                        DeclRef::External(_) => {
                            mutated.entry(node).or_default().insert(MutatedKind::Any);
                        }
                    }
                } else if !is_stdlib_body {
                    // Indirect call in user code (closure / function value /
                    // callback): may mutate any mutable global.
                    mutated.entry(node).or_default().insert(MutatedKind::Any);
                }
            }
        }
        // What each call does, attributed to the code it sits in.
        // Skip compiler-synthesized `_register_test` / `_register_test_set` calls
        // in `$init_test` registrars: their arguments (name, runner, body lambda)
        // are walked individually, while the registration call itself carries a
        // synthetic `Hole::Indirect` from storing the test closure in `TestRegistry`.
        let is_synth_register_call = |expr_id: baml_compiler2_ast::ExprId| -> bool {
            if !matches!(route, Route::Tests { .. }) {
                return false;
            }
            let Some(eb) = owner_body.expr_body() else {
                return false;
            };
            let Expr::Call { callee, .. } = &eb.exprs[expr_id] else {
                return false;
            };
            matches!(
                &eb.exprs[*callee],
                Expr::MemberAccess { member, .. }
                    if matches!(member.as_str(), "_register_test" | "_register_test_set")
            )
        };
        for (&expr, effects) in baml_compiler2_hir_ty::effects::body_call_effects(db, owner) {
            if is_synth_register_call(expr) {
                continue;
            }
            if let Some(node) = sink(route.expr(expr)) {
                self.nodes[node].effects.absorb(effects);
            }
        }
        if let BodyOwnerId::Function(function) = owner
            && let Route::Node(node) = route
            && let Some(hook) =
                baml_compiler2_hir_ty::infer::trace_hooks::declaration_plan(db, function)
        {
            self.add_function(
                owner_root,
                hook.function,
                &mut edges[*node][EdgeKind::Call as usize],
                flags.entry(*node).or_default(),
                unannotated.entry(*node).or_default(),
            );
        }
        for (node, f) in flags {
            self.nodes[node].flags.merge(f);
        }
        for (node, fns) in unannotated {
            self.nodes[node].unannotated_rust.extend(fns);
        }
        for (node, kinds) in mutated {
            self.nodes[node].mutated.extend(kinds);
        }
        for (node, globals) in direct_global_writes {
            self.nodes[node].direct_global_writes.extend(globals);
        }
        stray.map_or(Ok(()), Err)
    }

    fn add_resolution(
        &mut self,
        owner_root: SourceRoot,
        resolution: &MemberResolution<'db>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
        unannotated: &mut BTreeSet<String>,
    ) {
        let db = self.db;
        match resolution {
            MemberResolution::Field { class, .. } => match class {
                DeclRef::Source(class) => self.add_target(owner_root, Target::Class(*class), edges),
                DeclRef::External(class) => {
                    self.mark_external_interface(owner_root, class.head(db).root());
                }
            },
            MemberResolution::Variant { enum_loc, .. } => match enum_loc {
                DeclRef::Source(item) => self.add_target(owner_root, Target::Enum(*item), edges),
                DeclRef::External(item) => {
                    self.mark_external_interface(owner_root, item.head(db).root());
                }
            },
            MemberResolution::Free { func } => {
                self.add_function(owner_root, *func, edges, flags, unannotated);
            }
            MemberResolution::Method { callee, .. } => {
                match callee {
                    MethodCallee::Inherent(func) => {
                        self.add_function(owner_root, *func, edges, flags, unannotated);
                    }
                    MethodCallee::Virtual {
                        interface, view, ..
                    } => {
                        self.add_interface(owner_root, *interface, edges);
                        self.add_type(owner_root, view, edges, flags);
                    }
                    MethodCallee::Concrete {
                        impl_block,
                        func,
                        frame_type_args,
                    } => {
                        match impl_block {
                            DeclRef::Source(block) => {
                                self.add_target(owner_root, Target::Impl(*block), edges);
                            }
                            DeclRef::External(block) => {
                                self.mark_external_interface(owner_root, block.package(db));
                            }
                        }
                        self.add_function(owner_root, *func, edges, flags, unannotated);
                        for ty in frame_type_args {
                            self.add_type(owner_root, ty, edges, flags);
                        }
                    }
                }
                if let Some(callable) = callee.callable(db) {
                    self.add_function(owner_root, callable, edges, flags, unannotated);
                }
            }
            MemberResolution::InterfaceVirtualField {
                interface, view, ..
            } => {
                self.add_interface(owner_root, *interface, edges);
                self.add_type(owner_root, view, edges, flags);
            }
        }
    }

    fn add_interface(
        &mut self,
        owner_root: SourceRoot,
        interface: baml_compiler2_hir_ty::extern_loc::InterfaceRef<'db>,
        edges: &mut FxHashSet<usize>,
    ) {
        match interface {
            DeclRef::Source(item) => self.add_target(owner_root, Target::Interface(item), edges),
            DeclRef::External(item) => {
                self.mark_external_interface(owner_root, item.head(self.db).root());
            }
        }
    }

    fn add_function(
        &mut self,
        owner_root: SourceRoot,
        func: FunctionRef<'db>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
        unannotated: &mut BTreeSet<String>,
    ) {
        let db = self.db;
        match func {
            // Package, dependency, and standard-library functions are nodes.
            DeclRef::Source(function) => {
                // Skip compiler-synthesized test registration methods so their
                // internal `TestRegistry` mutation / `Hole::Indirect` does not
                // taint every test leaf in `$init_test`.
                let lang = baml_compiler2_hir::package::lang_roots(db);
                if lang.is(LangPackage::Testing, function.file(db).source_root(db))
                    && matches!(
                        function_data(db, function).name.as_str(),
                        "_register_test" | "_register_test_set"
                    )
                {
                    return;
                }
                self.add_target(owner_root, Target::Function(function), edges);
                if is_user_rust_function(db, function)
                    && function_data(db, function).effects.is_none()
                {
                    unannotated.insert(self.rust_display_path(function));
                }
            }
            // A dependency served from its interface: not analyzed.
            DeclRef::External(function) => {
                self.mark_external_interface(owner_root, function.package(db));
            }
        }
        if is_current_package(db, func) {
            flags.current_package = true;
        }
        if is_testing_registry_call(db, func) {
            flags.testing_registry = true;
        }
    }

    fn rust_display_path(&self, function: FunctionLoc<'db>) -> String {
        let db = self.db;
        let file = function.file(db);
        let root = file.source_root(db);
        let prefix = self.root_labels.get(&root).map_or("root", String::as_str);
        rust_qualified_path(db, function, prefix)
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
                for &block in baml_compiler2_hir_ty::impls::package_impl_locs(db, root) {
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

    fn add_target(
        &mut self,
        owner_root: SourceRoot,
        target: Target<'db>,
        edges: &mut FxHashSet<usize>,
    ) {
        let db = self.db;
        if let Some(&node) = self.loc_node.get(&target) {
            edges.insert(node);
            return;
        }
        let file = target_file(db, target);
        let root = file.source_root(db);
        if self.analyzed_roots.contains(&root) {
            // Every location of every analyzed package was given a node when
            // its file was read, and every file is read before edges are built.
            self.record_incomplete(
                owner_root,
                format!("a declaration in `{}` has no node", file.path(db)),
            );
        } else if root.kind(db) == SourceRootKind::Stdlib {
            if let Some(node) = self.stdlib_node(target) {
                edges.insert(node);
            }
        } else {
            self.check_external_root(owner_root, root);
        }
    }

    /// A node for the standard-library declaration `target`, its bodies to be
    /// read by `build`'s worklist. `None` for a global: the standard
    /// library's globals are part of the toolchain, as before.
    fn stdlib_node(&mut self, target: Target<'db>) -> Option<usize> {
        let db = self.db;
        let kind = match target {
            Target::Function(_) => NodeKind::Function,
            Target::Class(_) => NodeKind::Class,
            Target::Enum(_) => NodeKind::Enum,
            Target::Interface(_) => NodeKind::Interface,
            Target::TypeAlias(_) => NodeKind::TypeAlias,
            Target::Impl(_) => NodeKind::Impl,
            Target::Let(_) => return None,
        };
        let node = self.push_stdlib_node(kind);
        self.loc_node.insert(target, node);
        // An interface's default methods answer virtual calls too.
        if let Target::Interface(item) = target {
            for &method in &interface_data(db, item).default_methods {
                self.bodies[node].push(BodyOwnerId::Function(method));
                self.nodes[node]
                    .implements
                    .insert(function_data(db, method).name.to_string());
            }
            self.pending.push(node);
        }
        if let Target::Function(function) = target {
            // A builtin has no body to read: its effects are its declaration's.
            if baml_compiler2_hir_ty::effects::builtin_effect_tags(db, function).is_some() {
                let effects = baml_compiler2_hir_ty::effects::function_effects(db, function);
                self.nodes[node].effects.absorb(effects);
            }
            self.bodies[node].push(BodyOwnerId::Function(function));
            let has_defaults =
                baml_compiler2_hir::signature::function_parameter_defaults(db, function)
                    .params
                    .iter()
                    .any(Option::is_some);
            if has_defaults {
                self.bodies[node].push(BodyOwnerId::ParameterDefaults(function));
            }
            self.pending.push(node);
        }
        Some(node)
    }

    fn push_stdlib_node(&mut self, kind: NodeKind) -> usize {
        let node = self.nodes.len();
        let key = format!("$stdlib::{}#{node}", kind.tag());
        self.nodes.push(Node {
            key: key.clone(),
            kind,
            display: String::new(),
            text: Fingerprint(0),
            positional: Fingerprint(0),
            edges: Vec::new(),
            flags: Flags::default(),
            effects: NodeEffects::default(),
            implements: BTreeSet::new(),
            mutable_global: false,
            global_mut_kinds: BTreeSet::new(),
            mutated: BTreeSet::new(),
            direct_global_writes: BTreeSet::new(),
            captured_reads: BTreeSet::new(),
            captured_writes: BTreeSet::new(),
            captured_read_kinds: BTreeMap::new(),
            ordinal: 0,
            site: None,
            parent: None,
            custom_runner: false,
            collector_escapes: false,
            dynamic_registration: false,
            span: TextRange::default(),
            stdlib: true,
            file: None,
            kinds: Vec::new(),
            has_rust: false,
            rust_items: BTreeSet::new(),
            unannotated_rust: BTreeSet::new(),
        });
        self.node_roots.push(None);
        self.node_local_keys.push(key);
        self.node_local_displays.push(String::new());
        self.node_local_positionals.push(0);
        self.bodies.push(Vec::new());
        self.paths.push(Vec::new());
        self.namespaces.push(Vec::new());
        node
    }

    /// The node of a standard-library class or enum, which reaches the
    /// methods of every standard-library `implements` block for it: a
    /// virtual call on a value of the type can land in any of them.
    fn stdlib_type_node(&mut self, owner_root: SourceRoot, name: &DeclName) -> usize {
        if let Some(&node) = self.stdlib_types.get(name) {
            return node;
        }
        let node = self.push_stdlib_node(NodeKind::Class);
        self.stdlib_types.insert(name.clone(), node);
        for function in self.stdlib_type_impls(name) {
            let mut targets = FxHashSet::default();
            self.add_target(owner_root, Target::Function(function), &mut targets);
            let method = function_data(self.db, function).name.to_string();
            for &target in &targets {
                self.nodes[target].implements.insert(method.clone());
            }
            self.deferred_edges
                .extend(targets.into_iter().map(|target| (node, target)));
        }
        node
    }

    /// A reference to an opaque interface-served package whose source is not
    /// in this database.
    fn mark_external_interface(&mut self, owner_root: SourceRoot, root: SourceRoot) {
        if root.kind(self.db) != SourceRootKind::Stdlib {
            self.record_incomplete(owner_root, USES_OTHER_PACKAGES.to_owned());
        }
    }

    /// A reference out of the analyzed packages: the standard library is part
    /// of the toolchain; anything else not in `analyzed_roots` is a dependency
    /// the snapshot does not cover.
    fn check_external_root(&mut self, owner_root: SourceRoot, root: SourceRoot) {
        if self.analyzed_roots.contains(&root) {
            return;
        }
        if root.kind(self.db) != SourceRootKind::Stdlib {
            self.record_incomplete(owner_root, USES_OTHER_PACKAGES.to_owned());
        }
    }

    fn add_type(
        &mut self,
        owner_root: SourceRoot,
        ty: &Ty<DeclName>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
    ) {
        let lang = baml_compiler2_hir::package::lang_roots(self.db);
        let mut external = Vec::new();
        let mut stdlib = Vec::new();
        walk_ty(ty, &mut |ty| {
            if let Ty::Class(name, _) | Ty::Enum(name) = ty
                && !self.analyzed_roots.contains(&name.root())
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
            if self.analyzed_roots.contains(&name.root()) {
                if let Some(nodes) =
                    self.by_type
                        .get(&(name.root(), name.namespace().clone(), name.name().clone()))
                {
                    edges.extend(nodes.iter().copied());
                } else if let Some(nodes) =
                    self.by_name.get(&(name.root(), name.name().to_string()))
                {
                    // Not where its namespace says: by name within its root.
                    edges.extend(nodes.iter().copied());
                }
            } else if lang.is(LangPackage::Baml, name.root()) {
                // A type alone does nothing outside the engine; the calls
                // that use it do, and are counted where they are.
                if is_position_type(lang, name) {
                    flags.position_sensitive = true;
                }
            } else {
                external.push(name.root());
            }
        });
        for root in external {
            self.check_external_root(owner_root, root);
        }
        // A standard-library value's implementations are not nodes; a virtual
        // call on it can land in one, so their effects count where the type
        // is named.
        for name in stdlib {
            if name.root().kind(self.db) == SourceRootKind::Stdlib {
                edges.insert(self.stdlib_type_node(owner_root, &name));
            }
        }
    }
}

/// Whether `func` is a user-defined `rust function` (or `rust class` method).
fn is_user_rust_function(db: &dyn baml_compiler2_hir::Db, func: FunctionLoc<'_>) -> bool {
    func.file(db).source_root(db).kind(db) != SourceRootKind::Stdlib
        && matches!(
            baml_compiler2_hir::body::function_body(db, func).as_ref(),
            FunctionBody::Builtin(BuiltinKind::Vm | BuiltinKind::Io)
        )
}

/// Canonical BAML item path within a package (e.g. `"root.parse_uuid"`,
/// `"root.oauth.verify"`, `"root.Counter.inc"`), matching
/// `baml_rust_workspace::package::RustFunction::path`.
fn rust_item_path(db: &dyn baml_compiler2_hir::Db, func: FunctionLoc<'_>) -> String {
    rust_qualified_path(db, func, "root")
}

fn rust_qualified_path(
    db: &dyn baml_compiler2_hir::Db,
    func: FunctionLoc<'_>,
    root_prefix: &str,
) -> String {
    let file = func.file(db);
    let namespace = file_package(db, file).namespace_path;
    let class_name = match method_owner(db, func) {
        Some(MethodOwner::Class(class)) => Some(class_data(db, class).name.clone()),
        _ => None,
    };
    let name = &function_data(db, func).name;
    std::iter::once(root_prefix)
        .chain(namespace.iter().map(Name::as_str))
        .chain(class_name.as_ref().map(Name::as_str))
        .chain(std::iter::once(name.as_str()))
        .collect::<Vec<_>>()
        .join(".")
}

/// Canonical BAML item path for a `rust class` within its package
/// (e.g. `"root.Counter"`).
fn rust_class_path(db: &dyn baml_compiler2_hir::Db, class: ClassLoc<'_>) -> String {
    let file = class.file(db);
    let namespace = file_package(db, file).namespace_path;
    let name = &class_data(db, class).name;
    std::iter::once("root")
        .chain(namespace.iter().map(Name::as_str))
        .chain(std::iter::once(name.as_str()))
        .collect::<Vec<_>>()
        .join(".")
}

/// Precompute the index of the innermost enclosing range in `tests` for each
/// entry. `tests` must be sorted by `(start asc, end desc)` with nested or
/// disjoint ranges.
fn compute_enclosing_parents(tests: &[(TextRange, usize)]) -> Vec<Option<usize>> {
    let mut parents = vec![None; tests.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (i, &(range, _)) in tests.iter().enumerate() {
        while let Some(&top) = stack.last() {
            if tests[top].0.contains_range(range) {
                break;
            }
            stack.pop();
        }
        parents[i] = stack.last().copied();
        stack.push(i);
    }
    parents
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
        parents: &'a [Option<usize>],
    },
}

impl Route<'_> {
    fn expr(&self, expr: baml_compiler2_ast::ExprId) -> Result<Option<usize>, TextRange> {
        match self {
            Route::Node(node) => Ok(Some(*node)),
            Route::Tests {
                map,
                tests,
                parents,
            } => Self::test_at(tests, parents, map.expr_span(expr)),
        }
    }

    fn pat(&self, pat: baml_compiler2_ast::PatId) -> Result<Option<usize>, TextRange> {
        match self {
            Route::Node(node) => Ok(Some(*node)),
            Route::Tests {
                map,
                tests,
                parents,
            } => Self::test_at(tests, parents, map.pattern_span(pat)),
        }
    }

    fn test_at(
        tests: &[(TextRange, usize)],
        parents: &[Option<usize>],
        span: TextRange,
    ) -> Result<Option<usize>, TextRange> {
        if span.is_empty() {
            return Ok(None);
        }
        // `tests` is sorted by start ascending, then end descending (outer
        // strictly before inner) and ranges are nested or disjoint, so any
        // range containing `span` is either `tests[at - 1]` or one of its
        // strict enclosing ancestors along `parents` (O(log N + depth)).
        let at = tests.partition_point(|(range, _)| range.start() <= span.start());
        if at == 0 {
            return Err(span);
        }
        let mut cur = Some(at - 1);
        while let Some(idx) = cur {
            let (range, node) = tests[idx];
            if range.contains_range(span) {
                return Ok(Some(node));
            }
            cur = parents[idx];
        }
        Err(span)
    }
}

/// Independent facts about what a function does that are not effects.
#[derive(Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
struct Flags {
    /// Calls `reflect.Package.current()`.
    current_package: bool,
    /// Handles error-context values, which carry source positions.
    position_sensitive: bool,
    /// Calls `testing.registry` or `testing.TestRegistry.*`, which can
    /// dynamically register tests outside top-level `test`/`testset` blocks.
    testing_registry: bool,
    /// A global initializer that may throw or panic at `$init` time.
    can_fail_init: bool,
}

/// What a node's code does outside the engine (BEP-91), as test impact keeps
/// it: the effects of every call in the node, its holes reduced to what
/// [`ImpactGraph::resolve`] fills them from.
#[derive(Clone, Default, PartialEq, Eq)]
struct NodeEffects {
    tags: EffectTags,
    /// Code no analysis sees: every flag.
    top: bool,
    /// A function value the inference lost: anything the root reaches.
    indirect: bool,
    /// Interface methods called virtually, by name: whatever the root
    /// reaches that implements one.
    calls: BTreeSet<String>,
}

impl NodeEffects {
    fn is_empty(&self) -> bool {
        self.tags.is_empty() && !self.top && !self.indirect && self.calls.is_empty()
    }

    fn absorb(&mut self, effects: &Effects<'_>) {
        self.tags = self.tags.union(effects.tags);
        for hole in &effects.holes {
            match hole {
                Hole::Top => self.top = true,
                Hole::Indirect => self.indirect = true,
                Hole::InterfaceMethod { method, .. } | Hole::Dispatch(method) => {
                    self.calls.insert(method.to_string());
                }
                // The argument is spelled at a caller the root reaches,
                // whose own calls count it.
                Hole::Param(_) => {}
            }
        }
    }

    fn join(&mut self, other: &NodeEffects) {
        self.tags = self.tags.union(other.tags);
        self.top |= other.top;
        self.indirect |= other.indirect;
        self.calls.extend(other.calls.iter().cloned());
    }
}

/// Legacy monolithic external-state key (kept for backwards-compatible
/// snapshots and unit tests).
pub const EXTERNAL_STATE: &str = "$external-state";
/// Filesystem external resource domain (`FsRead`, `FsWrite`, `Process`, `Rust(⊤)`).
pub const EXTERNAL_FS: &str = "$external-fs";
/// Network external resource domain (`Net`, `Process`, `Rust(⊤)`).
pub const EXTERNAL_NET: &str = "$external-net";
/// Named-lock external resource domain (`Lock`, `Process`, `Rust(⊤)`).
pub const EXTERNAL_LOCK: &str = "$external-lock";
/// Subprocess external resource domain (`Process`, `Rust(⊤)`).
pub const EXTERNAL_PROCESS: &str = "$external-process";

/// Whether `key` names any external-world state domain.
pub fn is_external_state(key: &str) -> bool {
    matches!(
        key,
        EXTERNAL_STATE | EXTERNAL_FS | EXTERNAL_NET | EXTERNAL_LOCK | EXTERNAL_PROCESS
    )
}

/// A resolved effect's tags by name, sorted, or [`UNKNOWN_EFFECTS`] when the
/// effect is unknown.
fn effect_names(effects: &NodeEffects) -> Vec<String> {
    if effects.top {
        return vec![UNKNOWN_EFFECTS.to_string()];
    }
    let mut names: Vec<String> = effects
        .tags
        .iter()
        .map(|tag| tag.name().to_string())
        .collect();
    names.sort();
    names.dedup();
    names
}

impl Flags {
    fn merge(&mut self, other: Flags) {
        self.current_package |= other.current_package;
        self.position_sensitive |= other.position_sensitive;
        self.testing_registry |= other.testing_registry;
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

fn segment(kind: NodeKind, name: String, span: TextRange) -> Segment {
    Segment {
        kind,
        name,
        span,
        owned_start: span.start(),
        header_end: None,
        site: None,
        excluded_spans: Vec::new(),
        custom_runner: false,
        dynamic_registration: false,
        test_decl: None,
    }
}

/// True iff `range` consists of a single string literal token (and no
/// operators, calls, or interpolation expressions like `"a" + mk_name() + "b"`).
/// Returns `true` if registering `decl` or any nested `test`/`testset`
/// descendant could fail at registration time (custom `with` runner,
/// non-literal name expression, or a name containing the reserved `::`
/// separator).
fn registration_can_fail(
    tokens: &baml_syntax::token::Tokens,
    text: &str,
    decl: &baml_compiler2_ast::lower_tree::TestDecl,
) -> bool {
    let raw_name = text[decl.name_range].trim();
    let decoded_name_has_sep = baml_compiler2_ast::parse_string_attr_value(raw_name)
        .map_or_else(|| raw_name.contains("::"), |s| s.contains("::"));
    decl.runner_range.is_some()
        || !is_single_string_literal(tokens, decl.name_range)
        || decoded_name_has_sep
        || decl
            .children
            .iter()
            .any(|child| registration_can_fail(tokens, text, child))
}

fn is_single_string_literal(tokens: &baml_syntax::token::Tokens, range: TextRange) -> bool {
    let first = match tokens.token_at_offset(range.start()) {
        baml_syntax::token::TokenAtOffset::Single(idx)
        | baml_syntax::token::TokenAtOffset::Between { left: idx, .. } => idx.index(),
        baml_syntax::token::TokenAtOffset::None => return false,
    };
    let mut saw_string = false;
    for idx in tokens.iter().skip(first) {
        let r = tokens.range(idx);
        if r.start() >= range.end() {
            break;
        }
        if r.end() <= range.start() {
            continue;
        }
        let kind = tokens.kind(idx);
        if kind.is_trivia() {
            continue;
        }
        if !saw_string
            && matches!(
                kind,
                TokenKind::String | TokenKind::RawString | TokenKind::LegacyHashString
            )
        {
            saw_string = true;
        } else {
            return false;
        }
    }
    saw_string
}

fn ty_may_be_mutable_receiver(ty: &Ty<DeclName>) -> bool {
    match ty {
        Ty::List(_) | Ty::Map { .. } | Ty::Class(..) => true,
        Ty::Union(members) => members.iter().any(ty_may_be_mutable_receiver),
        _ => false,
    }
}

fn mutated_kind_key(kind: &MutatedKind) -> String {
    match kind {
        MutatedKind::Array => "array".to_owned(),
        MutatedKind::Map => "map".to_owned(),
        MutatedKind::Class(name) => {
            let ns: Vec<&str> = name.namespace().iter().map(Name::as_str).collect();
            format!("class:{}:{}", ns.join("."), name.name())
        }
        MutatedKind::Any => "any".to_owned(),
    }
}

fn is_testing_registry_call(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let DeclRef::Source(function) = func else {
        return false;
    };
    let root = function.file(db).source_root(db);
    if !lang.is(LangPackage::Testing, root) {
        return false;
    }
    let name = callable_display_name(db, func);
    if matches!(name.as_str(), "_register_test" | "_register_test_set") {
        return false;
    }
    if name == "registry" {
        return true;
    }
    callable_owner_type(db, func).is_some_and(|owner| {
        owner.is_lang_root_type(lang, LangPackage::Testing, "TestRegistry")
            || owner.is_lang_root_type(lang, LangPackage::Testing, "TestCollector")
    })
}

fn resolved_call_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    inference: &InferenceResult<'db>,
    callee: baml_compiler2_ast::ExprId,
) -> Option<FunctionRef<'db>> {
    if let Some(res) = inference.member_resolutions.get(&callee) {
        return match res {
            MemberResolution::Free { func } => Some(*func),
            MemberResolution::Method { callee, .. } => match callee {
                MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => Some(*func),
                MethodCallee::Virtual { .. } => callee.callable(db),
            },
            _ => None,
        };
    }
    if let Some(path) = inference.path_resolutions.get(&callee)
        && let Some(last) = path.segments.last()
        && let Some(res) = &last.resolution
    {
        return match res {
            MemberResolution::Free { func } => Some(*func),
            MemberResolution::Method { callee, .. } => match callee {
                MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => Some(*func),
                MethodCallee::Virtual { .. } => callee.callable(db),
            },
            _ => None,
        };
    }
    None
}

fn mutated_kind_of_ty(ty: &Ty<DeclName>) -> MutatedKind {
    match ty {
        Ty::Class(name, _) => MutatedKind::Class(name.clone()),
        Ty::List(_) => MutatedKind::Array,
        Ty::Map { .. } => MutatedKind::Map,
        Ty::Union(members) => {
            let mut non_null = members.iter().filter(|m| !matches!(m, Ty::Null));
            match (non_null.next(), non_null.next()) {
                (Some(only), None) => mutated_kind_of_ty(only),
                _ => MutatedKind::Any,
            }
        }
        _ => MutatedKind::Any,
    }
}

fn peel_place_base(
    body: &baml_compiler2_ast::ExprBody,
    mut expr: baml_compiler2_ast::ExprId,
) -> baml_compiler2_ast::ExprId {
    loop {
        match &body.exprs[expr] {
            Expr::MemberAccess { base, .. }
            | Expr::OptionalMemberAccess { base, .. }
            | Expr::Index { base, .. }
            | Expr::OptionalIndex { base, .. } => expr = *base,
            _ => return expr,
        }
    }
}

fn is_descendant(nodes: &[Node], mut node: usize, ancestor: usize) -> bool {
    while let Some(p) = nodes[node].parent {
        if p == ancestor {
            return true;
        }
        node = p;
    }
    false
}

fn outermost_testset(nodes: &[Node], mut node: usize) -> usize {
    while let Some(p) = nodes[node].parent {
        node = p;
    }
    node
}

/// Hash of any enclosing control-flow brace headers (`if`/`for`/`while`/`match`)
/// open inside `parent_body` at each offset in `child_starts`. Returns `0` for
/// any child sitting directly at the top level of `parent_body`.
///
/// Scans `parent_body` tokens once in O(tokens) instead of rescanning from
/// `parent_body.start()` for every child.
fn enclosing_cf_header_hashes(
    tokens: &baml_syntax::token::Tokens,
    text: &str,
    parent_body: TextRange,
    child_starts: &[TextSize],
) -> Vec<u128> {
    let mut out = vec![0u128; child_starts.len()];
    if child_starts.is_empty() {
        return out;
    }
    let first = match tokens.token_at_offset(parent_body.start()) {
        baml_syntax::token::TokenAtOffset::Single(idx)
        | baml_syntax::token::TokenAtOffset::Between { left: idx, .. } => idx.index(),
        baml_syntax::token::TokenAtOffset::None => return out,
    };
    let mut order: Vec<usize> = (0..child_starts.len()).collect();
    order.sort_by_key(|&i| child_starts[i]);

    let hash_stack = |stack: &[u128]| -> u128 {
        if stack.is_empty() {
            return 0;
        }
        let mut h = Xxh3::new();
        for frame in stack {
            h.update(&frame.to_le_bytes());
        }
        h.digest128()
    };

    let mut stack: Vec<u128> = Vec::new();
    let mut header = Xxh3::new();
    let mut seen_outer_brace = false;
    let mut cursor = 0usize;
    for idx in tokens.iter().skip(first) {
        let r = tokens.range(idx);
        if r.start() >= parent_body.end() {
            break;
        }
        while cursor < order.len() && r.start() >= child_starts[order[cursor]] {
            out[order[cursor]] = hash_stack(&stack);
            cursor += 1;
        }
        if cursor >= order.len() {
            break;
        }
        if r.start() < parent_body.start() || r.is_empty() {
            continue;
        }
        let kind = tokens.kind(idx);
        match kind {
            TokenKind::Whitespace
            | TokenKind::Newline
            | TokenKind::LineComment
            | TokenKind::BlockComment
            | TokenKind::UnclosedBlockComment => {}
            TokenKind::LBrace => {
                if !seen_outer_brace {
                    seen_outer_brace = true;
                    header.reset();
                } else {
                    stack.push(header.digest128());
                    header.reset();
                }
            }
            TokenKind::RBrace => {
                stack.pop();
                header.reset();
            }
            TokenKind::Semicolon => {
                header.reset();
            }
            _ => {
                header.update(&[kind as u8]);
                header.update(text[r].as_bytes());
                header.update(&[0]);
            }
        }
    }
    if cursor < order.len() {
        let final_hash = hash_stack(&stack);
        for &i in &order[cursor..] {
            out[i] = final_hash;
        }
    }
    out
}

fn positional_with_dep_label(dep_label: Option<&str>, local_positional: u128) -> Fingerprint {
    let mut h = Xxh3::new();
    if let Some(label) = dep_label {
        h.update(label.as_bytes());
        h.update(&[0]);
    }
    h.update(&local_positional.to_le_bytes());
    Fingerprint(h.digest128())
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

/// Whether `func` is `reflect.Package.current` or `reflect.Package.root`.
/// The analyzed package is the program's root, so both name it.
fn is_current_package(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    matches!(callable_display_name(db, func).as_str(), "current" | "root")
        && callable_owner_type(db, func).is_some_and(|owner| {
            owner.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                LangPackage::Reflect,
                "Package",
            )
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

/// The fingerprint of `range`'s significant tokens (skipping any tokens inside
/// `excluded`, e.g. nested `test`/`testset` children of a `testset` collector),
/// and the paths they write.
fn token_fingerprint_excluding(
    tokens: &baml_syntax::token::Tokens,
    text: &str,
    range: TextRange,
    body_start: TextSize,
    excluded: &[TextRange],
) -> (Fingerprint, Vec<Vec<String>>) {
    let mut h = Xxh3::new();
    let mut paths = Paths::default();
    let mut last_newline = true;
    // Whether a space or comment separates the next token from the previous
    // one on its line. The parser reads `a\n- 1` and `a\n-1` differently, so
    // whether tokens touch counts; how much space is between them does not.
    let mut gap = false;
    // Start at the token containing `range.start()` and stop past
    // `range.end()`, so a file's declarations do not each scan every token.
    let first = match tokens.token_at_offset(range.start()) {
        baml_syntax::token::TokenAtOffset::Single(idx)
        | baml_syntax::token::TokenAtOffset::Between { left: idx, .. } => idx.index(),
        baml_syntax::token::TokenAtOffset::None => tokens.len(),
    };
    let mut excl_idx = 0usize;
    for idx in tokens.iter().skip(first) {
        let r = tokens.range(idx);
        if r.start() >= range.end() {
            break;
        }
        if r.start() < range.start() || r.end() > range.end() || r.is_empty() {
            continue;
        }
        while excl_idx < excluded.len() && excluded[excl_idx].end() <= r.start() {
            excl_idx += 1;
        }
        if excl_idx < excluded.len() && excluded[excl_idx].contains_range(r) {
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
                // `root.class.Al` names the alias `Al` in `class/`.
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
                // The standard library is the toolchain's: it takes no part in
                // a fingerprint, and neither do the package's edges into it.
                if n.stdlib {
                    return Fingerprint(0);
                }
                let mut h = Xxh3::new();
                h.update(n.kind.tag().as_bytes());
                h.update(&[0]);
                h.update(n.key.as_bytes());
                h.update(&[0]);
                h.update(&n.text.0.to_le_bytes());
                h.update(&[u8::from(n.mutable_global)]);
                h.update(&n.ordinal.to_le_bytes());
                let mut targets: Vec<&str> = n
                    .edges
                    .iter()
                    .filter(|&&t| !nodes[t].stdlib)
                    .map(|&t| nodes[t].key.as_str())
                    .collect();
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
                .filter(|&&t| !nodes[t].stdlib)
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
