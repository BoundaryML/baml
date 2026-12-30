//! Check declaration hooks using the ordinary call checker in the target's
//! generic environment. This pass never inserts an executable hook call.

use baml_base::Name;
use baml_compiler2_ast::{CallArg, Expr, ExprBody};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody},
    contributions::Definition,
    item_data::{self, MethodOwner},
    loc::{DeclRef, FunctionLoc},
    package::PathHead,
};
use baml_type::interned::{InferTy, Ty};
use rustc_hash::FxHashMap;

use super::{InferenceContext, ParamBinding, owner_declared_bounds};
use crate::{
    diagnostics::{
        DiagnosticLocation, DiagnosticSeverity, RelatedLocation, RelatedNote, TirDiagnostic,
        TirTypeError,
    },
    extern_loc::FunctionRef,
    lower::{function_generic_frame, function_signature, lower_ctx_for_file},
    render::{Spell, Viewpoint},
};

/// Checked invocation plan shared by diagnostics and executable lowering.
#[derive(Debug, Clone, PartialEq)]
pub struct TraceHookPlan<'db> {
    pub function: FunctionRef<'db>,
    pub type_args: Vec<baml_type::Ty>,
    pub arguments: Vec<HookArgument>,
    pub return_ty: baml_type::Ty,
}

/// Parameter slots in the ordinary checked hook call, in declaration order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookArgument {
    /// Resolved target parameter slot, including a method's receiver.
    Target(usize),
    /// Detached call-local tracing settings.
    Settings,
    /// An omitted optional slot; its default executes in the hook's frame.
    Default,
}

pub fn declaration_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<TirDiagnostic<'db>> {
    checked_declaration(db, function).err().unwrap_or_default()
}

pub fn declaration_plan<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<TraceHookPlan<'db>> {
    checked_declaration(db, function).ok().flatten()
}

/// The name messages give the target: qualified by its namespace and owner.
fn target_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    viewpoint: &Viewpoint<'_>,
) -> String {
    let mut path =
        baml_compiler2_hir::file_package::file_package(db, function.file(db)).namespace_path;
    match item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => path.push(item_data::class_data(db, class).name.clone()),
        Some(MethodOwner::Interface(interface)) => {
            path.push(item_data::interface_data(db, interface).name.clone());
        }
        Some(MethodOwner::Impl(_)) => {
            if let Some(owner) = crate::lower::owner_self_ty(db, function) {
                path = vec![Name::new(owner.spell(viewpoint))];
            }
        }
        None => {}
    }
    path.push(item_data::function_data(db, function).name.clone());
    path.iter().map(Name::as_str).collect::<Vec<_>>().join(".")
}

