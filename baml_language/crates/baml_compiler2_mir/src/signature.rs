//! A declared function's run-time signature: the metadata stamped onto its
//! compiled function object, built into `baml_bcu::mir::RuntimeSignature`
//! during package lowering.

use std::collections::HashMap;

use baml_base::Name;
use baml_compiler2_ast::TypeExpr;
use baml_compiler2_hir::{
    item_data::{GenericParamData, class_data, function_data, interface_data},
    loc::FunctionLoc,
};
use baml_type::ParamTy;

use crate::{BcuLookup, ModuleInterner, RuntimeLowering, RuntimeSignature};

/// The value slots `func` reads, one per declared parameter (`self`
/// included), a defaulted one named: what a direct call's value arguments
/// are laid out as, and what a call through a value or an interface is
/// reconciled with at run time. The one definition of a function's layout.
pub fn function_layout<'db>(
    db: &'db dyn crate::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
) -> baml_type::CallLayout {
    baml_type::CallLayout::from_modes(
        baml_compiler2_hir_ty::callable::callable_signature(db, func)
            .params
            .iter()
            .map(|param| (param.name.clone(), param.mode)),
    )
}

/// Whether a call of `func` may name it directly. A traced call of an I/O
/// function stays a call through a value, which applies its trace attachment
/// the way the run time does for a function value; the operation's own call
/// carries none. Lowering and the optimizer's value-call rewrite both ask.
pub(crate) fn may_call_directly<'db>(
    db: &'db dyn crate::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
    has_trace: bool,
) -> bool {
    !(has_trace && crate::is_io_function(db, func))
}

/// The operands of a direct call of `callee` with `type_args`: ahead of
/// `values`, as the call's leading type arguments, or, for an I/O function
/// written in Rust, after them, where its operation reads them. With the
/// call's leading type-argument count. A trace attachment, if any, comes
/// last in `values`; an I/O call carries none.
pub(crate) fn direct_call_operands<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &crate::Operand,
    type_args: Vec<crate::Operand>,
    values: Vec<crate::Operand>,
) -> (Vec<crate::Operand>, usize) {
    let io = matches!(
        callee,
        crate::Operand::Constant(crate::Constant::Function(func_id))
            if lookup
                .resolve_function_ref(*func_id)
                .is_some_and(|function| crate::is_io_function(lookup.db(), function))
    );
    if io {
        let mut operands = values;
        operands.extend(type_args);
        (operands, 0)
    } else {
        let ntypeargs = type_args.len();
        let mut operands = type_args;
        operands.extend(values);
        (operands, ntypeargs)
    }
}

/// The method `method` of the interface `iface` declares: what a
/// `virtual_call` on it was checked against.
pub(crate) fn interface_method<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    iface: &crate::TyTemplateInterface,
    method: &str,
) -> Option<baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>> {
    use baml_compiler2_hir::loc::DeclRef;
    let db = lookup.db();
    let head = lookup.resolve_type_def(iface.name)?;
    match baml_compiler2_hir_ty::layout::interface_ref_of(db, &head)? {
        DeclRef::Source(interface) => interface_data(db, interface)
            .methods
            .iter()
            .copied()
            .find(|&function| function_data(db, function).name.as_str() == method)
            .map(DeclRef::Source),
        DeclRef::External(_) => baml_compiler2_hir_ty::extern_loc::extern_interface_method(
            db,
            &head,
            &Name::new(method),
        )
        .map(DeclRef::External),
    }
}

/// FNV-1a of a default expression's tokens: the lexer's tokens with trivia
/// (whitespace and comments between tokens) left out, each token's text
/// verbatim, so a changed string literal (even only its spaces) changes it
/// and reformatting does not. Never 0 (0 means no default). A function the
/// default calls is not followed: changing its body leaves this unchanged.
fn default_digest(src: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    let tokens = baml_syntax::lexer::lex(src);
    for idx in tokens.iter() {
        if tokens.kind(idx).is_trivia() {
            continue;
        }
        feed(tokens.text(src, idx).as_bytes());
        // A separator: `a b` and `ab` are different token sequences.
        feed(&[0]);
    }
    h.max(1)
}

