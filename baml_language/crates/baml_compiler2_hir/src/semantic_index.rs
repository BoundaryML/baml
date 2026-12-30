//! Per-file semantic index — the central data structure of `compiler2_hir`.
//!
//! Built by `SemanticIndexBuilder`, stored as a Salsa tracked query result
//! with `no_eq` (always re-runs on file change). Projection queries extract
//! individual fields with `Arc` equality for Salsa early-cutoff.

use std::{collections::HashSet, ops::Range, sync::Arc};

use baml_base::Name;
use baml_compiler2_ast::{ExprId, LoweringDiagnostic, PatId, StmtId};
use text_size::{TextRange, TextSize};

use crate::{
    contributions::FileSymbolContributions,
    diagnostic::Hir2Diagnostic,
    item_tree::ItemTree,
    package::PathHead,
    scope::{FileScopeId, Scope, ScopeId, ScopeKind},
};

// Expression identity and path resolution

/// Namespace for arena-local expression IDs.
///
/// A function or lambda body and its parameter-default expressions use
/// separate `ExprBody` arenas, and every nested lambda starts another pair of
/// arenas. Pairing the arena owner with `ExprId` makes expression identity
/// unique within a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ExprMetadataScope {
    Body(FileScopeId),
    ParameterDefault(FileScopeId),
    TagArg(FileScopeId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExprMetadataKey {
    pub scope: ExprMetadataScope,
    pub expr: ExprId,
}

impl ExprMetadataKey {
    pub fn new(scope: ExprMetadataScope, expr: ExprId) -> Self {
        Self { scope, expr }
    }
}

/// HIR's reading of a value path's first segment, recorded for every
/// `Path` expression while the lexical scope stack is active.
///
/// A binding wins over everything (`#4543`: a local named `reflect` shadows
/// the package). Otherwise the head is a package or a plain name
/// ([`PathHead`]); which ITEM a plain name or a package path reaches is the
/// checker's to complete — looking a package's items up here would cycle
/// `file_semantic_index` through `package_items`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathResolution {
    /// A binding or parameter in scope; every later segment is a member of
    /// its value.
    Local(BindingId),
    /// Not a binding: an item path starting at `head`.
    Item(PathHead),
}

// ── DefinitionSite ───────────────────────────────────────────────────────────

/// Where a local variable was defined (for go-to-definition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefinitionSite {
    /// Defined in a let statement.
    Statement(StmtId),
    /// Defined as a function parameter (with its index).
    Parameter(usize),
    /// Defined by a pattern binding (match arm, if-let, etc.).
    PatternBinding(PatId),
    /// The error (and optional stack-trace) binding of a `catch (e) { … }`
    /// clause. Like a function parameter — a value bound by the clause and
    /// scoped to its body — so it is highlighted as a parameter.
    CatchBinding(PatId),
}

// ── BindingId ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingKind {
    /// A local binding row in `scope_bindings[scope].bindings`.
    Local(u32),
    /// A parameter index in `scope_bindings[scope].params`.
    Parameter(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingId {
    pub scope: FileScopeId,
    pub kind: BindingKind,
}

impl BindingId {
    pub fn local(scope: FileScopeId, binding_index: usize) -> Self {
        Self {
            scope,
            kind: BindingKind::Local(
                u32::try_from(binding_index).expect("local binding index overflow"),
            ),
        }
    }

    pub fn parameter(scope: FileScopeId, param_idx: usize) -> Self {
        Self {
            scope,
            kind: BindingKind::Parameter(param_idx),
        }
    }
}

// ── ScopeBindings ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBinding {
    pub name: Name,
    pub site: DefinitionSite,
    /// The ROOT pattern the binding was registered under (the whole
    /// destructure for `let Pack { value }`). MIR's binding lookups key on
    /// this.
    pub pattern: PatId,
    /// The `Pattern::Bind` node that introduces THIS name - equal to
    /// `pattern` for a bare `let x`, the inner bind for destructures. The
    /// per-name identity type inference keys binding types on. For an
    /// or-pattern, the first alternative's bind is representative.
    pub bind_pattern: PatId,
    pub name_range: TextRange,
    pub visible_from: TextSize,
}

/// Per-scope local bindings — what names are introduced in this scope.
///
/// Lightweight version of Ty's `PlaceTable` + `UseDefMap`. BAML's simpler
/// scoping (no reassignment, no conditional definitions) means a flat list
/// suffices — no flow-sensitive bitsets needed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeBindings {
    /// Let-bindings in this scope, in source order.
    pub bindings: Vec<LocalBinding>,
    /// Parameters (for Function/Lambda scopes).
    pub params: Vec<(Name, usize)>, // (name, param_index)
    /// Variables captured from ancestor scopes (for Lambda scopes only).
    /// Each entry is `(name, definition_site)` to uniquely identify the
    /// captured declaration, even in the presence of shadowing.
    /// In order of first reference.
    pub captures: Vec<(Name, BindingId)>,
    /// Bindings in this scope that are captured by a descendant lambda.
    /// Used by MIR lowering to decide which locals need cell wrapping.
    pub captured_bindings: HashSet<BindingId>,
}

