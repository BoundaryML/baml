//! Per-body span-free scope tree firewall.
//!
//! `file_semantic_index` is `no_eq`: it re-runs on every edit to the file, and
//! its `FileScopeId`s are file-wide DFS indices that shift whenever an earlier
//! item gains or loses a block, match arm, or lambda.
//!
//! [`body_scope_tree`] extracts a single [`BodyOwnerId`]'s scope subtree,
//! re-indexing its scopes to body-relative [`BodyScopeId`]s starting at
//! [`BodyScopeId::ROOT`] (`0`) and stripping every `TextRange` / `TextSize`.
//! Because the result implements `PartialEq + Eq` with zero spans and zero
//! file-wide indices, Salsa cuts off whenever an edit is cosmetic (whitespace /
//! comments) or touches only a sibling item in the same file.

use std::ops::Range;

use baml_base::Name;
use baml_compiler2_ast::{ExprId, PatId};

use crate::{
    body::BodyOwnerId,
    item_data::ScopeOwner,
    package::PathHead,
    scope::{FileScopeId, ScopeKind},
    semantic_index::{
        BindingId, BindingKind, DefinitionSite, ExprMetadataKey, ExprMetadataScope,
        FileSemanticIndex, PathResolution,
    },
};

/// Dense sequential index into a single body owner's scope tree.
/// `BodyScopeId::ROOT` (`BodyScopeId(0)`) is always the owner's own scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyScopeId(u32);

impl BodyScopeId {
    pub const ROOT: BodyScopeId = BodyScopeId(0);

    pub fn new(index: u32) -> Self {
        Self(index)
    }

    pub fn index(self) -> u32 {
        self.0
    }

    #[must_use]
    pub fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyBindingId {
    pub scope: BodyScopeId,
    pub kind: BindingKind,
}

impl BodyBindingId {
    pub fn local(scope: BodyScopeId, binding_index: usize) -> Self {
        Self {
            scope,
            kind: BindingKind::Local(
                u32::try_from(binding_index).expect("local binding index overflow"),
            ),
        }
    }

    pub fn parameter(scope: BodyScopeId, param_idx: usize) -> Self {
        Self {
            scope,
            kind: BindingKind::Parameter(param_idx),
        }
    }
}

/// Body-local analog of [`ExprMetadataScope`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BodyExprScope {
    Body(BodyScopeId),
    ParameterDefault(BodyScopeId),
    TagArg(BodyScopeId),
}

/// Body-local analog of [`ExprMetadataKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BodyExprKey {
    pub scope: BodyExprScope,
    pub expr: ExprId,
}

impl BodyExprKey {
    pub fn new(scope: BodyExprScope, expr: ExprId) -> Self {
        Self { scope, expr }
    }
}

/// Body-local analog of [`PathResolution`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyPathResolution {
    Local(BodyBindingId),
    Item(PathHead),
}

/// Span-free local binding metadata within a single body owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyLocalBinding {
    pub name: Name,
    pub site: DefinitionSite,
    /// The ROOT pattern the binding was registered under (the whole
    /// destructure for `let Pack { value }`).
    pub pattern: PatId,
    /// The `Pattern::Bind` node that introduces THIS name.
    pub bind_pattern: PatId,
    /// Which expression arena (`Body`, `ParameterDefault`, or `TagArg`) owns
    /// `pattern`, `bind_pattern`, and `site`.
    pub arena: BodyExprScope,
}

/// Span-free scope node within a single body owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyScope {
    /// Parent scope within this body. `None` only for [`BodyScopeId::ROOT`].
    pub parent: Option<BodyScopeId>,
    pub kind: ScopeKind,
    /// Contiguous range of proper descendant scopes (DFS pre-order).
    pub descendants: Range<BodyScopeId>,
    /// True for a tagged template's synthetic `Lambda` scope.
    pub is_template_body: bool,
}

/// Span-free per-scope bindings and lambda captures within a single body owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyScopeBindings {
    pub bindings: Vec<BodyLocalBinding>,
    /// Parameter names in order (for `Function` / `Lambda` scopes).
    pub params: Vec<Name>,
    /// Variables captured from ancestor scopes (for `Lambda` scopes only),
    /// in order of first reference.
    pub captures: Vec<(Name, BodyBindingId)>,
    /// Sorted list of bindings declared in this scope that are captured by a
    /// nested lambda.
    pub captured_bindings: Vec<BodyBindingId>,
}