/// Build a declared function's run-time signature ([`RuntimeSignature`]),
/// interning all `TypeDefId`s into `interner`.
pub(crate) fn build_runtime_signature<'db>(
    db: &'db dyn crate::Db,
    func_loc: FunctionLoc<'db>,
    interner: &mut ModuleInterner<'db>,
) -> RuntimeSignature {
    let cache = RuntimeLowering::of(db, func_loc.file(db).source_root(db));
    let parameter_defaults =
        baml_compiler2_hir::signature::function_parameter_defaults(db, func_loc);
    compute_function_metadata(db, func_loc, &parameter_defaults, &cache, interner)
}

/// The function's throws type at the runtime boundary: the types its
/// declared or inferred `throws` clause names, in the runtime's shape.
fn compute_throws_type<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    cache: &RuntimeLowering<'_>,
    frame_params: &[baml_type::ParamTy],
    interner: &mut ModuleInterner<'db>,
) -> crate::TyTemplate {
    let facts = baml_compiler2_hir_ty::package_interface::runtime_throw_facts(db, func_loc);
    // An empty throw set is `never` — the empty error set — not an absent one.
    if facts.is_empty() {
        return crate::TyTemplate::Never;
    }

    let converted: Vec<crate::TyTemplate> = facts
        .iter()
        .map(|tir_ty| {
            let decl_tmpl = crate::tir2_to_template(tir_ty, cache, frame_params);
            interner.intern_template(&decl_tmpl)
        })
        .collect();

    if converted.len() == 1 {
        converted.into_iter().next().unwrap()
    } else {
        crate::TyTemplate::Union(converted.into())
    }
}

/// A bare single-segment path type expression for `name`.
fn type_expr_for_name(name: Name) -> TypeExpr {
    baml_compiler2_ast::TypeExprKind::Path {
        path: baml_base::Path::bare(name),
        generic_args: Vec::new(),
        associated_type_bindings: Vec::new(),
    }
    .at(baml_compiler2_ast::TextRange::default())
}

/// `Name<P0, P1, …>` — the declaring item applied to its own parameters as type
/// variables. Only the parameter *names* matter; bounds are irrelevant to the
/// synthesized path.
fn type_expr_for_name_with_generic_args(
    name: Name,
    generic_params: &[GenericParamData],
) -> TypeExpr {
    baml_compiler2_ast::TypeExprKind::Path {
        path: baml_base::Path::bare(name),
        generic_args: generic_params
            .iter()
            .map(|param| type_expr_for_name(param.name.clone()))
            .collect(),
        associated_type_bindings: Vec::new(),
    }
    .at(baml_compiler2_ast::TextRange::default())
}

