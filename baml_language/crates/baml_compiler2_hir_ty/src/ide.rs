//! IDE-facing lookups over the per-owner inference tables: map a scope to
//! the body OWNER whose inference covers it, and hand back that owner's
//! `InferenceResult`. Lambdas type inline in their owner's run, so a lambda
//! scope resolves to the enclosing Function/Let owner and its table is a
//! superset of what the scope alone would hold.

use baml_compiler2_ast::{AstSourceMap, Expr, ExprBody, ExprId};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    item_data::{ScopeOwner, scope_owner},
    scope::{ScopeId, ScopeKind},
};

use crate::infer::InferenceResult;

/// The body + source map of the scope that owns a scope's expressions, with
/// the scope-local root: a lambda's body expression, or the whole body's root
/// for a function / `let`. Walking `expr_body` flatly instead would visit the
/// entire enclosing function.
pub struct ScopeBody<'db> {
    /// The OWNER whose inference tables cover this scope.
    pub owner: BodyOwnerId<'db>,
    /// The expression this scope is rooted at.
    pub root: Option<ExprId>,
    pub expr_body: ExprBody,
    pub source_map: &'db AstSourceMap,
}

/// The body owner whose inference covers `scope_id`'s expressions: the
/// nearest enclosing Function/Let scope's recorded item owner.
pub fn owner_for_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'db>,
) -> Option<BodyOwnerId<'db>> {
    let index = baml_compiler2_hir::file_semantic_index(db, scope_id.file(db));
    let owner_scope = index
        .ancestor_scopes(scope_id.file_scope_id(db))
        .into_iter()
        .find(|scope| {
            matches!(
                index.scopes[scope.index() as usize].kind,
                ScopeKind::Function | ScopeKind::Let
            )
        })?;
    match scope_owner(db, index.scope_ids[owner_scope.index() as usize])? {
        ScopeOwner::Function(function) => Some(BodyOwnerId::Function(function)),
        ScopeOwner::Let(let_binding) => Some(BodyOwnerId::Let(let_binding)),
        _ => None,
    }
}

/// The inference covering `scope_id`, keyed off its owner.
pub fn infer_for_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'db>,
) -> Option<&'db InferenceResult<'db>> {
    owner_for_scope(db, scope_id).map(|owner| crate::infer::infer_body(db, owner))
}

/// Resolve `scope_id` to its owning body, with the scope-local root (a
/// lambda scope roots at that lambda's body expression). `None` for
/// non-body scopes and bodiless owners.
pub fn scope_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'db>,
) -> Option<ScopeBody<'db>> {
    let owner = owner_for_scope(db, scope_id)?;
    let expr_body = baml_compiler2_hir::body::body(db, owner)
        .expr_body()?
        .clone();
    let source_map = baml_compiler2_hir::body::body_source_map(db, owner)?;
    let index = baml_compiler2_hir::file_semantic_index(db, scope_id.file(db));
    let scope = &index.scopes[scope_id.file_scope_id(db).index() as usize];
    let root = if scope.kind == ScopeKind::Lambda && !scope.is_template_body {
        // Found by span, not by the index's recorded expression id: a lambda
        // in a parameter default lives in the defaults arena, where that id
        // would name an unrelated expression of this one.
        expr_body
            .exprs
            .iter()
            .find_map(|(expr_id, expr)| match expr {
                Expr::Lambda(lambda) if source_map.expr_span(expr_id) == scope.range => {
                    Some(lambda.body)
                }
                _ => None,
            })
            .flatten()
    } else {
        expr_body.root_expr
    };
    Some(ScopeBody {
        owner,
        root,
        expr_body,
        source_map,
    })
}

/// Every member name `receiver` exposes, enumerated in `owner`'s param env.
///
/// The env is the point: a rigid type variable has members only because its
/// owner declared a bound (`T extends Compare`), so enumeration has to ask in
/// the same [`Facts`](crate::facts::Facts) inference asked in. Keeping that
/// pairing here means no consumer assembles a param env by hand — they pass
/// the owner whose body they are completing inside.
///
/// The names come back in the resolution ladder's own precedence; see
/// [`member_candidates`](crate::method_resolution::member_candidates).
pub fn members_for_receiver<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    receiver: &baml_type::Ty,
) -> Vec<crate::method_resolution::MemberCandidate<'db>> {
    let facts = crate::facts::Facts::with_bounds(
        db,
        owner.file(db).source_root(db),
        crate::infer::owner_declared_bounds(db, owner),
    );
    // Total: a plain receiver has no inference variables to begin with, so
    // the proof is constructed, never checked.
    let receiver = baml_type::interned::ClosedTy::from_plain(receiver);
    let viewer = baml_compiler2_hir::file_package::file_package(db, owner.file(db)).root;
    crate::method_resolution::member_candidates(db, viewer, &facts, &receiver)
}

/// The members a TYPE qualifier reaches: `int.parse`, `Range.new`,
/// `baml.ops.Compare.cmp`.
///
/// Takes `viewer` so BEP-104 `default implements` visibility matches the
/// calling package's direct dependency graph.
pub fn members_for_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    definition: baml_compiler2_hir::contributions::Definition<'db>,
) -> Vec<crate::method_resolution::MemberCandidate<'db>> {
    crate::method_resolution::type_member_candidates(db, viewer, definition)
}
