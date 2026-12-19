use std::collections::{HashMap, HashSet};

use baml_base::Name;
use baml_compiler2_ast::{BodyNode, BuiltinKind, Expr, ExprBody, ExprId, Pattern, Stmt};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody, LetBody, OwnerBody},
    loc::{FunctionLoc, LetLoc},
    semantic_index::{BindingKind, ExprMetadataKey, ExprMetadataScope, PathResolution},
};
use text_size::TextRange;

use crate::diagnostics::TirTypeError;

pub type EvaluatedCall<'db> = (ExprId, FunctionLoc<'db>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluatedCalls<'db> {
    pub calls: Vec<EvaluatedCall<'db>>,
    pub awaits: Vec<ExprId>,
}

impl EvaluatedCalls<'_> {
    const EMPTY: Self = EvaluatedCalls {
        calls: Vec::new(),
        awaits: Vec::new(),
    };
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for EvaluatedCalls<'_> {}

pub fn body_evaluated_calls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db EvaluatedCalls<'db> {
    static EMPTY: EvaluatedCalls<'static> = EvaluatedCalls::EMPTY;
    match owner {
        BodyOwnerId::Function(function) => function_evaluated_calls(db, function),
        BodyOwnerId::Let(let_binding) => let_evaluated_calls(db, let_binding),
        BodyOwnerId::ParameterDefaults(_) => &EMPTY,
    }
}

#[salsa::tracked(returns(ref))]
fn function_evaluated_calls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> EvaluatedCalls<'db> {
    evaluated_calls_impl(db, BodyOwnerId::Function(function))
}

#[salsa::tracked(returns(ref))]
fn let_evaluated_calls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: LetLoc<'db>,
) -> EvaluatedCalls<'db> {
    evaluated_calls_impl(db, BodyOwnerId::Let(let_binding))
}

fn evaluated_calls_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> EvaluatedCalls<'db> {
    let owner_body = baml_compiler2_hir::body::body(db, owner);
    let body: &ExprBody = match &owner_body {
        OwnerBody::Function(function) => match function.as_ref() {
            FunctionBody::Expr(body) => body,
            FunctionBody::Builtin(_) | FunctionBody::Missing => return EvaluatedCalls::EMPTY,
        },
        OwnerBody::Let(let_body) => match let_body.as_ref() {
            LetBody::Expr(body) => body,
            LetBody::Missing => return EvaluatedCalls::EMPTY,
        },
        OwnerBody::ParameterDefaults(_) => return EvaluatedCalls::EMPTY,
    };
    let Some(root) = body.root_expr else {
        return EvaluatedCalls::EMPTY;
    };

    let inference = crate::infer::infer_body(db, owner);
    let local_callables = local_callable_initializers(db, owner, body, root);
    let resolve_local = |expr| {
        let mut expr = crate::effects::peel(body, expr);
        while let Some(&initializer) = local_callables.get(&expr) {
            expr = crate::effects::peel(body, initializer);
        }
        expr
    };

    let mut callee_exprs: Vec<ExprId> = Vec::new();
    let mut awaits: Vec<ExprId> = Vec::new();
    let mut seen_lambda_bodies: HashSet<ExprId> = HashSet::new();
    let mut roots = vec![root];
    while let Some(root) = roots.pop() {
        for node in body.reachable_excluding_lambdas(root) {
            let BodyNode::Expr(id) = node else { continue };
            if let Expr::Lambda(lambda) = &body.exprs[id]
                && lambda.kind == baml_compiler2_ast::LambdaKind::Spawn
                && let Some(lambda_body) = lambda.body
                && seen_lambda_bodies.insert(lambda_body)
            {
                roots.push(lambda_body);
            }
            let (callee, args) = match &body.exprs[id] {
                Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args, .. } => {
                    (crate::effects::peel(body, *callee), args)
                }
                Expr::Await { .. } => {
                    awaits.push(id);
                    continue;
                }
                _ => continue,
            };
            callee_exprs.push(callee);
            if let Expr::Lambda(lambda) = &body.exprs[callee]
                && let Some(lambda_body) = lambda.body
                && seen_lambda_bodies.insert(lambda_body)
            {
                roots.push(lambda_body);
            }
            for callback in crate::effects::callback_arguments(
                db,
                body,
                inference,
                id,
                callee,
                args,
                resolve_local,
            ) {
                let crate::effects::Callback::Arg(arg) = callback else {
                    continue;
                };
                let arg = resolve_local(arg);
                match &body.exprs[arg] {
                    Expr::Lambda(lambda) => {
                        if let Some(lambda_body) = lambda.body
                            && seen_lambda_bodies.insert(lambda_body)
                        {
                            roots.push(lambda_body);
                        }
                    }
                    _ => callee_exprs.push(arg),
                }
            }
        }
    }

    let mut out: Vec<EvaluatedCall<'db>> = Vec::new();
    for callee in callee_exprs {
        let resolution = inference.callee_resolution(callee);
        if let Some(func) = resolution.and_then(resolved_function) {
            out.push((callee, func));
        }
    }
    out.sort_by_key(|(expr, _)| *expr);
    out.dedup();
    awaits.sort();
    awaits.dedup();
    EvaluatedCalls { calls: out, awaits }
}