/// Extract runtime and display signature metadata for a function, off the
/// span-free firewall (`function_data` + the enclosing owner's `*_data`).
///
/// Type resolution delegates to TIR's `lower_type_ref` (single source of truth)
/// then converts via MIR's `convert_tir_ty_for_runtime` to produce runtime `baml_type::RuntimeTy`.
/// The display fields keep generic type variables and unresolved projections
/// intact for self-documenting surfaces like `baml run --list`.
fn compute_function_metadata<'db>(
    db: &'db dyn crate::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    parameter_defaults: &baml_compiler2_hir::signature::FunctionParameterDefaults,
    cache: &RuntimeLowering<'_>,
    interner: &mut ModuleInterner<'db>,
) -> crate::RuntimeSignature {
    use baml_compiler2_hir::{
        item_data::{MethodOwner, method_owner},
        type_ref::{TypeRefId, TypeRefStore},
    };
    use baml_compiler2_hir_ty::diagnostics::TirTypeError;
    use baml_type::{Ty, unify::substitute_ty};

    /// One in-scope type variable's declared bound conjunction, as `(store, id)`
    /// refs into whichever arena declared it — enclosing (class/interface/impl)
    /// and function bounds live in different arenas. Empty when unbounded.
    type BoundRef<'a> = Vec<(&'a TypeRefStore, TypeRefId)>;

    /// A declaration's parameters split into parallel name and bound-ref lists,
    /// keeping every `&`-separated conjunct.
    fn split_declared<'a>(
        params: &'a [GenericParamData],
        store: &'a TypeRefStore,
    ) -> (Vec<Name>, Vec<BoundRef<'a>>) {
        params
            .iter()
            .map(|param| {
                (
                    param.name.clone(),
                    param.bounds.iter().map(|&id| (store, id)).collect(),
                )
            })
            .unzip()
    }

    // The display fields face a host reading the package as a whole (`baml
    // run --list`), so they are spelled from the package's root namespace —
    // never from the declaring file's, which would mix two viewpoints in one
    // signature. The package is the function's own: a unit cannot know who
    // roots the program.
    let vp = baml_compiler2_hir_ty::render::Viewpoint::user_facing(
        db,
        func_loc.file(db).source_root(db),
    );

    let file = func_loc.file(db);
    let func = function_data(db, func_loc);
    // The arena holding this function's own signature type refs (params, return).
    let func_store = &func.type_refs;

    let param_names: Vec<String> = func.params.iter().map(|p| p.name.to_string()).collect();
    let param_has_default: Vec<bool> = parameter_defaults
        .params
        .iter()
        .map(Option::is_some)
        .collect();
    let param_default_digests: Vec<u64> = {
        let text = file.text(db);
        parameter_defaults
            .params
            .iter()
            .map(|d| {
                let Some(d) = d else { return 0 };
                let r = parameter_defaults
                    .defaults
                    .source_map
                    .expr_span(d.expr.expr());
                let src = text
                    .get(usize::from(r.start())..usize::from(r.end()))
                    .unwrap_or("");
                default_digest(src)
            })
            .collect()
    };

    // The item this method belongs to, via the firewall (mirrors MIR's enclosing
    // lookups; replaces the removed `method_owners`/`implements_for` flat fields).
    // Each `*_data` result carries its own `TypeRefStore` for the refs read below.
    let owner = method_owner(db, func_loc);
    let enclosing_interface_loc = match owner {
        Some(MethodOwner::Interface(iface_loc)) => Some(iface_loc),
        _ => None,
    };
    let enclosing_interface = enclosing_interface_loc.map(|loc| interface_data(db, loc));

    // For methods on generic classes/interfaces/impls, the enclosing generic
    // params are in scope inside the method signature. Mirror
    // `MirLowerer::enclosing_generic_params`: enclosing params come first, then
    // function-level params. Impl-owned methods go through the uniform
    // `impl_declared_generics` surface (the in-body-vs-free split is HIR's
    // business, not emit's).
    let (scoped_generic_param_names, scoped_generic_bound_refs): (Vec<Name>, Vec<BoundRef>) = {
        let (mut names, mut bounds) = match owner {
            Some(MethodOwner::Impl(impl_loc)) => {
                let (params, store) =
                    baml_compiler2_hir::item_data::impl_declared_generics(db, impl_loc);
                split_declared(params, store)
            }
            Some(MethodOwner::Interface(_)) => {
                let iface = enclosing_interface.expect("interface owner resolved above");
                split_declared(&iface.generic_params, &iface.type_refs)
            }
            Some(MethodOwner::Class(class_loc)) => {
                let class = class_data(db, class_loc);
                split_declared(&class.generic_params, &class.type_refs)
            }
            None => (Vec::new(), Vec::new()),
        };
        let (own_names, own_bounds) = split_declared(&func.generic_params, func_store);
        names.extend(own_names);
        bounds.extend(own_bounds);
        (names, bounds)
    };
    let enclosing_generics = baml_compiler2_hir_ty::lower::function_generic_frame(db, func_loc);

    // Every type variable in scope for this signature, with its interface
    // bounds - the one shared param env (`function_generic_bounds` covers
    // the enclosing class/interface/impl plus the function's own params;
    // the interface arm carries `Self`'s own bound — associated types are
    // not slots). Threaded into every lowering below so a
    // `T.member` projection resolves through `T`'s declared bound DURING
    // lowering.
    let scope_bounds = baml_compiler2_hir_ty::lower::function_generic_bounds(db, func_loc);

    // A method declared inside an interface resolves its associated types
    // (`Item`/`Error`) and `Self` against the rigid `Self` type variable, the same
    // way the method body does. Binding each associated-type name to the projection
    // `Self.<name>` (and `Self` to its rigid type variable) keeps a bare `Item` in a
    // signature as a faithful `Self.Item` projection rather than an unresolved type.
    // Empty for non-interface methods (the `receiver_ty` path below handles
    // class/impl receivers). Only the interface's own associated types are bound;
    // names inherited through `requires` are not (that ambiguity-aware resolution
    // lived in the removed `interface_self_projection_bindings`).
    let self_param = enclosing_generics
        .iter()
        .find(|param| param.as_str() == "Self")
        .cloned();
    let self_var = || {
        Ty::TypeVar(
            self_param
                .clone()
                .expect("interface method environment contains Self"),
        )
    };
    let interface_signature_bindings: rustc_hash::FxHashMap<ParamTy, Ty> = match enclosing_interface
    {
        Some(_) => {
            let mut bindings: rustc_hash::FxHashMap<ParamTy, Ty> = enclosing_generics
                .iter()
                .map(|p| (p.clone(), Ty::TypeVar(p.clone())))
                .collect();
            // Associated types are not frame params: signature references to
            // them already lower as `Self.X` projections, so only `Self` and
            // the identity bindings remain to install.
            bindings.insert(
                self_param
                    .clone()
                    .expect("interface method environment contains Self"),
                self_var(),
            );
            bindings
        }
        None => rustc_hash::FxHashMap::default(),
    };
    // The interface branch's generic-param scope: every name it binds (`Self`, the
    // interface's params, its associated types), so a bare `Item` lowers to
    // `TypeVar(Item)` before substitution.
    let interface_binding_params = enclosing_generics.clone();

    // The concrete receiver (`ClassName<T,…>` for a class method, or a free-impl
    // `for` target), lowered once. A non-interface method's `Self` / `Self.Assoc`
    // then root at it through the `self_ty` channel — the same projection path the
    // interface branch drives with its rigid `Self` type variable. `None` for a
    // free function (no receiver in scope) and for interface methods (which bind
    // `Self` via `interface_signature_bindings`). The class/interface receiver is a
    // synthetic `Name<params>` path (no item-tree read); the free-impl receiver is
    // its `for_target` ref, lowered from the impl block's arena.
    let receiver_ty: Option<Ty> = if enclosing_interface.is_some() {
        None
    } else {
        // `owner_self_ty` resolves both the class receiver (with the
        // builtin-container sugar) and a free impl's `for` target.
        baml_compiler2_hir_ty::lower::owner_self_ty(db, func_loc)
    };

    // Lower a signature type ref (in `store`) against this method's scope. For an
    // interface method the associated-type / `Self` bindings are applied by lowering
    // with their names in scope (so `Item` lowers to `TypeVar(Item)`) and then
    // substituting; for every other method `Self` is bound to the concrete
    // `receiver_ty` via the `self_ty` channel. In both cases `scope_bounds` drives
    // projection resolution. Namespace-relative resolution (e.g. `MyLorem` in a
    // signature under `ns_lorem/`) uses the file's namespace so a non-root-ns class
    // does not erase to `unknown`.
    let scoped_ctx = || {
        let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
            .with_bounds(scope_bounds.clone());
        if enclosing_interface.is_some() {
            ctx.with_frame(interface_binding_params.clone())
        } else {
            ctx.with_frame(enclosing_generics.clone())
                .with_self_ty(receiver_ty.clone())
                .with_impl_target(baml_compiler2_hir_ty::lower::owner_impl_target(
                    db,
                    func_loc,
                    &enclosing_generics,
                ))
        }
    };
    let lower_scoped =
        |store: &TypeRefStore, id: TypeRefId, _diags: &mut Vec<TirTypeError>| -> Ty {
            let lowered =
                baml_compiler2_hir_ty::lower::reject_holes(&scoped_ctx().lower_type_ref(store, id));
            let realized = if enclosing_interface.is_some() {
                substitute_ty(&lowered, &interface_signature_bindings)
            } else {
                lowered
            };
            // Post-substitution normalization: a projection over a ground
            // base (`(UserRepository as Repository<Record = UserRecord>)
            // .Record`) reduces to what it IS; a rigid-var base stays
            // symbolic (`(T as BoxLike).Item`).
            baml_compiler2_hir_ty::package_interface::reduce_ground_projections(db, &realized, 8)
        };

    // Each scoped generic parameter's bound as a displayable `Ty`, kept only when it
    // lowers cleanly (a bound that fails to resolve is dropped rather than shown as
    // `unknown`). A bound is a constraint head — it pins only the associated
    // members it writes, so lowering it existentially would mint completeness
    // diagnostics for members the bound legitimately leaves free (and drop the
    // bound from display). Rendered into `display_type_params` below.
    let generic_param_bounds: HashMap<Name, Vec<Ty>> = scoped_generic_param_names
        .iter()
        .enumerate()
        .filter_map(|(idx, name)| {
            let refs = scoped_generic_bound_refs.get(idx)?;
            let frame = if enclosing_interface.is_some() {
                &interface_binding_params
            } else {
                &enclosing_generics
            };
            // Each conjunct lowers independently; one that fails to lower is
            // dropped (its declaration reported the error) without hiding the
            // rest of the conjunction.
            let bound_tys: Vec<Ty> = refs
                .iter()
                .filter_map(|&(store, id)| {
                    let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
                        .with_bounds(scope_bounds.clone())
                        .with_frame(frame.clone());
                    let (lowered, diagnostics) = ctx.lower_type_ref_at_with_diagnostics(
                        store,
                        id,
                        baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
                    );
                    let lowered = baml_compiler2_hir_ty::lower::reject_holes(&lowered);
                    let clean = diagnostics.is_empty();
                    let bound_ty = if enclosing_interface.is_some() {
                        substitute_ty(&lowered, &interface_signature_bindings)
                    } else {
                        lowered
                    };
                    clean.then_some(bound_ty)
                })
                .collect();
            (!bound_tys.is_empty()).then(|| (name.clone(), bound_tys))
        })
        .collect();

    // Projection resolution is folded into `lower_scoped` (via `scope_bounds`), so
    // no separate resolve pass is needed. Diagnostics are discarded — the display
    // fields keep whatever resolved.
    let resolve_display_tir = |store: &TypeRefStore, id: TypeRefId| -> Ty {
        let mut diags = Vec::new();
        lower_scoped(store, id, &mut diags)
    };

    let display_type_params: Vec<String> = scoped_generic_param_names
        .iter()
        .map(|name| match generic_param_bounds.get(name) {
            Some(bounds) => {
                let rendered = bounds
                    .iter()
                    .map(|ty| ty.render_with(&vp))
                    .collect::<Vec<_>>()
                    .join(" & ");
                format!("{} extends {rendered}", name.as_str())
            }
            None => name.to_string(),
        })
        .collect();

    // The receiver type used for a `self` parameter with no written annotation. For
    // an interface method it is the interface at its own params, resolved through
    // the same binding path (a synthetic `Name<params>` path — no item-tree read);
    // for every other method it is the already-lowered `receiver_ty`. The interface
    // view is `Self`'s *bound*, so it lowers as a constraint head: associated
    // members stay unpinned (they realize per-receiver — a default is not a pin),
    // rather than demanding the existential's completeness.
    let self_param_ty = || -> Option<Ty> {
        match enclosing_interface {
            Some(iface) => {
                let te =
                    type_expr_for_name_with_generic_args(iface.name.clone(), &iface.generic_params);
                let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
                let id = builder.lower(&te);
                let (store, _spans) = builder.finish();
                let lowered = baml_compiler2_hir_ty::lower::reject_holes(
                    &baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file)
                        .with_bounds(scope_bounds.clone())
                        .with_frame(interface_binding_params.clone())
                        .lower_type_ref_at(
                            &store,
                            id,
                            baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
                        ),
                );
                Some(substitute_ty(&lowered, &interface_signature_bindings))
            }
            None => receiver_ty.clone(),
        }
    };

    // The signature is templated over this function's own callee frame, so a
    // *value* of it reconstructs precisely by substituting the realized args it
    // carries. `frame_generic_params` is the same layout the body's `TypeArgRef`s
    // and the frames callers seed use — templating against any other list would
    // silently name the wrong types.
    let frame_params = baml_compiler2_hir_ty::lower::function_generic_frame(db, func_loc);
    let to_template = |tir_ty: &Ty, interner: &mut ModuleInterner<'db>| {
        // Metadata shows what the type IS: a projection over a ground base
        // (`(UserRepository as Repository<Record = UserRecord>).Record`)
        // reduces through the oracle; a rigid-var base stays symbolic
        // (`(T as BoxLike).Item`), rendered as written.
        let tir_ty =
            &baml_compiler2_hir_ty::package_interface::reduce_ground_projections(db, tir_ty, 8);
        let decl_tmpl = crate::tir2_to_template(tir_ty, cache, &frame_params);
        interner.intern_template(&decl_tmpl)
    };
    let runtime_generic_param_bounds = frame_params
        .iter()
        .map(|param| {
            scope_bounds
                .get(param)
                .into_iter()
                .flatten()
                .map(|bound| {
                    let interface = interner.intern_type_def(&bound.name);
                    let args = bound
                        .generics
                        .iter()
                        .map(|t| to_template(t, interner))
                        .collect();
                    let assoc = bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), to_template(ty, interner)))
                        .collect();
                    crate::RuntimeInterfaceBound {
                        interface,
                        args,
                        assoc,
                    }
                })
                .collect()
        })
        .collect();
    let null_template = || crate::TyTemplate::Null;

    // Runtime parameter templates come from the ELABORATED signature — the one
    // the checker types calls against. Only the effect differs from the raw
    // spelling: a callback parameter with an omitted `throws` is opened to a
    // synthetic effect parameter that each call site instantiates, which
    // `tir2_to_template` erases to `unknown` (an open contract the host
    // boundary accepts opaquely), whereas the raw lowering falls back to
    // `never` — the spelling of an EXPLICIT `throws never`, a closed contract
    // the boundary enforces. Display keeps the raw spelling the user wrote.
    let elaborated = baml_compiler2_hir::item_data::elaborated_function_data(db, func_loc);
    debug_assert_eq!(elaborated.params.len(), func.params.len());
    let mut param_types = Vec::with_capacity(func.params.len());
    let mut display_param_types = Vec::with_capacity(func.params.len());
    for (param, elaborated_param) in func.params.iter().zip(&elaborated.params) {
        if let Some(id) = param.type_ref {
            display_param_types.push(resolve_display_tir(func_store, id).render_with(&vp));
            let elaborated_ty =
                resolve_display_tir(&elaborated.type_refs, elaborated_param.type_ref);
            param_types.push(to_template(&elaborated_ty, interner));
        } else if let Some(tir_ty) = (param.name.as_str() == "self")
            .then(self_param_ty)
            .flatten()
        {
            display_param_types.push(tir_ty.render_with(&vp));
            param_types.push(to_template(&tir_ty, interner));
        } else {
            display_param_types.push("null".to_string());
            param_types.push(null_template());
        }
    }

    let (return_type, display_return_type) = if let Some(id) = func.return_type {
        let tir_ty = resolve_display_tir(func_store, id);
        (to_template(&tir_ty, interner), tir_ty.render_with(&vp))
    } else {
        (null_template(), "null".to_string())
    };

    let throws_type = compute_throws_type(db, func_loc, cache, &frame_params, interner);

    crate::RuntimeSignature {
        param_names,
        param_types,
        param_has_default,
        param_default_digests,
        return_type,
        // TIR's inferred transitive throw set — richer than the declared
        // clause (a declared clause is a firewall the inference respects).
        throws_type,
        docstring: func.docstring.clone(),
        display_type_params,
        type_param_names: baml_type::RuntimeGenericLayout::new(&frame_params)
            .params()
            .iter()
            .map(|param| param.name().to_string())
            .collect(),
        generic_param_bounds: runtime_generic_param_bounds,
        display_param_types,
        display_return_type,
    }
}
