//! Check-time detection of io and suspension reachable from `$init` (E0163,
//! E0182).
//!
//! # What `$init` is
//!
//! Every **top-level binding with an initializer** is evaluated once, eagerly,
//! by the synthesized `$init` chainer that `baml_compiler2_emit` appends to the
//! program tail. The analysis checks each global initializer by its [`LetLoc`].
//!
//! `$init` runs when the engine is *created*, before any host request, on a
//! path that cannot suspend: the VM has no scheduler turn to yield into yet.
//!
//! So an io sysop reached from a top-level initializer does not fail with a
//! BAML error the user can catch — it kills engine construction with an
//! opaque `InitFailed("$init yielded unexpectedly: SysOp BamlEnvGet")`. A
//! `spawn` (there is no scheduler to launch onto) or an `await` (nothing to
//! wait on) fails the same way. Those are check-time-detectable mistakes,
//! and this module is the check.
//!
//! # The analysis
//!
//! A body is **tainted** when its evaluated path performs an init-unsafe
//! effect directly — calls an io sysop (a IO `rust function` builtin,
//! [`BuiltinKind::Io`]), launches a task (`baml.spawn.__spawn`, which `spawn
//! { … }` lowers to), or suspends (`await`, `baml.future.__await_any`) — or
//! calls a function that is itself tainted. Two memoized layers:
//!
//! 1. [`body_evaluated_calls`] — per body owner, the callees resolved on the
//!    body's *evaluated* path. Salsa-tracked, so the expensive half (reading
//!    inference's `member_resolutions`) is paid once per body no matter how
//!    many declarations reach it.
//! 2. [`let_init_io_diagnostics`] — per top-level binding, a depth-first walk
//!    over that memoized graph with its own visited set. Doing the traversal
//!    *outside* salsa is deliberate: recursion in user code would otherwise
//!    be a query cycle, and the visited set makes it a non-event.
//!
//! # Closures
//!
//! "Evaluated path" excludes lambda bodies
//! ([`ExprBody::reachable_excluding_lambdas`]), with one exception: a lambda
//! in *callee* position (`((…) -> { … })()`) is immediately invoked, so its
//! body is walked. A lambda merely *stored* — passed to a constructor, put in
//! a field, returned — contributes nothing, because nothing runs it during
//! `$init`. This is load-bearing, not a shortcut: a stored thunk that reads
//! the environment when the runner later calls it is exactly the pattern this
//! feature wants people to use.
//!
//! A `spawn { … }` body IS walked, unlike a lambda: the two look alike but a
//! spawn is not a stored thunk — it is a launch, and `$init` has no scheduler
//! turn to launch onto, so io inside one is just as fatal as io written
//! inline.
//!
//! A callback handed to a function that calls it (BEP-91's callback effect
//! variable, [`crate::effects::callback_arguments`]) runs at that call, so
//! its body joins the evaluated path too: `each(xs, (x) -> env.HOME)` and
//! `xs.map(read_config)` in an initializer are reported.
//!
//! The analysis is otherwise a deliberate UNDER-approximation. It never
//! guesses: indirect calls through locals and virtual calls whose implementation
//! cannot be determined are skipped. When the concrete receiver is available at
//! the call site, a virtual call can contribute callback arguments too.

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

/// One resolved call on a body's evaluated path: the callee expression it was
/// written at (for span anchoring) and the function it resolved to.
pub type EvaluatedCall<'db> = (ExprId, FunctionLoc<'db>);

/// A body's evaluated path: the calls it makes, and the `await`s it performs
/// itself. Wrapper so the tracked query can return by reference under salsa's
/// retention rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluatedCalls<'db> {
    pub calls: Vec<EvaluatedCall<'db>>,
    /// `await` expressions on the evaluated path, in arena order.
    pub awaits: Vec<ExprId>,
}

impl EvaluatedCalls<'_> {
    const EMPTY: Self = EvaluatedCalls {
        calls: Vec::new(),
        awaits: Vec::new(),
    };
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for EvaluatedCalls<'_> {}

