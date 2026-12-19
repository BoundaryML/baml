use std::{collections::HashSet, sync::Arc};

use baml_base::Name;
use baml_compiler2_ast::{ExprId, LoweringDiagnostic, PatId, StmtId};
use text_size::{TextRange, TextSize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ExprMetadataScope {
    Body(FileScopeId),
    ParameterDefault(FileScopeId),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathResolution {
    Local(BindingId),
    Item(PathHead),
}

use rustc_hash::FxHashMap;

use crate::{
    contributions::FileSymbolContributions,
    diagnostic::Hir2Diagnostic,
    item_tree::{ItemTree, ItemTreeSourceMap},
    package::PathHead,
    scope::{FileScopeId, ItemScopeOwner, Scope, ScopeId, ScopeKind},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefinitionSite {
    Statement(StmtId),
    Parameter(usize),
    PatternBinding(PatId),
    CatchBinding(PatId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BindingKind {
    Local(u32),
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

    pub fn local_index(self) -> Option<usize> {
        match self.kind {
            BindingKind::Local(idx) => Some(idx as usize),
            BindingKind::Parameter(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBinding {
    pub name: Name,
    pub site: DefinitionSite,
    pub pattern: PatId,
    pub bind_pattern: PatId,
    pub name_range: TextRange,
    pub visible_from: TextSize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeBindings {
    pub bindings: Vec<LocalBinding>,
    pub params: Vec<(Name, usize)>,
    pub captures: Vec<(Name, BindingId)>,
    pub captured_bindings: HashSet<BindingId>,
}

impl ScopeBindings {
    pub fn new() -> Self {
        Self {
            bindings: Vec::new(),
            params: Vec::new(),
            captures: Vec::new(),
            captured_bindings: HashSet::new(),
        }
    }
}

impl Default for ScopeBindings {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn visible_binding_at_in_scopes(
    scopes: &[Scope],
    scope_bindings: &[ScopeBindings],
    scope_id: FileScopeId,
    at_offset: TextSize,
    name: &Name,
) -> Option<BindingId> {
    let mut current = Some(scope_id);
    while let Some(ancestor_id) = current {
        let scope = &scopes[ancestor_id.index() as usize];
        if matches!(scope.kind, ScopeKind::Class) && ancestor_id != scope_id {
            current = scope.parent;
            continue;
        }

        let bindings = &scope_bindings[ancestor_id.index() as usize];
        for (binding_idx, binding) in bindings.bindings.iter().enumerate().rev() {
            if &binding.name == name && binding.visible_from <= at_offset {
                return Some(BindingId::local(ancestor_id, binding_idx));
            }
        }
        for (param_name, param_idx) in &bindings.params {
            if param_name == name {
                return Some(BindingId::parameter(ancestor_id, *param_idx));
            }
        }
        current = scope.parent;
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticIndexExtra {
    pub diagnostics: Vec<Hir2Diagnostic>,
    pub lowering_diagnostics: Vec<LoweringDiagnostic>,
}

pub struct FileSemanticIndex<'db> {
    pub scopes: Vec<Scope>,

    pub expr_scopes: Vec<(ExprMetadataKey, FileScopeId)>,

    pub scope_bindings: Vec<ScopeBindings>,

    pub scope_ids: Vec<ScopeId<'db>>,

    pub item_scopes: FxHashMap<ItemScopeOwner, FileScopeId>,

    pub item_tree: Arc<ItemTree>,

    pub item_tree_source_map: Arc<ItemTreeSourceMap>,

    pub symbol_contributions: Arc<FileSymbolContributions<'db>>,

    pub extra: Option<Box<SemanticIndexExtra>>,

    pub path_resolutions: Vec<(ExprMetadataKey, PathResolution)>,

    pub lambda_scopes: Vec<(ExprMetadataKey, FileScopeId)>,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for FileSemanticIndex<'_> {}

impl FileSemanticIndex<'_> {
    pub fn lambda_scope_for(&self, span: text_size::TextRange) -> Option<FileScopeId> {
        self.scopes
            .iter()
            .enumerate()
            .find(|(_, scope)| matches!(scope.kind, ScopeKind::Lambda) && scope.range == span)
            .map(|(i, _)| {
                #[allow(clippy::cast_possible_truncation)]
                FileScopeId::new(i as u32)
            })
    }

    pub fn lambda_scope_for_within(
        &self,
        owner_scope: FileScopeId,
        span: text_size::TextRange,
    ) -> Option<FileScopeId> {
        let descendants = self
            .scopes
            .get(owner_scope.index() as usize)?
            .descendants
            .clone();
        let start = descendants.start.index() as usize;
        let end = descendants.end.index() as usize;
        self.scopes[start..end]
            .iter()
            .enumerate()
            .find(|(_, scope)| matches!(scope.kind, ScopeKind::Lambda) && scope.range == span)
            .map(|(offset, _)| {
                #[allow(clippy::cast_possible_truncation)]
                FileScopeId::new((start + offset) as u32)
            })
    }

    pub fn scope_at_offset(&self, offset: TextSize, name: Option<&Name>) -> FileScopeId {
        if let Some(n) = name {
            let named_idx = self.scopes.iter().enumerate().rev().find_map(|(i, scope)| {
                if (scope.range.contains(offset) || scope.range.end() == offset)
                    && scope.name.as_ref() == Some(n)
                {
                    Some(i)
                } else {
                    None
                }
            });

            if let Some(idx) = named_idx {
                let named = &self.scopes[idx];
                let desc_start = named.descendants.start.index() as usize;
                let desc_end = named.descendants.end.index() as usize;

                for i in (desc_start..desc_end).rev() {
                    let scope = &self.scopes[i];
                    if scope.range.contains(offset) || scope.range.end() == offset {
                        #[allow(clippy::cast_possible_truncation)]
                        return FileScopeId::new(i as u32);
                    }
                }

                #[allow(clippy::cast_possible_truncation)]
                return FileScopeId::new(idx as u32);
            }
        }

        for (i, scope) in self.scopes.iter().enumerate().rev() {
            if scope.range.contains(offset) || scope.range.end() == offset {
                #[allow(clippy::cast_possible_truncation)]
                return FileScopeId::new(i as u32);
            }
        }
        FileScopeId::ROOT
    }

    pub fn expression_scope(&self, key: ExprMetadataKey) -> Option<FileScopeId> {
        self.expr_scopes
            .binary_search_by_key(&key, |(candidate, _)| *candidate)
            .ok()
            .map(|idx| self.expr_scopes[idx].1)
    }

    pub fn lambda_scope(&self, key: ExprMetadataKey) -> Option<FileScopeId> {
        self.lambda_scopes
            .binary_search_by_key(&key, |(candidate, _)| *candidate)
            .ok()
            .map(|idx| self.lambda_scopes[idx].1)
    }

    pub fn path_resolution(&self, key: ExprMetadataKey) -> Option<PathResolution> {
        self.path_resolutions
            .binary_search_by_key(&key, |(candidate, _)| *candidate)
            .ok()
            .map(|idx| self.path_resolutions[idx].1)
    }

    pub fn ancestor_scopes(&self, scope_id: FileScopeId) -> Vec<FileScopeId> {
        let mut ancestors = vec![scope_id];
        let mut current = scope_id;
        while let Some(parent) = self.scopes[current.index() as usize].parent {
            ancestors.push(parent);
            current = parent;
        }
        ancestors
    }

    pub fn binding_visible_at(&self, binding: &LocalBinding, at_offset: TextSize) -> bool {
        binding.visible_from <= at_offset
    }

    pub fn visible_binding_at(
        &self,
        scope_id: FileScopeId,
        at_offset: TextSize,
        name: &Name,
    ) -> Option<BindingId> {
        visible_binding_at_in_scopes(
            &self.scopes,
            &self.scope_bindings,
            scope_id,
            at_offset,
            name,
        )
    }

    pub fn local_binding(&self, binding_id: BindingId) -> Option<&LocalBinding> {
        let idx = binding_id.local_index()?;
        self.scope_bindings
            .get(binding_id.scope.index() as usize)?
            .bindings
            .get(idx)
    }

    pub fn item_scope(&self, owner: ItemScopeOwner) -> Option<FileScopeId> {
        self.item_scopes.get(&owner).copied()
    }

    pub fn scope_owner(&self, scope: FileScopeId) -> Option<ItemScopeOwner> {
        self.scopes.get(scope.index() as usize)?.owner
    }

    pub fn diagnostics(&self) -> &[Hir2Diagnostic] {
        self.extra
            .as_ref()
            .map(|e| e.diagnostics.as_slice())
            .unwrap_or(&[])
    }
}