/// Span-free, body-relative scope tree for one [`BodyOwnerId`].
///
/// Compared by `PartialEq` in Salsa so cosmetic edits and edits to sibling
/// items in the same file cut off cleanly before type inference or MIR
/// lowering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyScopeTree {
    scopes: Vec<BodyScope>,
    scope_bindings: Vec<BodyScopeBindings>,
    /// Sorted by [`BodyExprKey`] for binary-search lookup.
    expr_scopes: Vec<(BodyExprKey, BodyScopeId)>,
    /// Sorted by [`BodyExprKey`] for binary-search lookup.
    path_resolutions: Vec<(BodyExprKey, BodyPathResolution)>,
    /// Sorted by [`BodyExprKey`] for binary-search lookup.
    lambda_scopes: Vec<(BodyExprKey, BodyScopeId)>,
}

fn lookup<T: Copy>(table: &[(BodyExprKey, T)], key: BodyExprKey) -> Option<T> {
    let at = table.binary_search_by_key(&key, |(candidate, _)| *candidate);
    at.ok().map(|at| table[at].1)
}

impl BodyScopeTree {
    /// The owner's root scope (`BodyScopeId::ROOT`), or `None` when the owner
    /// opens no scope (e.g. a required interface method or untagged function's
    /// `FunctionTags`).
    pub fn root(&self) -> Option<BodyScopeId> {
        (!self.scopes.is_empty()).then_some(BodyScopeId::ROOT)
    }

    pub fn scopes(&self) -> &[BodyScope] {
        &self.scopes
    }

    pub fn scope(&self, id: BodyScopeId) -> &BodyScope {
        &self.scopes[id.index() as usize]
    }

    pub fn scope_bindings(&self, id: BodyScopeId) -> Option<&BodyScopeBindings> {
        self.scope_bindings.get(id.index() as usize)
    }

    pub fn expression_scope(&self, key: BodyExprKey) -> Option<BodyScopeId> {
        lookup(&self.expr_scopes, key)
    }

    pub fn lambda_scope(&self, key: BodyExprKey) -> Option<BodyScopeId> {
        lookup(&self.lambda_scopes, key)
    }

    pub fn path_resolution(&self, key: BodyExprKey) -> Option<BodyPathResolution> {
        lookup(&self.path_resolutions, key)
    }

    /// `scope_id` and its ancestors up to [`BodyScopeId::ROOT`].
    pub fn ancestor_scopes(&self, scope_id: BodyScopeId) -> impl Iterator<Item = BodyScopeId> + '_ {
        std::iter::successors(Some(scope_id), |id| self.scopes[id.index() as usize].parent)
    }

    /// Whether `scope` is `ancestor` or a descendant of `ancestor`.
    pub fn is_ancestor_or_self(&self, ancestor: BodyScopeId, scope: BodyScopeId) -> bool {
        let range = &self.scopes[ancestor.index() as usize].descendants;
        scope == ancestor || (range.start <= scope && scope < range.end)
    }

    pub fn local_binding(&self, binding: BodyBindingId) -> Option<&BodyLocalBinding> {
        let BindingKind::Local(idx) = binding.kind else {
            return None;
        };
        let scope = self.scope_bindings.get(binding.scope.index() as usize)?;
        scope.bindings.get(idx as usize)
    }

    pub fn binding_name(&self, binding: BodyBindingId) -> Option<&Name> {
        match binding.kind {
            BindingKind::Local(_) => self.local_binding(binding).map(|local| &local.name),
            BindingKind::Parameter(idx) => {
                let scope = self.scope_bindings.get(binding.scope.index() as usize)?;
                scope.params.get(idx)
            }
        }
    }

    pub fn is_captured(&self, binding: BodyBindingId) -> bool {
        self.scope_bindings
            .get(binding.scope.index() as usize)
            .is_some_and(|scope| scope.captured_bindings.binary_search(&binding).is_ok())
    }

    pub fn captures(&self, scope: BodyScopeId) -> &[(Name, BodyBindingId)] {
        self.scope_bindings
            .get(scope.index() as usize)
            .map_or(&[], |sb| sb.captures.as_slice())
    }

    /// Find the local binding introduced by `bind_pattern` in `arena`.
    pub fn binding_for_pattern(
        &self,
        arena: BodyExprScope,
        bind_pattern: PatId,
    ) -> Option<BodyBindingId> {
        for (scope_idx, bindings) in self.scope_bindings.iter().enumerate() {
            let scope = BodyScopeId::new(u32::try_from(scope_idx).expect("scope id overflow"));
            if let Some(binding_idx) = bindings
                .bindings
                .iter()
                .position(|b| b.arena == arena && b.bind_pattern == bind_pattern)
            {
                return Some(BodyBindingId::local(scope, binding_idx));
            }
        }
        None
    }

    /// Find the local binding introduced by `(pattern, site, name)` in `arena`
    /// within `current_scope` or its descendants.
    ///
    /// Keys purely on AST identity + arena (no byte-range scan).
    pub fn binding_for_pattern_site_name(
        &self,
        current_scope: BodyScopeId,
        arena: BodyExprScope,
        pattern: PatId,
        site: DefinitionSite,
        name: &Name,
    ) -> Option<BodyBindingId> {
        let end = self.scopes[current_scope.index() as usize]
            .descendants
            .end
            .index();
        for scope_idx in current_scope.index()..end {
            let scope_id = BodyScopeId::new(scope_idx);
            let bindings = &self.scope_bindings[scope_idx as usize];
            for (binding_idx, binding) in bindings.bindings.iter().enumerate() {
                if binding.arena == arena
                    && binding.site == site
                    && binding.pattern == pattern
                    && binding.name == *name
                {
                    return Some(BodyBindingId::local(scope_id, binding_idx));
                }
            }
        }
        None
    }
}