/// The callees a body invokes on its evaluated path, in arena order.
///
/// Resolution comes from inference's `member_resolutions` (keyed on the CALLEE
/// expression) and, for value-rooted paths, the last rung of the
/// `path_resolutions` ladder — the same tables MIR lowers calls from, so an
/// edge here is a call the VM will really make.
///
/// A plain dispatcher over the per-loc tracked queries, mirroring
/// [`crate::infer::infer_body`]: `BodyOwnerId` is an ordinary enum, not a
/// salsa struct, so it cannot key a tracked function itself.
pub fn body_evaluated_calls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db EvaluatedCalls<'db> {
    static EMPTY: EvaluatedCalls<'static> = EvaluatedCalls::EMPTY;
    match owner {
        BodyOwnerId::Function(function) => function_evaluated_calls(db, function),
        BodyOwnerId::Let(let_binding) => let_evaluated_calls(db, let_binding),
        // Parameter defaults and tag arguments are not evaluated at `$init`.
        BodyOwnerId::ParameterDefaults(_)
        | BodyOwnerId::ClassTags(_)
        | BodyOwnerId::EnumTags(_) => &EMPTY,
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
            // A builtin has no BAML body: its io-ness is a property of the
            // declaration, read by `io_sysop_of` — not an edge.
            FunctionBody::Builtin(_) | FunctionBody::Missing => return EvaluatedCalls::EMPTY,
        },
        OwnerBody::Let(let_body) => match let_body.as_ref() {
            LetBody::Expr(body) => body,
            LetBody::Missing => return EvaluatedCalls::EMPTY,
        },
        // Parameter defaults and tag arguments are not evaluated at `$init`.
        OwnerBody::ParameterDefaults(_) | OwnerBody::ClassTags(_) | OwnerBody::EnumTags(_) => {
            return EvaluatedCalls::EMPTY;
        }
    };
    let Some(root) = body.root_expr else {
        return EvaluatedCalls::EMPTY;
    };

    let inference = crate::infer::infer_body(db, owner);
    let local_callables = local_callable_initializers(db, owner, body, root);
    let resolve_local = |expr| {
        let mut expr = crate::effects::peel(body, expr);
        // Resolved let initializers can only refer to earlier declarations.
        while let Some(&initializer) = local_callables.get(&expr) {
            expr = crate::effects::peel(body, initializer);
        }
        expr
    };

    // Callee expressions on the evaluated path. Walking from the root with
    // lambdas excluded is the "what actually runs" filter; immediately-invoked
    // lambdas are re-seeded below.
    let mut callee_exprs: Vec<ExprId> = Vec::new();
    let mut awaits: Vec<ExprId> = Vec::new();
    let mut seen_lambda_bodies: HashSet<ExprId> = HashSet::new();
    let mut roots = vec![root];
    while let Some(root) = roots.pop() {
        for node in body.reachable_excluding_lambdas(root) {
            let BodyNode::Expr(id) = node else { continue };
            // A `spawn { … }` body is a launch, not a stored thunk, so it runs
            // during `$init` too (module docs, "Closures"). The sugar lowers it
            // to a lambda marked `LambdaKind::Spawn` and hands it to
            // `Plan.new`, so the lambda-excluding walk stops at it — re-seed it
            // here, the same way an IIFE is re-seeded below. Without this, io
            // inside a spawn in a top-level initializer passes the check and
            // dies at runtime as an opaque `InitFailed`, which is the failure
            // this module exists to replace. A plan built by hand is an
            // ordinary stored closure and gets the ordinary treatment: nothing
            // runs until it is launched.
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
            // An IIFE runs now, so its body joins the evaluated path.
            if let Expr::Lambda(lambda) = &body.exprs[callee]
                && let Some(lambda_body) = lambda.body
                && seen_lambda_bodies.insert(lambda_body)
            {
                roots.push(lambda_body);
            }
            // So does a callback the callee calls (BEP-91: its effect variable
            // is instantiated at this call): a lambda's body, or a function
            // named as the argument, walked like a callee.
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
    // Arena order is deterministic and (for a single body) close enough to
    // source order that the reported hop is the first one written.
    out.sort_by_key(|(expr, _)| *expr);
    out.dedup();
    awaits.sort();
    awaits.dedup();
    EvaluatedCalls { calls: out, awaits }
}

/// Same-body callable values with a single, statically identified initializer.
/// Reassigned bindings are left unresolved, including those written in a closure.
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
    // Follow this arena's lambda expressions, rather than all descendant
    // scopes, which also include lambdas defined in separate default arenas.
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

/// The statically-known callee behind a member resolution, when there is one.
///
/// A virtual interface call resolves to a slot, not a body — no edge (see the
/// under-approximation note in the module docs). Fields and enum variants are
/// not calls at all.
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
        // A callee of a package served from its interface: no body to walk,
        // so the analysis skips it — the same deliberate under-approximation
        // as virtual dispatch (module docs).
        DeclRef::External(_) => None,
    }
}

