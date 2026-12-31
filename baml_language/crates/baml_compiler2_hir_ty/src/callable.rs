//! Callables: what a function or method throws ([`callable_throws`]), and the
//! one surface that answers every question about a callable whether it is a
//! source item or a row of a package served from its interface.

use std::borrow::Cow;

use baml_base::Name;
pub use baml_bcu::{ExternalCallTarget, ExternalLinkability};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody, function_body},
    contributions::Definition,
    item_data::{MethodOwner, elaborated_function_data, function_data, method_owner},
    loc::{DeclRef, FunctionLoc},
    package::{is_served_from_interface, lang_roots, package_items},
};
use baml_type::{DeclName, FunctionParamMode, FunctionParamTy, ParamTy};

use crate::{
    extern_loc::{
        FunctionRef, extern_function_named, extern_function_row, extern_owner_generics,
        extern_signature_ty,
    },
    lower::{
        DeclaredThrows, declared_throws, function_generic_bounds, function_generic_frame,
        function_signature, signature_is_interface_contract,
    },
};

/// A function's effect: plain (ground - inference never leaks variables,
/// finalize defaults unconstrained effects to `never`). Wrapped for the
/// memoized query result (`baml_type` has no salsa dependency).
#[derive(Debug, Clone, PartialEq)]
pub struct CallableThrows(pub baml_type::Ty);

fn callable_throws_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
) -> CallableThrows {
    // The fixpoint seed: a recursive call contributes nothing until an
    // iteration proves otherwise.
    CallableThrows(baml_type::Ty::Never)
}

fn callable_throws_settle<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    cycle: &salsa::Cycle<'_>,
    last: &CallableThrows,
    throws: CallableThrows,
    _function: FunctionLoc<'db>,
) -> CallableThrows {
    CallableThrows(settle_throws(cycle, &last.0, throws.0))
}

/// What a recursive function throws after one more iteration of the
/// signature/throws/inference fixpoint. A function that wraps what its own
/// call threw (`f() catch (e) { _ => throw [e] }`) throws ever larger types,
/// which only `unknown` bounds.
pub(crate) fn settle_throws(
    cycle: &salsa::Cycle<'_>,
    last: &baml_type::Ty,
    throws: baml_type::Ty,
) -> baml_type::Ty {
    /// Short of the 200 iterations salsa allows a fixpoint.
    const MAX_ITERATIONS: u32 = 150;
    const MAX_NODES: u64 = 1 << 14;
    if matches!(last, baml_type::Ty::Unknown)
        || cycle.iteration() >= MAX_ITERATIONS
        || crate::alias::node_count(throws.as_lowering_ty()) > MAX_NODES
    {
        return baml_type::Ty::Unknown;
    }
    throws
}

/// What `function` throws: the declared clause when written, else the
/// union its body and its parameter defaults infer (a default runs in the
/// callee). Mutual recursion iterates to fixpoint from `never`.
#[salsa::tracked(
    returns(clone),
    cycle_initial = callable_throws_cycle_initial,
    cycle_fn = callable_throws_settle
)]
pub fn callable_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> CallableThrows {
    // An interface method's contract is what its signature declares, never
    // what a default body does: that body is an implementation kept alongside
    // the interface, and no implementor is bound by it. Deferring to the one
    // signature road also keeps this out of the fixpoint - `function_signature`
    // does not call back here for an interface contract (same predicate).
    if signature_is_interface_contract(db, function) {
        return CallableThrows(function_signature(db, function).throws.clone());
    }
    CallableThrows(match declared_throws(db, function) {
        DeclaredThrows::Closed(declared) => declared.clone(),
        // The body run's finalize unions any named members with the
        // inferred set.
        DeclaredThrows::Partial { .. } | DeclaredThrows::Omitted => {
            crate::infer::infer_body(db, BodyOwnerId::Function(function))
                .throws
                .clone()
        }
    })
}

/// Declaration-site resolved signature of a function or method, as the
/// tooling surface consumes it: plain types, OWN generic parameters only
/// (the effective error type is [`callable_throws`]' - total, whatever its
/// provenance).
///
/// A view over [`crate::lower::function_signature`] (the one signature
/// road), so `Self`, projections, and bounds resolve exactly as the type
/// provider sees them - for class methods, interface default methods, and
/// free-impl methods alike (`owner_self_ty` / `owner_impl_target` bind
/// `Self` in every owner position).
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignatureTy {
    /// Every parameter, `self` included; a defaulted parameter is
    /// [`FunctionParamMode::Optional`].
    pub params: Vec<FunctionParamTy>,
    /// The declared return type; `Ty::Error` when unwritten.
    pub return_type: baml_type::Ty,
    /// The function's OWN generic parameters: its frame minus the enclosing
    /// type's prefix (class frame, `[Self, iface params..]` for an
    /// interface, or the impl block's frame).
    pub generic_params: Vec<ParamTy>,
    /// `Some` for builtin-bodied functions.
    pub builtin_kind: Option<baml_compiler2_ast::BuiltinKind>,
}