/// Span-free, body-relative scope tree for `owner`.
///
/// `Function` and `ParameterDefaults` share the function's own scope subtree
/// so parameter captures and default-expression scopes stay in one consistent
/// `BodyScopeId` space.
pub fn body_scope_tree<'db>(db: &'db dyn crate::Db, owner: BodyOwnerId<'db>) -> &'db BodyScopeTree {
    let canonical = match owner {
        BodyOwnerId::ParameterDefaults(func) => BodyOwnerId::Function(func),
        other => other,
    };
    owner_scope_tree(db, canonical, ())
}

/// The unit argument makes salsa intern the key: a tracked function of one
/// argument needs a salsa struct, which `BodyOwnerId` is not.
#[salsa::tracked(returns(ref))]
fn owner_scope_tree<'db>(
    db: &'db dyn crate::Db,
    owner: BodyOwnerId<'db>,
    _unit: (),
) -> BodyScopeTree {
    let index = crate::file_semantic_index(db, owner.file(db));
    let item = owner.item();
    let root_fsi = match item {
        ScopeOwner::FunctionTags(_) => {
            let Some(pos) = index
                .scopes
                .iter()
                .position(|scope| scope.owner == Some(item))
            else {
                return BodyScopeTree::default();
            };
            FileScopeId::new(u32::try_from(pos).expect("scope id overflow"))
        }
        _ => {
            let Some(scope) = item.entry(db).scope else {
                return BodyScopeTree::default();
            };
            scope
        }
    };

    extract_subtree(index, root_fsi, matches!(owner, BodyOwnerId::ClassTags(_)))
}