/// Whether `func` is `baml.future.__await_any`.
fn is_stdlib_await_any<'db>(db: &'db dyn baml_compiler2_hir::Db, func: FunctionLoc<'db>) -> bool {
    func.file(db).source_root(db).kind(db) == baml_base::SourceRootKind::Stdlib
        && baml_compiler2_hir::file_package::file_package(db, func.file(db)).namespace_path
            == [Name::new("future")]
        && baml_compiler2_hir::item_data::function_data(db, func)
            .name
            .as_str()
            == "__await_any"
}

/// The fully-qualified name of `func` when calling it yields a sysop (its
/// effects carry [`EffectTag::RustIo`](baml_compiler2_ast::EffectTag::RustIo)),
/// else `None`. `baml.sync._wait` never runs in `$init`, so it does not carry
/// `RustIo` ([`crate::effects::builtin_effect_tags`]).
fn io_sysop_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    func: FunctionLoc<'db>,
) -> Option<Name> {
    crate::effects::builtin_effect_tags(db, func)
        .is_some_and(|tags| tags.has(baml_compiler2_ast::EffectTag::RustIo))
        .then(|| qualified_name(db, viewer, func))
}

/// `func`'s dotted name as source at `viewer`'s root namespace writes it
/// (`baml.env.get`, `root.util.read`), or the display name of a package the
/// viewer has no edge to ([`crate::render::Viewpoint::path`]).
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

/// An effect `$init` cannot perform.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InitEffect {
    /// An io sysop, by its fully-qualified name (`baml.env.get`).
    Io(Name),
    /// Launching a task (`spawn { … }`, `baml.spawn.__spawn`).
    Spawn,
    /// Suspending on a future (`await`, `baml.future.__await_any`).
    Await,
}

/// The effect `func` performs by being called, when it is an effectful
/// builtin; `None` for an ordinary function (whose body the walk descends
/// into instead).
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

/// Whether calling `func` transitively performs an init-unsafe effect, and
/// which one. Io wins over suspension when one call reaches both — a helper
/// that spawns a task to read the environment is reported for the read, the
/// more specific cause — and otherwise the first effect in source order.
///
/// Depth-first over the memoized [`body_evaluated_calls`] graph, on an
/// explicit stack rather than the call stack — the graph's depth is the
/// user's, not ours. `visited` carries across the whole walk (including
/// sibling hops): a body already proven clean cannot become tainted, and a
/// body already on the path is a cycle, which adds nothing either way.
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
        // Reversed so the first-written callee is explored first — the search
        // order, and so the reported effect, follows source order.
        for (_, callee) in evaluated.calls.iter().rev() {
            stack.push(*callee);
        }
    }
    suspension
}

/// E0163 / E0182 for one top-level declaration: its initializer reaches io,
/// `spawn`, or `await`, none of which `$init` can run.
///
/// Returns at most one diagnostic — the first offending hop in the
/// initializer — because every later one has the same cause and the same fix.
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

    // Every offending site in the initializer, as (anchor, effect, via):
    // direct `await`s, then each call hop. The first in source order wins.
    // One visited set for the whole declaration: a helper shared by two hops
    // is walked once, and the FIRST hop that reaches an effect is reported.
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
            // A direct call needs no "via": the hop IS the effect.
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