/// The plan of `function`'s hook (`Ok(None)` without one), or everything
/// wrong with it.
fn checked_declaration<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Result<Option<TraceHookPlan<'db>>, Vec<TirDiagnostic<'db>>> {
    let Some(path) = item_data::function_trace_hook(db, function) else {
        return Ok(None);
    };
    let span = item_data::function_trace_hook_span(db, function).expect("hook source span");
    let hook_name = path.iter().map(Name::as_str).collect::<Vec<_>>().join(".");
    let viewpoint = Viewpoint::for_file(db, function.file(db));
    let target_name = target_display_name(db, function, &viewpoint);
    let invalid = |reason: &str| {
        let message =
            format!("Invalid trace hook `{hook_name}` for function `{target_name}`.\n{reason}");
        TirDiagnostic::error(
            DiagnosticLocation::Span(span),
            TirTypeError::InvalidTraceHook { message },
        )
    };
    let target_body = baml_compiler2_hir::body::function_body(db, function);
    let FunctionBody::Expr(target_body) = target_body.as_ref() else {
        return Err(vec![invalid(
            "The target has no BAML body.\n\
             help: Attach the hook to a function with a BAML body.",
        )]);
    };
    let owner = BodyOwnerId::Function(function);
    let params = &function_signature(db, function).params;
    let lower = lower_ctx_for_file(db, function.file(db))
        .with_frame(function_generic_frame(db, function))
        .with_bounds(owner_declared_bounds(db, owner))
        .with_self_ty(crate::lower::owner_self_ty(db, function));
    // The compiler names `trace.Options` and `trace.Settings` by identity —
    // the `trace` package's own declarations under a `PathHead::Lang` head,
    // which nothing the target's scope calls `trace` shadows. Without the
    // package installed there is nothing to check the hook against.
    let Some(trace) =
        baml_compiler2_hir::package::lang_roots(db).get(baml_base::LangPackage::Trace)
    else {
        return Err(vec![invalid(
            "The `trace` package is not available, so the hook cannot be checked.",
        )]);
    };
    let trace_type = |name: &str| {
        crate::lower::reject_holes(&lower.lower_type_path(
            PathHead::Lang(trace),
            &[Name::new("trace"), Name::new(name)],
        ))
    };
    let expected = Ty::from_plain(&baml_type::Ty::Union(
        vec![trace_type("Options"), baml_type::Ty::Null].into(),
    ));
    let settings = Ty::from_plain(&trace_type("Settings"));
    let mut context = InferenceContext::new(
        db,
        owner,
        lower,
        vec![],
        None,
        super::ThrowsClause::Closed(Ty::never()),
    );

    // Reserve source IDs; these expressions must not accidentally acquire a
    // body-local resolution. Hook lookup is in the declaration's namespace.
    let mut body = ExprBody::default();
    for _ in 0..target_body.exprs.len() {
        body.exprs.alloc(Expr::Missing);
    }
    let callee = body
        .exprs
        .alloc(Expr::Path(baml_base::Path::new(path.clone())));
    let call = body.exprs.alloc(Expr::Call {
        callee,
        type_args: vec![],
        args: vec![],
    });
    body.root_expr = Some(call);
    context.body_root = Some(call);
    let (hook_ty, bound) = context.infer_callee(&body, call, callee);
    let hook = context
        .result
        .callee_resolution(callee)
        .and_then(|resolution| resolution.callable(db));
    let source_hook = match hook {
        Some(DeclRef::Source(hook)) => Some(hook),
        _ => None,
    };
    let declared_here = || {
        source_hook.map(|hook| {
            RelatedNote::new(
                RelatedLocation::Item(Definition::Function(hook)),
                "hook declared here",
            )
        })
    };
    // The runtime calls the hook with the target's inputs alone, so nothing
    // would supply a receiver.
    if bound {
        let mut diagnostic = invalid(
            "The hook is a method of a value, but a hook is called without a `self`.\n\
             help: Attach a function, or a method declared without `self`.",
        );
        diagnostic.related.extend(declared_here());
        return Err(vec![diagnostic]);
    }
    let hook_params = match hook_ty.kind() {
        InferTy::Function { params, .. } => Some(params),
        _ => None,
    };
    let required = hook_params.map(|params| {
        params
            .iter()
            .filter(|param| param.mode == baml_type::FunctionParamMode::Required)
            .count()
    });
    if let Some(required) = required
        && required != 0
        && required != params.len() + 1
    {
        let expected_params = params
            .iter()
            .map(|param| format!("{}: {}", param.name, param.ty.spell(&viewpoint)))
            .chain(["settings: trace.Settings".to_string()])
            .collect::<Vec<_>>()
            .join(", ");
        let mut diagnostic = invalid(&format!(
            "The hook has {required} required parameter(s), but this target needs {}.\n\
             Expected hook signature: \
             ({expected_params}) -> trace.Options? throws never\n\
             help: Accept the target's arguments in declaration order, followed by settings, or \
             use a hook callable without arguments.",
            params.len() + 1,
        ));
        diagnostic.related.extend(declared_here());
        return Err(vec![diagnostic]);
    }

    // Like tagged-template parameters, these are typed compiler inputs without
    // source bindings. Their names cannot collide with any authored identifier.
    let mut inputs = FxHashMap::default();
    let mut args = Vec::new();
    // The ordinary call checker below handles omitted defaults, so a hook
    // that requires nothing takes nothing.
    if required != Some(0) {
        let targets = params.iter().enumerate().map(|(index, param)| {
            let name = Name::new(format!("$trace_hook_arg_{index}"));
            (name, Ty::from_plain(&param.ty))
        });
        for (name, ty) in targets.chain([(Name::new("$trace_hook_settings"), settings)]) {
            inputs.insert(name.clone(), ty);
            args.push(CallArg::positional(
                body.exprs.alloc(Expr::Path(baml_base::Path::bare(name))),
            ));
        }
    }
    let arg_index = |expr| args.iter().position(|arg| arg.expr == expr);
    context.enter_frame(super::frames::FrameKind::Template { params: inputs });
    let result = context.check_call_args(&body, call, callee, &hook_ty, false, &args);
    // Defaults have a separate inference owner and are not part of the
    // callable's body throws type. This synthetic call omits every optional
    // argument, so their effects must also satisfy the hook's `throws never`.
    let default_effect = source_hook.map(|hook| {
        let defaults = super::infer_body(db, BodyOwnerId::ParameterDefaults(hook));
        let type_args = context
            .result
            .call_plans
            .get(&call)
            .map_or(&[][..], |plan| plan.type_args.as_slice());
        let throws = crate::lower::substitute_params(&Ty::from_plain(&defaults.throws), type_args);
        context.record_throw(call, &throws);
        // Preserve this instantiated effect through writeback so diagnostics
        // can distinguish a throwing default from the hook body's effects.
        let effect = body.exprs.alloc(Expr::Missing);
        context.result.type_of_expr.insert(effect, throws);
        effect
    });
    let result = context.check_inferred(call, result, &expected);
    context.result.type_of_expr.insert(call, result);
    let result = context.finish(Some(&body));
    let default_only_throws = matches!(
        result.type_of_expr.get(&callee),
        Some(baml_type::Ty::Function { throws, .. }) if **throws == baml_type::Ty::Never
    ) && default_effect
        .and_then(|expr| result.type_of_expr.get(&expr))
        .is_some_and(|ty| *ty != baml_type::Ty::Never);

    // An input the hook does not accept, with the declarations that disagree.
    let input_mismatch = |index: usize, expected: &baml_type::Ty, got: &baml_type::Ty| {
        let expected = expected.spell(&viewpoint);
        let hook_param = hook_params
            .and_then(|params| params.get(index)?.name.as_ref())
            .map_or_else(|| format!("#{}", index + 1), ToString::to_string);
        let mut related = Vec::new();
        if let Some(hook) = source_hook {
            related.push(RelatedNote::new(
                RelatedLocation::Param(hook, index),
                format!("hook parameter `{hook_param}` expects `{expected}`"),
            ));
        }
        let Some(target) = params.get(index) else {
            let reason = format!(
                "The runtime supplies `trace.Settings` as the final argument, but hook parameter \
                 `{hook_param}` expects `{expected}`.\n\
                 help: Make the final required hook parameter accept `trace.Settings`."
            );
            return (reason, related);
        };
        let name = &target.name;
        let got = got.spell(&viewpoint);
        related.push(RelatedNote::new(
            RelatedLocation::Param(function, index),
            format!("target parameter `{name}` has type `{got}`"),
        ));
        let reason = format!(
            "Target parameter `{name}` has type `{got}`, but hook parameter `{hook_param}` \
             expects `{expected}`.\n\
             help: Change hook parameter `{hook_param}` to accept `{got}` or a compatible \
             broader type."
        );
        (reason, related)
    };
    let diagnostics: Vec<_> = result
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == DiagnosticSeverity::Error)
        .map(|diagnostic| {
            let input = match diagnostic.primary {
                DiagnosticLocation::Expr(expr) => arg_index(expr),
                _ => None,
            };
            let reason = match &diagnostic.error {
                TirTypeError::TypeMismatch { expected, got } => {
                    if let Some(index) = input {
                        let (reason, related) = input_mismatch(index, expected, got);
                        return TirDiagnostic {
                            related,
                            ..invalid(&reason)
                        };
                    }
                    format!(
                        "The hook returns `{}`, but must return `trace.Options` or `null`.\n\
                         help: Return tracing options (for example `trace.span(inputs = true)`) \
                         or `null` to keep the current settings.",
                        got.spell(&viewpoint)
                    )
                }
                TirTypeError::ThrowsContractViolation { extra, .. } => {
                    let (source, inside) = if default_only_throws {
                        (
                            "hook's omitted default expressions",
                            "the default expressions",
                        )
                    } else {
                        ("hook", "the hook or its default expressions")
                    };
                    format!(
                        "The {source} may throw `{}`, but trace hooks require `throws never`.\n\
                         help: Handle these errors inside {inside}.",
                        extra.spell(&viewpoint)
                    )
                }
                TirTypeError::UnresolvedName { .. } => format!(
                    "Cannot resolve `{hook_name}` in the target's declaration scope.\n\
                     help: Define the hook or use its qualified function name in \
                     `/// baml:$trace=...`."
                ),
                TirTypeError::NotCallable { ty } => format!(
                    "`{hook_name}` has type `{}` and is not callable.\n\
                     help: Reference a function returning `trace.Options?` with `throws never`.",
                    ty.spell(&viewpoint)
                ),
                other => other.render(&viewpoint),
            };
            TirDiagnostic {
                related: declared_here().into_iter().collect(),
                ..invalid(&reason)
            }
        })
        .collect();
    if !diagnostics.is_empty() {
        return Err(diagnostics);
    }
    let (Some(function), Some(plan)) = (hook, result.call_plans.get(&call)) else {
        return Ok(None);
    };
    let arguments = plan
        .bindings
        .iter()
        .map(|binding| match binding {
            ParamBinding::OmittedDefault { .. } => HookArgument::Default,
            ParamBinding::Provided { arg, .. } => {
                let index = arg_index(*arg).expect("checked hook argument");
                if index < params.len() {
                    HookArgument::Target(index)
                } else {
                    HookArgument::Settings
                }
            }
        })
        .collect();
    Ok(Some(TraceHookPlan {
        function,
        type_args: plan.type_args.clone(),
        arguments,
        return_ty: result.type_of_expr[&call].clone(),
    }))
}