/// The first slot of `function`'s generic `frame` that is its own. The frame
/// is `owner ++ declared ++ synthetic effect`, so the owner's length is what
/// the function's own two groups leave.
fn own_start<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    frame: &[ParamTy],
) -> usize {
    let own = elaborated_function_data(db, function);
    frame.len() - own.user_generic_params.len() - own.synthetic_effect_params.len()
}

fn function_signature_ty_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
) -> FunctionSignatureTy {
    // A projection of `function_signature`, so it sits inside the same
    // signature/throws/inference fixpoint (an omitted throws clause runs
    // body inference, which resolves callees through this view); iteration
    // converges with the signature it projects.
    FunctionSignatureTy {
        params: Vec::new(),
        return_type: baml_type::Ty::error(),
        generic_params: Vec::new(),
        builtin_kind: None,
    }
}

#[salsa::tracked(returns(ref), cycle_initial = function_signature_ty_cycle_initial)]
pub fn function_signature_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FunctionSignatureTy {
    let sig = function_signature(db, function);
    let params = sig
        .params
        .iter()
        .map(|param| FunctionParamTy {
            name: Some(param.name.clone()),
            ty: param.ty.clone(),
            mode: if param.has_default {
                FunctionParamMode::Optional
            } else {
                FunctionParamMode::Required
            },
        })
        .collect();
    let builtin_kind = match function_body(db, function).as_ref() {
        FunctionBody::Builtin(kind) => Some(*kind),
        FunctionBody::Expr(_) | FunctionBody::Missing => None,
    };
    FunctionSignatureTy {
        params,
        return_type: sig.ret.clone(),
        generic_params: sig.generic_params[own_start(db, function, &sig.generic_params)..].to_vec(),
        builtin_kind,
    }
}

// ── The one callable surface over provenance ─────────────────────────────────
//
// Every question a consumer asks of a callable is answered here for BOTH
// lanes of [`FunctionRef`] by one function with one return type — a source
// item through its salsa queries, an exported row through
// [`crate::extern_loc`]'s — so no consumer keeps a twin helper per lane.

/// The declaration-site resolved signature: own generics, every parameter
/// (`self` included), the declared return type.
pub fn callable_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db FunctionSignatureTy {
    match callable {
        DeclRef::Source(function) => function_signature_ty(db, function),
        DeclRef::External(function) => extern_signature_ty(db, function),
    }
}

/// The effective error type: the signature's total `throws` for a source
/// item (written when closed, body-inferred when open — the same value
/// `function_signature` pairs with the parameters), the exported
/// `callable_throws` for a row.
pub fn callable_throws_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db baml_type::Ty {
    match callable {
        DeclRef::Source(function) => &function_signature(db, function).throws,
        DeclRef::External(function) => &extern_function_row(db, function).callable_throws,
    }
}

/// What evaluating the callable's default expressions for omitted arguments
/// can throw, over its whole generic frame ([`callable_generic_frame`]):
/// `never` when no parameter has a default. [`callable_throws_of`] does not
/// count it.
pub fn callable_default_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db baml_type::Ty {
    match callable {
        DeclRef::Source(function) => {
            let has_default = function_signature_ty(db, function)
                .params
                .iter()
                .any(|param| param.mode == baml_type::FunctionParamMode::Optional);
            if !has_default {
                return &baml_type::Ty::Never;
            }
            &crate::infer::infer_body(
                db,
                baml_compiler2_hir::body::BodyOwnerId::ParameterDefaults(function),
            )
            .throws
        }
        DeclRef::External(function) => &extern_function_row(db, function).default_throws,
    }
}

