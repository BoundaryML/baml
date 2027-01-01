//! Span-bearing per-file scope view for IDE features, diagnostic tainting, and
//! test dumps.
//!
//! Compiler passes (`baml_compiler2_hir_ty` inference/lowering and
//! `baml_compiler2_mir`) MUST NOT use this module — they read the span-free
//! per-body firewall query [`crate::body_scope_tree::body_scope_tree`] instead
//! so Salsa early cutoff holds across whitespace and sibling-function edits.

use baml_base::{Name, SourceFile};
use baml_compiler2_ast::ExprId;
use text_size::TextSize;

use crate::{
    body::BodyOwnerId,
    item_data::ScopeOwner,
    scope::{FileScopeId, Scope, ScopeId, ScopeKind},
    semantic_index::{
        BindingId, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex, LocalBinding,
        PathResolution, ScopeBindings,
    },
};

/// Read-only, span-bearing view over a file's scope tree.
#[derive(Clone, Copy)]
pub struct FileScopeMap<'a, 'db>(&'a FileSemanticIndex<'db>);

/// Obtain the span-bearing scope map for `file`.
///
/// Re-runs on every edit to `file` (backed by the `no_eq` semantic index), so
/// spans returned through this view are never stale.
pub fn file_scope_map<'db>(db: &'db dyn crate::Db, file: SourceFile) -> FileScopeMap<'db, 'db> {
    FileScopeMap(crate::file_semantic_index(db, file))
}

impl<'a, 'db> FileScopeMap<'a, 'db> {
    pub fn scope_at_offset(&self, offset: TextSize, name: Option<&Name>) -> FileScopeId {
        self.0.scope_at_offset(offset, name)
    }

    pub fn scopes(&self) -> &'a [Scope<'db>] {
        &self.0.scopes
    }

    pub fn scope(&self, id: FileScopeId) -> &'a Scope<'db> {
        &self.0.scopes[id.index() as usize]
    }

    pub fn scope_ids(&self) -> &'a [ScopeId<'db>] {
        &self.0.scope_ids
    }

    pub fn scope_id(&self, id: FileScopeId) -> ScopeId<'db> {
        self.0.scope_ids[id.index() as usize]
    }

    pub fn scope_bindings(&self, id: FileScopeId) -> Option<&'a ScopeBindings> {
        self.0.scope_bindings.get(id.index() as usize)
    }

    pub fn all_scope_bindings(&self) -> &'a [ScopeBindings] {
        &self.0.scope_bindings
    }

    pub fn ancestor_scopes(&self, scope_id: FileScopeId) -> Vec<FileScopeId> {
        self.0.ancestor_scopes(scope_id)
    }

    pub fn visible_binding_at(
        &self,
        scope_id: FileScopeId,
        at_offset: TextSize,
        name: &Name,
    ) -> Option<BindingId> {
        self.0.visible_binding_at(scope_id, at_offset, name)
    }

    pub fn local_binding(&self, binding_id: BindingId) -> Option<&'a LocalBinding> {
        self.0.local_binding(binding_id)
    }

    pub fn binding_name(&self, binding_id: BindingId) -> Option<&'a Name> {
        self.0.binding_name(binding_id)
    }

    pub fn expression_scope(&self, key: ExprMetadataKey) -> Option<FileScopeId> {
        self.0.expression_scope(key)
    }

    pub fn expr_scopes(&self) -> &'a [(ExprMetadataKey, FileScopeId)] {
        &self.0.expr_scopes
    }

    pub fn lambda_scope(&self, key: ExprMetadataKey) -> Option<FileScopeId> {
        self.0.lambda_scope(key)
    }

    pub fn lambda_opener(&self, scope: FileScopeId) -> Option<ExprMetadataKey> {
        self.0
            .lambda_scopes
            .iter()
            .find_map(|&(key, opened)| (opened == scope).then_some(key))
    }

    /// The `Expr::Lambda` expression ID in the enclosing owner's `Body` arena
    /// that opened `scope`, or `None` if `scope` is not a non-template lambda
    /// living in the owner's main body arena (e.g. a lambda inside a parameter
    /// default lives in the defaults arena instead).
    pub fn lambda_body_expr(&self, scope: FileScopeId) -> Option<ExprId> {
        let info = self.scope(scope);
        if info.kind != ScopeKind::Lambda || info.is_template_body {
            return None;
        }
        let direct = self.lambda_opener(scope)?;
        let mut outer = direct.scope;
        while let ExprMetadataScope::Body(enclosing) = outer {
            if let Some(parent_opener) = self.lambda_opener(enclosing) {
                outer = parent_opener.scope;
            } else {
                return Some(direct.expr);
            }
        }
        None
    }

    pub fn path_resolution(&self, key: ExprMetadataKey) -> Option<PathResolution> {
        self.0.path_resolution(key)
    }

    /// Nearest enclosing `Function` or `Let` body owner for `scope_id`.
    pub fn body_owner_for_scope(&self, scope_id: FileScopeId) -> Option<BodyOwnerId<'db>> {
        let owner_scope = self.ancestor_scopes(scope_id).into_iter().find(|scope| {
            matches!(
                self.scope(*scope).kind,
                ScopeKind::Function | ScopeKind::Let
            )
        })?;
        match self.scope(owner_scope).owner? {
            ScopeOwner::Function(function) => Some(BodyOwnerId::Function(function)),
            ScopeOwner::Let(let_binding) => Some(BodyOwnerId::Let(let_binding)),
            _ => None,
        }
    }
}