fn extract_subtree(
    index: &FileSemanticIndex<'_>,
    root: FileScopeId,
    exclude_child_items: bool,
) -> BodyScopeTree {
    let start = root.index();
    let raw_end = index.scopes[start as usize].descendants.end.index();

    // For `ClassTags`, `walk_tag_exprs` runs before `lower_methods`, so all
    // tag-arg scopes sit in a contiguous prefix `[start .. end)` before the
    // first method scope (which has `owner.is_some()`). Excluding methods keeps
    // `ClassTags` insulated from method body edits.
    let end = if exclude_child_items {
        let mut stop = raw_end;
        for idx in (start + 1)..raw_end {
            if index.scopes[idx as usize].owner.is_some() {
                stop = idx;
                break;
            }
        }
        debug_assert!(
            ((stop)..raw_end).all(|idx| {
                // Every remaining scope after `stop` is an owned item or inside
                // one of those owned items.
                let mut cur = Some(FileScopeId::new(idx));
                let mut inside_owned = false;
                while let Some(c) = cur {
                    if c == root {
                        break;
                    }
                    if index.scopes[c.index() as usize].owner.is_some() {
                        inside_owned = true;
                        break;
                    }
                    cur = index.scopes[c.index() as usize].parent;
                }
                inside_owned
            }),
            "ClassTags scopes must precede all child item scopes"
        );
        stop
    } else {
        raw_end
    };

    let remap_scope = |fsi: FileScopeId| -> BodyScopeId {
        let idx = fsi.index();
        debug_assert!(
            (start..end).contains(&idx),
            "scope {idx} outside subtree {start}..{end}"
        );
        BodyScopeId::new(idx - start)
    };

    let remap_expr_scope = |scope: ExprMetadataScope| -> BodyExprScope {
        match scope {
            ExprMetadataScope::Body(s) => BodyExprScope::Body(remap_scope(s)),
            ExprMetadataScope::ParameterDefault(s) => {
                BodyExprScope::ParameterDefault(remap_scope(s))
            }
            ExprMetadataScope::TagArg(s) => BodyExprScope::TagArg(remap_scope(s)),
        }
    };

    let remap_key = |key: ExprMetadataKey| -> BodyExprKey {
        BodyExprKey::new(remap_expr_scope(key.scope), key.expr)
    };

    let remap_binding = |binding: BindingId| -> BodyBindingId {
        BodyBindingId {
            scope: remap_scope(binding.scope),
            kind: binding.kind,
        }
    };

    let count = (end - start) as usize;
    let mut scopes = Vec::with_capacity(count);
    let mut scope_bindings = Vec::with_capacity(count);

    for idx in start..end {
        let src = &index.scopes[idx as usize];
        let parent = if idx == start {
            None
        } else {
            src.parent.map(remap_scope)
        };
        let desc_start = BodyScopeId::new(src.descendants.start.index().min(end) - start);
        let desc_end = BodyScopeId::new(src.descendants.end.index().min(end) - start);
        scopes.push(BodyScope {
            parent,
            kind: src.kind.clone(),
            descendants: desc_start..desc_end,
            is_template_body: src.is_template_body,
        });

        let src_bindings = &index.scope_bindings[idx as usize];
        let bindings = src_bindings
            .bindings
            .iter()
            .map(|b| BodyLocalBinding {
                name: b.name.clone(),
                site: b.site,
                pattern: b.pattern,
                bind_pattern: b.bind_pattern,
                arena: remap_expr_scope(b.arena),
            })
            .collect();
        let captures = src_bindings
            .captures
            .iter()
            .map(|(name, binding)| (name.clone(), remap_binding(*binding)))
            .collect();
        let mut captured_bindings: Vec<BodyBindingId> = src_bindings
            .captured_bindings
            .iter()
            .copied()
            .map(remap_binding)
            .collect();
        captured_bindings.sort_unstable();

        scope_bindings.push(BodyScopeBindings {
            bindings,
            params: src_bindings.params.clone(),
            captures,
            captured_bindings,
        });
    }

    let expr_scopes = slice_table(&index.expr_scopes, start, end, |key, scope| {
        (remap_key(key), remap_scope(scope))
    });
    let lambda_scopes = slice_table(&index.lambda_scopes, start, end, |key, scope| {
        (remap_key(key), remap_scope(scope))
    });
    let path_resolutions = slice_table(&index.path_resolutions, start, end, |key, res| {
        let mapped = match res {
            PathResolution::Local(binding) => BodyPathResolution::Local(remap_binding(binding)),
            PathResolution::Item(head) => BodyPathResolution::Item(head),
        };
        (remap_key(key), mapped)
    });

    BodyScopeTree {
        scopes,
        scope_bindings,
        expr_scopes,
        path_resolutions,
        lambda_scopes,
    }
}

/// Extract all entries from a sorted `ExprMetadataKey` table whose scope
/// belongs to `start..end`, in O(log(file) + body) time.
fn slice_table<T: Copy, U>(
    table: &[(ExprMetadataKey, T)],
    start: u32,
    end: u32,
    mut map: impl FnMut(ExprMetadataKey, T) -> (BodyExprKey, U),
) -> Vec<(BodyExprKey, U)> {
    let start_fsi = FileScopeId::new(start);
    let end_fsi = FileScopeId::new(end);

    let variants: [(ExprMetadataScope, ExprMetadataScope); 3] = [
        (
            ExprMetadataScope::Body(start_fsi),
            ExprMetadataScope::Body(end_fsi),
        ),
        (
            ExprMetadataScope::ParameterDefault(start_fsi),
            ExprMetadataScope::ParameterDefault(end_fsi),
        ),
        (
            ExprMetadataScope::TagArg(start_fsi),
            ExprMetadataScope::TagArg(end_fsi),
        ),
    ];

    let mut out = Vec::new();
    for (lo_scope, hi_scope) in variants {
        let lo = table.partition_point(|(key, _)| key.scope < lo_scope);
        let hi = lo + table[lo..].partition_point(|(key, _)| key.scope < hi_scope);
        out.reserve(hi - lo);
        for &(key, value) in &table[lo..hi] {
            out.push(map(key, value));
        }
    }
    debug_assert!(out.is_sorted_by_key(|(key, _)| *key));
    out
}