/// Whether `//baml:tagged_string` marks the callable, so it can be the tag of
/// a tagged template.
pub fn callable_is_tagged_template_tag(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> bool {
    match callable {
        DeclRef::Source(function) => {
            baml_compiler2_hir::item_data::function_data(db, function).is_tagged_template_tag
        }
        DeclRef::External(function) => extern_function_row(db, function).is_tagged_template_tag,
    }
}

/// The parameter whose written `throws unknown` is where every `unknown` in
/// the callable's inferred effect comes from. A parameter that writes it but
/// is not the origin (an unused one) is never named.
pub fn callable_unknown_throws_param<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> Option<&'db Name> {
    fn writes_unknown_throws(ty: &baml_type::Ty) -> bool {
        match ty {
            baml_type::Ty::Function { throws, .. } => matches!(**throws, baml_type::Ty::Unknown),
            baml_type::Ty::Union(members) => members.iter().any(writes_unknown_throws),
            _ => false,
        }
    }
    match callable {
        DeclRef::Source(function) => {
            // Only a parameter that writes the clause can be the answer, so a
            // function without one costs its caller no body inference.
            let mut candidates = function_signature_ty(db, function)
                .params
                .iter()
                .filter(|param| writes_unknown_throws(&param.ty))
                .filter_map(|param| param.name.as_ref())
                .peekable();
            candidates.peek()?;
            let traced = crate::infer::infer_body(
                db,
                baml_compiler2_hir::body::BodyOwnerId::Function(function),
            )
            .unknown_throws_param
            .as_ref()?;
            candidates.find(|name| *name == traced)
        }
        DeclRef::External(function) => extern_function_row(db, function)
            .unknown_throws_param
            .as_ref(),
    }
}

/// Whether the callable declares a `self` receiver — an instance method
/// rather than a static one. The receiver is an ordinary first parameter
/// named `self` (there is no separate receiver slot), so this is the whole
/// test, in both lanes. This is the SUGAR question only — whether
/// `a.m(..)` may stand for `I.m(a, ..)`; a static is not a member of an
/// instance. Whether an erased `Self` can be dispatched is
/// [`callable_self_dispatch`], which treats the receiver as the parameter
/// it is.
pub fn callable_takes_self(db: &dyn baml_compiler2_hir::Db, callable: FunctionRef<'_>) -> bool {
    callable_signature(db, callable)
        .params
        .first()
        .and_then(|param| param.name.as_ref())
        .is_some_and(|name| name.as_str() == "self")
}

/// The function a language package declares at `namespace.name`, whichever
/// lane serves the package: the declaration when the package's source is
/// present, its exported row when it is served from its interface. `None`
/// when the package is not installed or declares no such function.
pub fn lang_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::LangPackage,
    namespace: &[&str],
    name: &str,
) -> Option<FunctionRef<'db>> {
    let root = lang_roots(db).get(package)?;
    let namespace: Vec<Name> = namespace.iter().copied().map(Name::new).collect();
    let name = Name::new(name);
    if is_served_from_interface(db, root) {
        return extern_function_named(db, root, &namespace, &name).map(DeclRef::External);
    }
    let Definition::Function(function) = package_items(db, root).lookup_value(&namespace, &name)?
    else {
        return None;
    };
    Some(DeclRef::Source(function))
}

/// The class-inherent method `class.method` a language package declares at
/// its root, whichever lane serves the package (see [`lang_function`]).
pub fn lang_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::LangPackage,
    class: &str,
    method: &str,
) -> Option<FunctionRef<'db>> {
    let class = crate::layout::lang_class(db, package, &[], class)?;
    crate::method_resolution::class_method(db, class, &Name::new(method))
}

/// The callable's own short name, for diagnostics and display.
pub fn callable_display_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> &'db Name {
    match callable {
        DeclRef::Source(function) => &function_data(db, function).name,
        DeclRef::External(function) => &extern_function_row(db, function).name,
    }
}

/// Call-site-suppliable generics with their bounds: the callable's OWN
/// parameters minus the synthetic callback-effect parameters, which are
/// inference-only and never participate in written arity.
pub fn callable_user_generic_params(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> Vec<(ParamTy, Vec<baml_type::Interface>)> {
    let frame = callable_generic_frame(db, callable);
    frame
        .params
        .iter()
        .zip(frame.bounds.iter())
        .skip(frame.own_start)
        .filter(|(param, _)| !baml_type::is_synthetic_effect_param(param.name()))
        .map(|(param, bounds)| (param.clone(), bounds.clone()))
        .collect()
}

/// A callable's full generic frame: the owner's prefix, then its own
/// parameters, with the declared bound conjunction of every slot. Borrowed
/// from the declaration's own storage whenever one side of the frame is
/// empty and the other is held whole there; built only for a concatenation.
#[derive(Debug, Clone, PartialEq)]
pub struct CallableFrame<'db> {
    pub params: Cow<'db, [ParamTy]>,
    /// Per frame slot, that parameter's declared bounds (empty when none).
    pub bounds: Cow<'db, [Vec<baml_type::Interface>]>,
    /// The first slot the CALL SITE supplies (turbofish or inferred). Slots
    /// before it belong to the receiver: `Self` legitimately binds an
    /// existential for virtual dispatch, and class/interface args were
    /// judged at the receiver's own annotation.
    pub own_start: usize,
}