fn ancestors(scopes: &[Scope], scope: FileScopeId) -> impl Iterator<Item = FileScopeId> {
    std::iter::successors(Some(scope), |id| scopes[id.index() as usize].parent)
}

/// Every local name in scope at `at_offset`, innermost first: the first entry
/// spelled `x` is what `x` means there.
///
/// The single source for lexical visibility, used while building and after.
/// A class scope's own names are visible only from directly inside it, not
/// from its methods, and a parameter is hidden by a local of the same scope.
pub(crate) fn visible_bindings<'a>(
    scopes: &'a [Scope],
    scope_bindings: &'a [ScopeBindings],
    scope_id: FileScopeId,
    at_offset: TextSize,
) -> impl Iterator<Item = (&'a Name, BindingId)> {
    ancestors(scopes, scope_id)
        .filter(move |&id| id == scope_id || scopes[id.index() as usize].kind != ScopeKind::Class)
        .flat_map(move |id| {
            let scope = &scope_bindings[id.index() as usize];
            let locals = scope.bindings.iter().enumerate().rev();
            let locals = locals
                .filter(move |(_, binding)| binding.visible_from <= at_offset)
                .map(move |(idx, binding)| (&binding.name, BindingId::local(id, idx)));
            let params = scope.params.iter();
            locals.chain(params.map(move |(name, idx)| (name, BindingId::parameter(id, *idx))))
        })
}

/// The value recorded for `key` in a table sorted by key.
fn lookup<T: Copy>(table: &[(ExprMetadataKey, T)], key: ExprMetadataKey) -> Option<T> {
    let at = table.binary_search_by_key(&key, |(candidate, _)| *candidate);
    at.ok().map(|at| table[at].1)
}

// ── SemanticIndexExtra ───────────────────────────────────────────────────────

/// Rare/optional data for `FileSemanticIndex`. Heap-allocated only when
/// at least one field is non-empty. Avoids bloating the common case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticIndexExtra {
    pub diagnostics: Vec<Hir2Diagnostic>,
    pub lowering_diagnostics: Vec<LoweringDiagnostic>,
}

// ── FileSemanticIndex ────────────────────────────────────────────────────────

/// Per-file semantic index.
///
/// Built by `SemanticIndexBuilder`, stored as a Salsa tracked query result
/// with `no_eq` (always re-runs on file change). Projection queries extract
/// individual fields with `Arc` equality for Salsa early-cutoff.
pub struct FileSemanticIndex<'db> {
    /// Scope tree — arena of `Scope` nodes indexed by `FileScopeId`.
    pub scopes: Vec<Scope<'db>>,

    /// Expression to owning lexical scope mapping.
    ///
    /// Every `ExprId` in the file's `ExprBody` arenas is mapped to the
    /// `FileScopeId` of its innermost containing scope. Built during the
    /// `SemanticIndexBuilder` walk.
    ///
    /// Sorted by arena-safe expression key for binary search.
    pub expr_scopes: Vec<(ExprMetadataKey, FileScopeId)>,

    /// Per-scope local bindings, indexed by `FileScopeId`.
    /// Parallel to `scopes` — `scope_bindings[i]` holds bindings for `scopes[i]`.
    pub scope_bindings: Vec<ScopeBindings>,

    /// Pre-interned `ScopeId<'db>` for each `FileScopeId`.
    /// Avoids repeated Salsa interning at query time.
    pub scope_ids: Vec<ScopeId<'db>>,

    /// The file's items, and the scope each one opened. Everything outside
    /// this crate uses the [`crate::item_data`] firewall queries instead.
    pub(crate) item_tree: ItemTree<'db>,

    /// Names this file contributes to its package namespace.
    pub symbol_contributions: Arc<FileSymbolContributions<'db>>,

    /// Diagnostics and other rare data. Heap-allocated only when non-empty,
    /// following Ty's `Option<Box<Extra>>` pattern.
    pub extra: Option<Box<SemanticIndexExtra>>,

    /// Root resolution for every value `Path` expression, sorted by its
    /// arena-safe expression key for binary-search lookup.
    pub path_resolutions: Vec<(ExprMetadataKey, PathResolution)>,

    /// Lambda expression -> the `Lambda` scope it opened, sorted by the
    /// arena-safe expression key - the SPAN-FREE join (the
    /// `lambda_scope_for*` span matches tie consumers to source maps;
    /// type inference must not depend on spans).
    pub lambda_scopes: Vec<(ExprMetadataKey, FileScopeId)>,
}

