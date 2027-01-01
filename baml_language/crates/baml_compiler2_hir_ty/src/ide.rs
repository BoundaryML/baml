//! IDE-facing lookups over the per-owner inference tables: map a scope to
//! the body OWNER whose inference covers it, and hand back that owner's
//! `InferenceResult`. Lambdas type inline in their owner's run, so a lambda
//! scope resolves to the enclosing Function/Let owner and its table is a
//! superset of what the scope alone would hold.

use baml_compiler2_ast::{AstSourceMap, Expr, ExprBody, ExprId};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    ide::file_scope_map,
    scope::{ScopeId, ScopeKind},
};

use crate::infer::InferenceResult;

/// The body + source map of the scope that owns a scope's expressions, with
/// the scope-local root: a lambda's body expression, or the whole body's root
/// for a function / `let`. Walking `body` flatly instead would visit the
/// entire enclosing function.
pub struct ScopeBody<'db> {
    pub owner: BodyOwnerId<'db>,
    pub root: Option<ExprId>,
    pub body: &'db ExprBody,
    pub source_map: &'db AstSourceMap,
}

pub fn owner_for_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'db>,
) -> Option<BodyOwnerId<'db>> {
    file_scope_map(db, scope_id.file(db)).body_owner_for_scope(scope_id.file_scope_id(db))
}

pub fn infer_for_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'db>,
) -> Option<&'db InferenceResult<'db>> {
    owner_for_scope(db, scope_id).map(|owner| crate::infer::infer_body(db, owner))
}

pub fn scope_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    scope_id: ScopeId<'db>,
) -> Option<ScopeBody<'db>> {
    let owner = owner_for_scope(db, scope_id)?;
    let body = baml_compiler2_hir::body::body(db, owner)?;
    let source_map = baml_compiler2_hir::body::body_source_map(db, owner)?;
    let scope_map = file_scope_map(db, scope_id.file(db));
    let fsi = scope_id.file_scope_id(db);
    let scope = scope_map.scope(fsi);
    let root = if scope.kind == ScopeKind::Lambda && !scope.is_template_body {
        scope_map
            .lambda_body_expr(fsi)
            .and_then(|expr_id| match &body.exprs[expr_id] {
                Expr::Lambda(lambda) => lambda.body,
                _ => None,
            })
    } else {
        body.root_expr
    };
    Some(ScopeBody {
        owner,
        root,
        body,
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
/// `member_candidates`.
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