/// The frame a call instantiates.
///
/// `own_start` is the OWNER frame's length in both lanes: everything after
/// it is the callable's own — its declared parameters, then the synthetic
/// effect parameters elaborated onto the signature — which is also exactly
/// what an exported row lists as its `generic_params`.
pub fn callable_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> CallableFrame<'db> {
    match callable {
        DeclRef::Source(function) => {
            let params = function_generic_frame(db, function);
            let bounds = crate::package_interface::plain_bounds(
                &params,
                &function_generic_bounds(db, function),
            );
            CallableFrame {
                own_start: own_start(db, function, &params),
                params: Cow::Owned(params),
                bounds: Cow::Owned(bounds),
            }
        }
        DeclRef::External(function) => {
            let (owner_params, owner_bounds) = extern_owner_generics(db, function);
            let row = extern_function_row(db, function);
            CallableFrame {
                own_start: owner_params.len(),
                params: concat_frame(owner_params, &row.generic_params),
                bounds: concat_frame(owner_bounds, &row.generic_param_bounds),
            }
        }
    }
}

/// `owner ++ own`, borrowing whichever side is the whole frame; a copy is
/// made only when both contribute.
fn concat_frame<'db, T: Clone>(owner: Cow<'db, [T]>, own: &'db [T]) -> Cow<'db, [T]> {
    match (owner.is_empty(), own.is_empty()) {
        (_, true) => owner,
        (true, false) => Cow::Borrowed(own),
        (false, false) => {
            let mut frame = owner.into_owned();
            frame.extend(own.iter().cloned());
            Cow::Owned(frame)
        }
    }
}

/// The callable as a value of function type, over its own frame.
pub fn callable_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> baml_type::Ty {
    let signature = callable_signature(db, callable);
    baml_type::Ty::Function {
        params: signature.params.clone().into(),
        ret: Box::new(signature.return_type.clone()),
        throws: Box::new(callable_throws_of(db, callable).clone()),
    }
}

/// The callable as a value of function type, instantiated at `instantiation`
/// (one type per frame slot): parameters, return type, and effective throws
/// with every frame variable substituted.
pub fn instantiate_callable_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    instantiation: &[baml_type::interned::Ty],
) -> baml_type::interned::Ty {
    use baml_type::interned::{InferFunctionParamTy, InferTy, Ty};
    let signature = callable_signature(db, callable);
    let substitute =
        |ty: &baml_type::Ty| crate::lower::substitute_params(&Ty::from_plain(ty), instantiation);
    let params: Box<[InferFunctionParamTy]> = signature
        .params
        .iter()
        .map(|param| InferFunctionParamTy {
            name: param.name.clone(),
            ty: substitute(&param.ty),
            mode: param.mode,
        })
        .collect();
    Ty::intern(InferTy::Function {
        params,
        ret: substitute(&signature.return_type),
        throws: substitute(callable_throws_of(db, callable)),
    })
}

/// Where an erased `Self` (an interface-existential or a union) is
/// dispatched from — the one-`Self` rule (spec, `Self`: "exactly one
/// `Self`-typed parameter (including the `self` receiver)"), with the
/// receiver treated as what it is: a parameter named `self` whose type is
/// `Self`. A method is object-safe when exactly one REQUIRED parameter is
/// typed bare `Self`, wherever it is declared, and `Self` occurs nowhere
/// else — not in a second parameter, not nested in any parameter, not in
/// the bound of a generic parameter, not nested inside an invariant
/// constructor in the return/throws type (a bare top-level `-> Self`
/// collapses covariantly and stays legal). The
/// parameter must be required because a call may omit a defaulted one, and
/// an omitted argument carries no value to derive `Self` from. `Self.Assoc`
/// projections are exempt: the existential's pins make them one concrete
/// type.
///
/// A union is NOT a relaxation in argument position: `other: Self?` and
/// `other: Self | int` each name the implementor, so a caller holding two
/// existentials could pass a second, DIFFERENT concrete type into a callee
/// compiled for one. Covariance makes a top-level `Self` harmless only
/// where the value flows OUT (the return and throws types), which is why
/// those two are the only positions tested permissively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfDispatch {
    /// Object-safe: the one required bare-`Self` parameter is at this
    /// declared index, and an erased `Self` is dispatched from that
    /// argument's runtime type. Arguments are pushed in declared order, so
    /// the index is also the value slot the VM reads (`VirtualCall.self_arg`).
    OnParam(usize),
    /// No parameter is typed `Self` (and `Self` occurs nowhere the rule
    /// forbids): there is no value to consult, so a caller must name a
    /// concrete `Self`.
    NoSelfParam,
    /// `Self` occurs where the rule forbids it: an erased `Self` names no
    /// single implementation for the call.
    Breaks(crate::diagnostics::SelfCallPosition),
}