fn local_callable_initializers<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    body: &ExprBody,
    root: ExprId,
) -> HashMap<ExprId, ExprId> {
    let initializers: HashMap<_, _> = body
        .stmts
        .iter()
        .filter_map(|(_, stmt)| {
            let Stmt::Let {
                pattern,
                initializer: Some(initializer),
                ..
            } = stmt
            else {
                return None;
            };
            let expr = crate::effects::peel(body, *initializer);
            (matches!(body.patterns[*pattern], Pattern::Bind { .. })
                && matches!(&body.exprs[expr], Expr::Lambda(_) | Expr::Path(_)))
            .then_some((*pattern, expr))
        })
        .collect();
    if initializers.is_empty() {
        return HashMap::new();
    }
    let Some(scope) = baml_compiler2_hir::body::body_scope(db, owner) else {
        return HashMap::new();
    };
    let index = baml_compiler2_hir::file_semantic_index(db, owner.file(db));
    let mut reads = HashMap::new();
    let mut roots = vec![(root, scope.file_scope_id(db))];
    while let Some((root, scope)) = roots.pop() {
        for node in body.reachable_excluding_lambdas(root) {
            let BodyNode::Expr(expr) = node else { continue };
            let key = ExprMetadataKey::new(ExprMetadataScope::Body(scope), expr);
            match &body.exprs[expr] {
                Expr::Path(_) => {
                    if let Some(PathResolution::Local(binding)) = index.path_resolution(key) {
                        reads.insert(expr, binding);
                    }
                }
                Expr::Lambda(lambda) => {
                    if let Some(lambda_body) = lambda.body
                        && let Some(lambda_scope) = index.lambda_scope(key)
                    {
                        roots.push((lambda_body, lambda_scope));
                    }
                }
                _ => {}
            }
        }
    }
    let reassigned: HashSet<_> = body
        .stmts
        .iter()
        .filter_map(|(_, stmt)| match stmt {
            Stmt::Assign { target, .. } | Stmt::AssignOp { target, .. } => {
                reads.get(target).copied()
            }
            _ => None,
        })
        .collect();
    reads
        .into_iter()
        .filter_map(|(expr, binding)| {
            let BindingKind::Local(ordinal) = binding.kind else {
                return None;
            };
            if reassigned.contains(&binding)
                || !matches!(&body.exprs[expr], Expr::Path(path) if path.len() == 1)
            {
                return None;
            }
            let pattern = index
                .scope_bindings
                .get(binding.scope.index() as usize)?
                .bindings
                .get(ordinal as usize)?
                .pattern;
            Some((expr, *initializers.get(&pattern)?))
        })
        .collect()
}

pub(crate) fn resolved_function<'db>(
    resolution: &crate::infer::MemberResolution<'db>,
) -> Option<FunctionLoc<'db>> {
    use baml_compiler2_hir::loc::DeclRef;

    use crate::infer::{MemberResolution, MethodCallee};
    let func = match resolution {
        MemberResolution::Free { func }
        | MemberResolution::Method {
            callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
            ..
        } => *func,
        MemberResolution::Method {
            callee: MethodCallee::Virtual { .. },
            ..
        }
        | MemberResolution::Field { .. }
        | MemberResolution::Variant { .. }
        | MemberResolution::InterfaceVirtualField { .. } => return None,
    };
    match func {
        DeclRef::Source(func) => Some(func),
        DeclRef::External(_) => None,
    }
}

fn is_stdlib_await_any<'db>(db: &'db dyn baml_compiler2_hir::Db, func: FunctionLoc<'db>) -> bool {
    func.file(db).source_root(db).kind(db) == baml_base::SourceRootKind::Stdlib
        && baml_compiler2_hir::file_package::file_package(db, func.file(db)).namespace_path
            == [Name::new("future")]
        && baml_compiler2_hir::item_data::function_data(db, func)
            .name
            .as_str()
            == "__await_any"
}