// ── Salsa retention safety ────────────────────────────────────────────────

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for FileSemanticIndex<'_> {}

impl FileSemanticIndex<'_> {
    /// Find the `Lambda` scope whose range exactly matches `span`.
    pub fn lambda_scope_for(&self, span: TextRange) -> Option<FileScopeId> {
        self.lambda_scope_for_within(FileScopeId::ROOT, span)
    }

    /// Find a `Lambda` scope with `span` among the descendants of `owner_scope`.
    pub fn lambda_scope_for_within(
        &self,
        owner_scope: FileScopeId,
        span: TextRange,
    ) -> Option<FileScopeId> {
        let descendants = &self.scopes.get(owner_scope.index() as usize)?.descendants;
        (descendants.start.index()..descendants.end.index())
            .map(FileScopeId::new)
            .find(|id| {
                let scope = &self.scopes[id.index() as usize];
                scope.kind == ScopeKind::Lambda && scope.range == span
            })
    }

    /// Find the innermost scope containing `offset`, its end included.
    ///
    /// When `name` is `Some` and a scope of that name contains `offset`, only
    /// that scope and its descendants are considered. This disambiguates
    /// functions that both cover the offset.
    pub fn scope_at_offset(&self, offset: TextSize, name: Option<&Name>) -> FileScopeId {
        // Scopes are in DFS pre-order, so the innermost match is the last one.
        let innermost = |ids: Range<u32>, name: Option<&Name>| {
            ids.rev().map(FileScopeId::new).find(|id| {
                let scope = &self.scopes[id.index() as usize];
                scope.range.contains_inclusive(offset)
                    && (name.is_none() || scope.name.as_ref() == name)
            })
        };
        #[allow(clippy::cast_possible_truncation)]
        let all = 0..self.scopes.len() as u32;
        let within = match name.and_then(|name| innermost(all.clone(), Some(name))) {
            Some(named) => {
                named.index()..self.scopes[named.index() as usize].descendants.end.index()
            }
            None => all,
        };
        innermost(within, None).unwrap_or(FileScopeId::ROOT)
    }

    /// Look up which lexical scope owns an expression.
    pub fn expression_scope(&self, key: ExprMetadataKey) -> Option<FileScopeId> {
        lookup(&self.expr_scopes, key)
    }

    /// The `Lambda` scope a lambda expression opened (span-free).
    pub fn lambda_scope(&self, key: ExprMetadataKey) -> Option<FileScopeId> {
        lookup(&self.lambda_scopes, key)
    }

    pub fn path_resolution(&self, key: ExprMetadataKey) -> Option<PathResolution> {
        lookup(&self.path_resolutions, key)
    }

    /// `scope_id` and its ancestors, up to the root.
    pub fn ancestor_scopes(&self, scope_id: FileScopeId) -> Vec<FileScopeId> {
        ancestors(&self.scopes, scope_id).collect()
    }

    /// Every local name in scope at `at_offset`, innermost first.
    pub(crate) fn visible_bindings(
        &self,
        scope_id: FileScopeId,
        at_offset: TextSize,
    ) -> impl Iterator<Item = (&Name, BindingId)> {
        visible_bindings(&self.scopes, &self.scope_bindings, scope_id, at_offset)
    }

    pub fn visible_binding_at(
        &self,
        scope_id: FileScopeId,
        at_offset: TextSize,
        name: &Name,
    ) -> Option<BindingId> {
        self.visible_bindings(scope_id, at_offset)
            .find_map(|(visible, binding)| (visible == name).then_some(binding))
    }

    pub fn local_binding(&self, binding_id: BindingId) -> Option<&LocalBinding> {
        let BindingKind::Local(idx) = binding_id.kind else {
            return None;
        };
        let scope = self.scope_bindings.get(binding_id.scope.index() as usize)?;
        scope.bindings.get(idx as usize)
    }

    /// Where `binding_id` was defined.
    pub(crate) fn definition_site(&self, binding_id: BindingId) -> Option<DefinitionSite> {
        match binding_id.kind {
            BindingKind::Local(_) => self.local_binding(binding_id).map(|local| local.site),
            BindingKind::Parameter(idx) => Some(DefinitionSite::Parameter(idx)),
        }
    }

    pub fn diagnostics(&self) -> &[Hir2Diagnostic] {
        self.extra.as_ref().map_or(&[], |extra| &extra.diagnostics)
    }
}
