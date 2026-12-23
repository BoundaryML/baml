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

use baml_base::{LangPackage, Name, SourceFile, SourceRoot, SourceRootKind, line_index::LineIndex};
use baml_compiler2_ast::{AstSourceMap, BuiltinKind, EffectTags, FunctionOrigin};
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
    /// For a global: whether its value can change after `$init`.
    mutable_global: bool,
    /// For a class or enum: its index among the package's classes (or enums)
    /// in declaration order. The engine numbers them this way, and the
    /// number can show, as in a value's structural hash.
    ordinal: u32,
    /// For a test: its runtime site key.
    site: Option<String>,
    /// For a test: whether this declaration is a `testset` rather than a leaf `test`.
    is_testset: bool,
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
    is_testset: bool,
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
        Self::build_with_rust(db, package, &RustImpact::default())
    }

    /// Analyze `package`, applying `rust_impact` to salt nodes whose Rust
    /// implementations changed since the base revision.
    pub fn build_with_rust(
        db: &dyn baml_compiler2_hir::Db,
        package: SourceRoot,
        rust_impact: &RustImpact,
    ) -> Self {
        Builder::new(db, package, rust_impact).build()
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
                .filter(|&n| !self.nodes[n].stdlib)
                .map(|n| condensed.node_hash[n].0)
                .collect();
            hashes.sort_unstable();
            let mut h = Xxh3::new();
            for x in hashes {
                h.update(&x.to_le_bytes());
            }
            // Reflection lists declarations in declaration order.
            for node in self.nodes.iter().filter(|n| !n.stdlib) {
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
        let everything = {
            let mut effects = NodeEffects::default();
            for node in &self.nodes {
                effects.join(&node.effects);
            }
            effects
        };
        let whole = self.reach_facts(&everything, &all, &position);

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
                local = self.reach_facts(&node.effects, &closure, &position);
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
                effects: facts.effects.clone(),
                unannotated_rust: facts.unannotated_rust.clone(),
                is_testset: node.is_testset,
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
    fn reach_facts(&self, own: &NodeEffects, reach: &[usize], position: &[u128]) -> ReachFacts {
        let position_sensitive = reach
            .iter()
            .any(|&n| self.nodes[n].flags.position_sensitive);
        let positions = position_sensitive.then(|| {
            let mut values: Vec<u128> = reach
                .iter()
                .filter(|&&n| !self.nodes[n].stdlib)
                .map(|&n| position[n])
                .collect();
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
        let effects = effect_names(&self.resolve(own, reach));
        let io = io_of_effects(effects.iter().map(String::as_str));
        let (external_read, external_write) = (io.reads_external, io.writes_external);
        if external_write || external_read {
            reads_mutable.push(EXTERNAL_STATE.to_string());
        }
        if external_write {
            writes_mutable.push(EXTERNAL_STATE.to_string());
        }
        reads_mutable.sort();
        writes_mutable.sort();
        let mut unannotated_rust: Vec<String> = reach
            .iter()
            .flat_map(|&n| self.nodes[n].unannotated_rust.iter().cloned())
            .collect();
        unannotated_rust.sort();
        unannotated_rust.dedup();
        ReachFacts {
            positions,
            reads_mutable,
            writes_mutable,
            effects,
            unannotated_rust,
        }
    }

    /// `own`, with its holes filled from the code of `reach`: an untraced
    /// function value can be anything `reach` holds, and a virtual call can
    /// land in any implementation `reach` holds, until nothing new is filled.
    fn resolve(&self, own: &NodeEffects, reach: &[usize]) -> NodeEffects {
        let mut out = own.clone();
        let mut filled_indirect = false;
        let mut filled_calls: BTreeSet<String> = BTreeSet::new();
        loop {
            let before = out.clone();
            if out.indirect && !filled_indirect {
                filled_indirect = true;
                for &n in reach {
                    out.join(&self.nodes[n].effects);
                }
            }
            let calls: Vec<String> = out.calls.difference(&filled_calls).cloned().collect();
            for method in calls {
                for &n in reach {
                    if self.nodes[n].implements.contains(&method) {
                        out.join(&self.nodes[n].effects);
                    }
                }
                filled_calls.insert(method);
            }
            if out == before {
                return out;
            }
        }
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
    /// The mutable globals reached, and [`EXTERNAL_STATE`] if reached.
    reads_mutable: Vec<String>,
    /// What of `reads_mutable` the reach can change: every mutable global
    /// (a method call on one can do either), and [`EXTERNAL_STATE`] if
    /// anything reached writes it.
    writes_mutable: Vec<String>,
    /// The effects reached, by name, sorted, or [`UNKNOWN_EFFECTS`].
    effects: Vec<String>,
    /// Unannotated user `rust function`s reached, sorted.
    unannotated_rust: Vec<String>,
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
    package: SourceRoot,
    rust_impact: &'a RustImpact,
    /// `self.package` plus every transitive non-stdlib dependency root loaded
    /// into this graph.
    analyzed_roots: FxHashSet<SourceRoot>,
    /// Canonical label for each dependency root (e.g. `"auth"` or
    /// `"auth/crypto"`); `self.package` is not in this map.
    root_labels: FxHashMap<SourceRoot, String>,
    nodes: Vec<Node>,
    /// Which analyzed `SourceRoot` owns each node (parallel to `nodes`).
    node_roots: Vec<SourceRoot>,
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
        package: SourceRoot,
        rust_impact: &'a RustImpact,
    ) -> Self {
        Self {
            db,
            package,
            rust_impact,
            analyzed_roots: FxHashSet::default(),
            root_labels: FxHashMap::default(),
            nodes: Vec::new(),
            node_roots: Vec::new(),
            loc_node: FxHashMap::default(),
            by_name: FxHashMap::default(),
            by_name_all: FxHashMap::default(),
            by_scope: FxHashMap::default(),
            namespaces: Vec::new(),
            by_type: FxHashMap::default(),
            bodies: Vec::new(),
            registrars: Vec::new(),
            paths: Vec::new(),
            impl_headers: Vec::new(),
            placed: Vec::new(),
            incomplete: BTreeSet::new(),
            stdlib_impls: None,
            stdlib_types: FxHashMap::default(),
            pending: Vec::new(),
            deferred_edges: Vec::new(),
        }
    }

    /// Discover `self.package` and every transitive non-stdlib dependency
    /// reachable via `SourceRoot::dependencies`, in deterministic BFS order.
    fn discover_packages(&mut self) -> Vec<(SourceRoot, Option<String>)> {
        let db = self.db;
        let mut packages: Vec<(SourceRoot, Option<String>)> = vec![(self.package, None)];
        self.analyzed_roots.insert(self.package);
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

    fn build(mut self) -> ImpactGraph {
        let db = self.db;
        let packages = self.discover_packages();
        let mut key_counts: FxHashMap<String, usize> = FxHashMap::default();
        let mut all_sources: Vec<(String, SourceFile)> = Vec::new();
        for (root, dep_label) in &packages {
            let mut files: Vec<(String, SourceFile)> = root
                .files(db)
                .iter()
                .map(|&file| (file.path(db).to_string(), file))
                .collect();
            files.sort_by(|a, b| a.0.cmp(&b.0));
            for (rel, file) in &files {
                self.add_file(*root, dep_label.as_deref(), rel, *file, &mut key_counts);
                let source_key = match dep_label {
                    Some(label) => format!("dep::{label}::{rel}"),
                    None => rel.clone(),
                };
                all_sources.push((source_key, *file));
            }
        }
        // Apply Rust-code dirtiness salt to nodes owning dirty Rust items.
        for (idx, node) in self.nodes.iter_mut().enumerate() {
            if !node.has_rust {
                continue;
            }
            let root = self.node_roots[idx];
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
        // Nodes are numbered in package order, then file order, then source order.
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
            for (rel, file) in &all_sources {
                h.update(rel.as_bytes());
                h.update(&[0]);
                h.update(file.text(db).as_bytes());
                h.update(&[0]);
            }
            Fingerprint(h.digest128())
        };

        let mut ambient = Vec::new();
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
        // The standard library the package reaches, as it is reached: each
        // new node's bodies can reach further.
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
                    self.add_body_edges(owner, &Route::Node(node), &mut edges)
                        .expect("every part of a body belongs to its node");
                }
            }
        }
        edges.resize_with(self.nodes.len(), KindedEdges::default);
        // Dispatch.
        for header in std::mem::take(&mut self.impl_headers) {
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
                        edges[target][EdgeKind::Dispatch as usize].insert(header.node);
                        mentioned = true;
                    }
                }
            }
            if !mentioned {
                ambient.push(header.node);
            }
        }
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
        for (node, n) in self.nodes.iter().enumerate() {
            if n.kind == NodeKind::Synthetic {
                ambient.push(node);
            }
        }
        ambient.sort_unstable();
        ambient.dedup();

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

        ImpactGraph {
            nodes: self.nodes,
            ambient,
            incomplete: self.incomplete.into_iter().collect(),
            init_order,
            sources,
        }
    }

    fn add_file(
        &mut self,
        root: SourceRoot,
        dep_label: Option<&str>,
        rel: &str,
        file: SourceFile,
        key_counts: &mut FxHashMap<String, usize>,
    ) {
        let db = self.db;
        let is_main = dep_label.is_none();
        let display_rel = match dep_label {
            Some(label) => format!("{label}/{rel}"),
            None => rel.to_string(),
        };
        if !baml_parser::typed_parse_errors(db, file).is_empty() {
            self.incomplete
                .insert(format!("`{display_rel}` has syntax errors"));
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
                if is_main {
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
            let name = text[decl.name_range].trim().to_string();
            let mut seg = segment(NodeKind::Test, name, decl.range);
            seg.is_testset = decl.is_set;
            if is_main {
                seg.site = Some(baml_compiler2_ast::test_site_key(Some(&file_key), index));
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
            if !is_main && seg.kind == NodeKind::Test {
                previous_end = previous_end.max(seg.span.end());
                ignored_test_spans.push(seg.span);
                continue;
            }
            seg.owned_start = previous_end.min(seg.span.start());
            previous_end = seg.span.end();
            let line = lines.line(seg.span.start().into()) as usize;
            let node = self.push_node(
                root,
                dep_label,
                rel,
                &namespace,
                &seg,
                &tokens,
                (text, line),
                key_counts,
            );
            self.nodes[node].file = Some(file);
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
                is_testset: false,
            };
            let node = self.push_node(
                root,
                dep_label,
                rel,
                &namespace,
                &seg,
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
        let root = self.node_roots[node];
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
    fn push_node(
        &mut self,
        root: SourceRoot,
        dep_label: Option<&str>,
        rel: &str,
        namespace: &[Name],
        seg: &Segment,
        tokens: &baml_syntax::token::Tokens,
        (text, line): (&str, usize),
        key_counts: &mut FxHashMap<String, usize>,
    ) -> usize {
        let base_key = match dep_label {
            Some(label) => format!("dep::{label}::{rel}::{}:{}", seg.kind.tag(), seg.name),
            None => format!("{rel}::{}:{}", seg.kind.tag(), seg.name),
        };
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
            if let Some(label) = dep_label {
                h.update(label.as_bytes());
                h.update(&[0]);
            }
            h.update(rel.as_bytes());
            h.update(&u32::from(seg.span.start()).to_le_bytes());
            h.update(&line.to_le_bytes());
            h.update(text[owned].as_bytes());
            Fingerprint(h.digest128())
        };
        let display_rel = match dep_label {
            Some(label) => format!("{label}/{rel}"),
            None => rel.to_string(),
        };
        let display = match seg.kind {
            NodeKind::Test => format!("{display_rel}: test {}", seg.name),
            kind => format!("{display_rel}: {} {}", kind.tag(), seg.name),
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
            ordinal: 0,
            site: seg.site.clone(),
            is_testset: seg.is_testset,
            span: seg.span,
            stdlib: false,
            file: None,
            kinds: Vec::new(),
            has_rust: false,
            rust_items: BTreeSet::new(),
            unannotated_rust: BTreeSet::new(),
        });
        self.node_roots.push(root);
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
            NodeKind::Impl | NodeKind::Test | NodeKind::Synthetic => {}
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

    /// The edges and flags `owner`'s inference gives the nodes `route` sends
    /// its expressions and patterns to. `Err` with the span of an expression
    /// or pattern no node owns.
    fn add_body_edges(
        &mut self,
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
                self.add_type(ty, &mut edges[node][TYPE], flags.entry(node).or_default());
            }
        }
        for (&pat, ty) in &inference.type_of_pat {
            if let Some(node) = sink(route.pat(pat)) {
                self.add_type(ty, &mut edges[node][TYPE], flags.entry(node).or_default());
            }
        }
        for (&expr, resolution) in &inference.member_resolutions {
            if let Some(node) = sink(route.expr(expr)) {
                let kind = use_kind(&expr);
                self.add_resolution(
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
                    self.add_type(&segment.ty, &mut edges[node][TYPE], node_flags);
                    if let Some(resolution) = &segment.resolution {
                        self.add_resolution(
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
                            Target::Let(binding),
                            &mut edges[node][EdgeKind::Global as usize],
                        );
                    }
                    DeclRef::External(binding) => {
                        self.mark_external_interface(binding.head(db).root());
                    }
                }
            }
        }
        // What each call does, attributed to the code it sits in.
        for (&expr, effects) in baml_compiler2_hir_ty::effects::body_call_effects(db, owner) {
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
        stray.map_or(Ok(()), Err)
    }

    fn add_resolution(
        &mut self,
        resolution: &MemberResolution<'db>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
        unannotated: &mut BTreeSet<String>,
    ) {
        let db = self.db;
        match resolution {
            MemberResolution::Field { class, .. } => match class {
                DeclRef::Source(class) => self.add_target(Target::Class(*class), edges),
                DeclRef::External(class) => self.mark_external_interface(class.head(db).root()),
            },
            MemberResolution::Variant { enum_loc, .. } => match enum_loc {
                DeclRef::Source(item) => self.add_target(Target::Enum(*item), edges),
                DeclRef::External(item) => self.mark_external_interface(item.head(db).root()),
            },
            MemberResolution::Free { func } => self.add_function(*func, edges, flags, unannotated),
            MemberResolution::Method { callee, .. } => {
                match callee {
                    MethodCallee::Inherent(func) => {
                        self.add_function(*func, edges, flags, unannotated);
                    }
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
                            DeclRef::External(block) => {
                                self.mark_external_interface(block.package(db));
                            }
                        }
                        self.add_function(*func, edges, flags, unannotated);
                        for ty in frame_type_args {
                            self.add_type(ty, edges, flags);
                        }
                    }
                }
                if let Some(callable) = callee.callable(db) {
                    self.add_function(callable, edges, flags, unannotated);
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
            DeclRef::External(item) => self.mark_external_interface(item.head(self.db).root()),
        }
    }

    fn add_function(
        &mut self,
        func: FunctionRef<'db>,
        edges: &mut FxHashSet<usize>,
        flags: &mut Flags,
        unannotated: &mut BTreeSet<String>,
    ) {
        let db = self.db;
        match func {
            // Package, dependency, and standard-library functions are nodes.
            DeclRef::Source(function) => {
                self.add_target(Target::Function(function), edges);
                if is_user_rust_function(db, function)
                    && function_data(db, function).effects.is_none()
                {
                    unannotated.insert(self.rust_display_path(function));
                }
            }
            // A dependency served from its interface: not analyzed.
            DeclRef::External(function) => self.mark_external_interface(function.package(db)),
        }
        if is_current_package(db, func) {
            flags.current_package = true;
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

    fn add_target(&mut self, target: Target<'db>, edges: &mut FxHashSet<usize>) {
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
            self.incomplete
                .insert(format!("a declaration in `{}` has no node", file.path(db)));
        } else if root.kind(db) == SourceRootKind::Stdlib {
            if let Some(node) = self.stdlib_node(target) {
                edges.insert(node);
            }
        } else {
            self.check_external_root(root);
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
        self.nodes.push(Node {
            key: format!("$stdlib::{}#{node}", kind.tag()),
            kind,
            display: String::new(),
            text: Fingerprint(0),
            positional: Fingerprint(0),
            edges: Vec::new(),
            flags: Flags::default(),
            effects: NodeEffects::default(),
            implements: BTreeSet::new(),
            mutable_global: false,
            ordinal: 0,
            site: None,
            is_testset: false,
            span: TextRange::default(),
            stdlib: true,
            file: None,
            kinds: Vec::new(),
            has_rust: false,
            rust_items: BTreeSet::new(),
            unannotated_rust: BTreeSet::new(),
        });
        self.node_roots.push(self.package);
        self.bodies.push(Vec::new());
        self.paths.push(Vec::new());
        self.namespaces.push(Vec::new());
        node
    }

    /// The node of a standard-library class or enum, which reaches the
    /// methods of every standard-library `implements` block for it: a
    /// virtual call on a value of the type can land in any of them.
    fn stdlib_type_node(&mut self, name: &DeclName) -> usize {
        if let Some(&node) = self.stdlib_types.get(name) {
            return node;
        }
        let node = self.push_stdlib_node(NodeKind::Class);
        self.stdlib_types.insert(name.clone(), node);
        for function in self.stdlib_type_impls(name) {
            let mut targets = FxHashSet::default();
            self.add_target(Target::Function(function), &mut targets);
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
    fn mark_external_interface(&mut self, root: SourceRoot) {
        if root.kind(self.db) != SourceRootKind::Stdlib {
            self.incomplete.insert(USES_OTHER_PACKAGES.to_owned());
        }
    }

    /// A reference out of the analyzed packages: the standard library is part
    /// of the toolchain; anything else not in `analyzed_roots` is a dependency
    /// the snapshot does not cover.
    fn check_external_root(&mut self, root: SourceRoot) {
        if self.analyzed_roots.contains(&root) {
            return;
        }
        if root.kind(self.db) != SourceRootKind::Stdlib {
            self.incomplete.insert(USES_OTHER_PACKAGES.to_owned());
        }
    }

    fn add_type(&mut self, ty: &Ty<DeclName>, edges: &mut FxHashSet<usize>, flags: &mut Flags) {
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
            self.check_external_root(root);
        }
        // A standard-library value's implementations are not nodes; a virtual
        // call on it can land in one, so their effects count where the type
        // is named.
        for name in stdlib {
            if name.root().kind(self.db) == SourceRootKind::Stdlib {
                edges.insert(self.stdlib_type_node(&name));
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

/// Independent facts about what a function does that are not effects.
#[derive(Clone, Copy, Default)]
struct Flags {
    /// Calls `reflect.Package.current()`.
    current_package: bool,
    /// Handles error-context values, which carry source positions.
    position_sensitive: bool,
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

/// The pseudo-global standing for state outside the engine that tests share
/// within one run: files, subprocesses, sockets, and the named locks of
/// `baml.sync`. A root that touches any of it shares it with every other.
pub const EXTERNAL_STATE: &str = "$external-state";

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
        is_testset: false,
    }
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
    // Start at the token containing `range.start()` and stop past
    // `range.end()`, so a file's declarations do not each scan every token.
    let first = match tokens.token_at_offset(range.start()) {
        baml_syntax::token::TokenAtOffset::Single(idx)
        | baml_syntax::token::TokenAtOffset::Between { left: idx, .. } => idx.index(),
        baml_syntax::token::TokenAtOffset::None => tokens.len(),
    };
    for idx in tokens.iter().skip(first) {
        let r = tokens.range(idx);
        if r.start() >= range.end() {
            break;
        }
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