fn io_sysop_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    func: FunctionLoc<'db>,
) -> Option<Name> {
    crate::effects::builtin_effect_tags(db, func)
        .is_some_and(|tags| tags.has(baml_compiler2_ast::EffectTag::RustIo))
        .then(|| qualified_name(db, viewer, func))
}

fn qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    func: FunctionLoc<'db>,
) -> Name {
    let data = baml_compiler2_hir::item_data::function_data(db, func);
    let pkg = baml_compiler2_hir::file_package::file_package(db, func.file(db));
    let decl = baml_type::DeclName::in_root(pkg.root, pkg.namespace_path, data.name.clone());
    Name::new(crate::render::Viewpoint::user_facing(db, viewer).path(&decl))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InitEffect {
    Io(Name),
    Spawn,
    Await,
}

fn builtin_effect_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    func: FunctionLoc<'db>,
) -> Option<InitEffect> {
    match io_sysop_of(db, viewer, func) {
        Some(sysop) => Some(InitEffect::Io(sysop)),
        None => match baml_compiler2_hir::body::function_body(db, func).as_ref() {
            FunctionBody::Builtin(BuiltinKind::Spawn) => Some(InitEffect::Spawn),
            FunctionBody::Builtin(BuiltinKind::Vm) if is_stdlib_await_any(db, func) => {
                Some(InitEffect::Await)
            }
            FunctionBody::Expr(_)
                if baml_compiler2_hir::item_data::function_data(db, func).trust_me_bro
                    == Some(baml_compiler2_ast::TrustMeBroKind::Suspend)
                    && is_stdlib_await_any(db, func) =>
            {
                Some(InitEffect::Await)
            }
            _ => None,
        },
    }
}

fn effect_reached_from<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    func: FunctionLoc<'db>,
    visited: &mut HashSet<FunctionLoc<'db>>,
) -> Option<InitEffect> {
    let mut suspension = None;
    let mut stack = vec![func];
    while let Some(func) = stack.pop() {
        if !visited.insert(func) {
            continue;
        }
        match builtin_effect_of(db, viewer, func) {
            Some(io @ InitEffect::Io(_)) => return Some(io),
            Some(effect) => {
                suspension.get_or_insert(effect);
                continue;
            }
            None => {}
        }
        let evaluated = body_evaluated_calls(db, BodyOwnerId::Function(func));
        if !evaluated.awaits.is_empty() {
            suspension.get_or_insert(InitEffect::Await);
        }
        for (_, callee) in evaluated.calls.iter().rev() {
            stack.push(*callee);
        }
    }
    suspension
}

pub fn let_init_io_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_loc: LetLoc<'db>,
) -> Vec<(TextRange, TirTypeError)> {
    let evaluated = body_evaluated_calls(db, BodyOwnerId::Let(let_loc));
    let viewer = baml_compiler2_hir::file_package::file_package(db, let_loc.file(db)).root;
    if evaluated.calls.is_empty() && evaluated.awaits.is_empty() {
        return Vec::new();
    }
    let Some(source_map) = baml_compiler2_hir::body::body_source_map(db, BodyOwnerId::Let(let_loc))
    else {
        return Vec::new();
    };
    let data = baml_compiler2_hir::item_data::let_data(db, let_loc);

    let mut visited: HashSet<FunctionLoc<'db>> = HashSet::new();
    let mut sites: Vec<(ExprId, InitEffect, Option<Name>)> = evaluated
        .awaits
        .iter()
        .map(|&expr| (expr, InitEffect::Await, None))
        .collect();
    for (callee_expr, func) in &evaluated.calls {
        let direct = builtin_effect_of(db, viewer, *func);
        let effect = match &direct {
            Some(effect) => Some(effect.clone()),
            None => effect_reached_from(db, viewer, *func, &mut visited),
        };
        if let Some(effect) = effect {
            let via = direct.is_none().then(|| qualified_name(db, viewer, *func));
            sites.push((*callee_expr, effect, via));
        }
    }
    let Some((anchor, effect, via)) = sites.into_iter().min_by_key(|(expr, ..)| *expr) else {
        return Vec::new();
    };
    let declaration = data.name.clone();
    let error = match effect {
        InitEffect::Io(sysop) => TirTypeError::InitIoNotAllowed {
            declaration,
            sysop,
            via,
        },
        InitEffect::Spawn => TirTypeError::InitSuspendNotAllowed {
            declaration,
            operation: "spawn",
            via,
        },
        InitEffect::Await => TirTypeError::InitSuspendNotAllowed {
            declaration,
            operation: "await",
            via,
        },
    };
    vec![(source_map.expr_span(anchor), error)]
}