/// [`SelfDispatch`] for a callable, in either lane. `Self` is frame slot 0
/// in both — the export asserts it and the import refuses a row that frames
/// it otherwise — so one test serves both.
pub fn callable_self_dispatch(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> SelfDispatch {
    use crate::diagnostics::SelfCallPosition;
    let signature = callable_signature(db, callable);
    // `top_ok` is the covariance switch: with it set, a bare top-level
    // `Self` is permitted and only NESTED occurrences are flagged. Only
    // the outward-flowing types earn it.
    let self_occurs = |ty: &baml_type::Ty, top_ok: bool| {
        self_occurs(&baml_type::interned::Ty::from_plain(ty), top_ok)
    };
    let dispatch_param = signature.params.iter().position(|param| {
        matches!(
            &param.ty,
            baml_type::Ty::TypeVar(var) if var.index() == 0 && var.as_str() == "Self"
        )
    });
    // Every parameter but the one dispatch source must be free of `Self`
    // ENTIRELY, a second bare one and unions included — one runtime value
    // answers the question "which implementor?", and a second mention is a
    // second answer.
    if signature
        .params
        .iter()
        .enumerate()
        .any(|(index, param)| Some(index) != dispatch_param && self_occurs(&param.ty, false))
    {
        return SelfDispatch::Breaks(SelfCallPosition::Parameter);
    }
    // A call may omit a defaulted parameter, and an omitted argument is no
    // value to read `Self` off — the dispatch source must be required.
    if dispatch_param
        .is_some_and(|index| signature.params[index].mode == FunctionParamMode::Optional)
    {
        return SelfDispatch::Breaks(SelfCallPosition::OptionalParameter);
    }
    if self_occurs(&signature.return_type, true)
        || self_occurs(callable_throws_of(db, callable), true)
    {
        return SelfDispatch::Breaks(SelfCallPosition::NestedInReturn);
    }
    // An argument that meets `Same<I>` for the existential need not meet the
    // `Same<int>` the dispatched implementation relies on.
    if callable_generic_frame(db, callable)
        .bounds
        .iter()
        .flatten()
        .any(|bound| self_occurs(&bound.to_ty(), false))
    {
        return SelfDispatch::Breaks(SelfCallPosition::GenericBound);
    }
    dispatch_param.map_or(SelfDispatch::NoSelfParam, SelfDispatch::OnParam)
}

/// Whether frame slot 0 (`Self`) occurs illegally: any occurrence in a
/// non-top position, or a top occurrence when `top_ok` is false.
/// Projection bases are exempt, and unions are covariant-transparent.
fn self_occurs(ty: &baml_type::interned::Ty, top_ok: bool) -> bool {
    use baml_type::interned::InferTy;
    match ty.kind() {
        InferTy::TypeVar(param) if param.index() == 0 && param.as_str() == "Self" => !top_ok,
        InferTy::AssociatedTypeProjection { .. } => false,
        kind => {
            let top_ok = top_ok && matches!(kind, InferTy::Union(_));
            let mut found = false;
            baml_type::interned::for_each_child(kind, |child| {
                found = found || self_occurs(child, top_ok);
            });
            found
        }
    }
}

/// The head of the declaration that owns a callable: the class for a class
/// method, the interface for an interface method, the IMPLEMENTED interface
/// for an impl-provided method; `None` for a free function (and for an
/// impl whose header did not resolve).
pub fn callable_owner_type(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> Option<DeclName> {
    match callable {
        DeclRef::Source(function) => match method_owner(db, function)? {
            MethodOwner::Class(class) => Some(crate::lower::class_qualified_name(db, class)),
            MethodOwner::Interface(interface) => {
                Some(crate::lower::interface_qualified_name(db, interface))
            }
            MethodOwner::Impl(block) => Some(
                crate::impls::impl_facts(db, block)
                    .resolved()?
                    .interface
                    .name
                    .clone(),
            ),
        },
        DeclRef::External(function) => match function.slot(db) {
            ExternalCallTarget::Free { .. } => None,
            ExternalCallTarget::Method { class, .. } => Some(class),
            ExternalCallTarget::Interface { interface, .. } => Some(interface),
        },
    }
}
