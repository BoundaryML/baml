//! The dispatch decision: what a dispatch becomes, from the declared type
//! of what it dispatches on and the frame of the body it is in.

use baml_base::Name;
use baml_compiler2_hir::loc::FunctionLoc;
use baml_compiler2_hir_ty::extern_loc::FunctionRef;
use baml_type::{DeclName, ParamTy, Ty};

use crate::{
    BcuLookup, CellId, Constant, DeclRuntimeTy, Declared, MirFunctionBody, Operand, Place,
    RuntimeLowering, TyTemplate, TyTemplateInterface,
};

/// What a dispatch becomes. See [`decide`].
pub(crate) enum Decision<'db> {
    /// The dispatch stays: the set of types it can meet is open.
    Stays,
    /// A direct use of one function.
    Direct(Resolved<'db>),
    /// One arm per member of a union, in order. Every arm but the last tests
    /// its member; the last takes what is left. An arm is `Direct`, or
    /// `Stays` for the last arm when the union has open members.
    Split(Vec<Arm<'db>>),
}

/// A function and the instantiation of its owner frame.
pub(crate) struct Resolved<'db> {
    pub(crate) func: FunctionRef<'db>,
    pub(crate) frame: Vec<Ty<DeclName>>,
}

/// One arm of a [`Decision::Split`].
pub(crate) struct Arm<'db> {
    pub(crate) member: Ty<DeclName>,
    pub(crate) decision: Decision<'db>,
}

/// What a dispatch through `iface_tn<iface_args>`'s `method` on a value of
/// declared type `receiver` becomes, in a body whose frame has slots for
/// `params`.
///
/// - `Direct` when `receiver` has exactly one run-time type and that type
///   decides the function: a primitive; a literal or an enum variant, which
///   dispatch as their primitive or enum; a class, which has no subtypes and
///   whose generic arguments are invariant; an array or a map, whose element
///   and entry types are invariant and carried by the value; an enum; the
///   opaque leaf types `type`, a resource, a prompt AST and a Rust value,
///   which have no subtypes. The function is the checker's selection,
///   `resolve_implementation`: the method an explicit impl provides or the
///   default it adopts, or a structural interface's default.
/// - A type that carries the frame's type variables (`Box<T>`, `T[]`, or an
///   interface argument `T`) does not have one run-time type: it has one per
///   realization of `T`, and which function runs can depend on it (an
///   `implements Equals for Box<int>` runs for `T = int`, the structural
///   default for any other `T`). It is `Direct` only when an explicit impl
///   matches it with `T` held rigid and none of that impl's parameters that
///   `T` reaches has a bound: such a blanket impl (`implements<T> Iterable
///   for T[]`) matches every realization, and coherence rejects any other
///   impl that would match one of them (`implements Shape for Box<int>`
///   beside `implements<T> Shape for Box<T>` is E0132), so the same function
///   runs for all of them. A bounded blanket impl (`implements<U extends
///   Named> Shape for Box<U>`) is not taken over a variable: it matches only
///   the realizations that satisfy the bound, and when the frame's `T` is not
///   known to satisfy it another selection (a structural default) runs for
///   the rest; reading the frame's bounds to prove it is not done here, so
///   such a member stays. A structural default is never taken for a type
///   with type variables. Each of these stays dispatched in the generic body
///   and becomes direct in every inlined copy where `T` is known, since the
///   inliner substitutes `T` and this decision runs again last.
/// - `Stays` when `receiver` stands for an open set of types: an interface
///   value, a type parameter, a projection, `unknown`; a type with type
///   variables that no unbounded explicit impl matches (above). Also, without
///   it being established that they are open: a type bound by `let type`
///   (its value is exactly the bound type, but its slot exists only from its
///   binding to the end of its block, so a direct call, which loads its
///   callee's frame from the body's frame, cannot pass it; classed open as a
///   conservative choice); a function type, a tuple and a future, whose
///   run-time type has not been checked to be exactly the static one; a
///   recursive alias, which MIR keeps folded, although every value of it is
///   one of its members (unfolding needs the body's package, which the
///   verifier's subject does not carry for a global initializer); `never`,
///   which no value has. A union with `unknown` is `unknown`, and stays.
/// - `Split` for any other union with a member that is `Direct`: one arm per
///   such member, in declared order, then, if there are other members, one
///   last arm holding all of them, which stays dispatched. Decided members
///   come first so that an open member never takes a value a decided arm
///   would name the function for. A literal or enum variant member counts as
///   its primitive or enum, and each member appears once.
///
/// A type without type variables that has one run-time type, for which the
/// checker's selection names no function, is a compiler bug: the checker
/// accepted the call, so it found one. That panics here rather than leaving
/// the dispatch for the run time.
pub(crate) fn decide<'db>(
    db: &'db dyn crate::Db,
    params: &[ParamTy],
    receiver: &Ty<DeclName>,
    iface_tn: &DeclName,
    iface_args: &[Ty<DeclName>],
    method: &Name,
) -> Decision<'db> {
    let mut members = Vec::new();
    collect_members(receiver, &mut members);
    if let [member] = members.as_slice() {
        return decide_member(db, params, member, iface_tn, iface_args, method);
    }
    if members.contains(&Ty::Unknown) {
        return Decision::Stays;
    }
    let mut arms = Vec::new();
    let mut open = Vec::new();
    for member in members {
        match decide_member(db, params, &member, iface_tn, iface_args, method) {
            Decision::Stays => open.push(member),
            decision => arms.push(Arm { member, decision }),
        }
    }
    if arms.is_empty() {
        return Decision::Stays;
    }
    match open.len() {
        0 => {}
        1 => arms.push(Arm {
            member: open.remove(0),
            decision: Decision::Stays,
        }),
        _ => arms.push(Arm {
            member: Ty::Union(open.into()),
            decision: Decision::Stays,
        }),
    }
    Decision::Split(arms)
}

/// The members of `ty`, a union's flattened, each literal or enum variant
/// as the type it is a value of, each once.
fn collect_members(ty: &Ty<DeclName>, members: &mut Vec<Ty<DeclName>>) {
    let member = match ty {
        Ty::Union(parts) => {
            for part in parts {
                collect_members(part, members);
            }
            return;
        }
        Ty::Literal(literal, _) => {
            Ty::from_primitive(baml_type::PrimitiveType::from_literal(literal))
        }
        Ty::EnumVariant(head, _) => Ty::Enum(head.clone()),
        other => other.clone(),
    };
    if !members.contains(&member) {
        members.push(member);
    }
}

/// [`decide`] for a type that is not a union, a literal or an enum variant.
fn decide_member<'db>(
    db: &'db dyn crate::Db,
    params: &[ParamTy],
    member: &Ty<DeclName>,
    iface_tn: &DeclName,
    iface_args: &[Ty<DeclName>],
    method: &Name,
) -> Decision<'db> {
    if !exact(params, member) {
        return Decision::Stays;
    }
    let generic = has_type_variable(member) || iface_args.iter().any(has_type_variable);
    match resolve_interface_method(db, member, iface_tn, iface_args, method) {
        Some(Selection {
            resolved,
            unbounded_explicit,
            ..
        }) if !generic || unbounded_explicit => Decision::Direct(resolved),
        Some(_) => Decision::Stays,
        None if generic => Decision::Stays,
        None => panic!(
            "internal compiler error: `{member:?}` has exactly one run-time type, but no \
             implementation of `{iface_tn:?}.{method}` is selected for it"
        ),
    }
}

fn has_type_variable(ty: &Ty<DeclName>) -> bool {
    baml_type::contains_ty_where(ty, &|ty| matches!(ty, Ty::TypeVar(_)))
}

/// Whether `member`, a type that is not a union, a literal or an enum
/// variant, is of a kind with one run-time type per realization of its type
/// variables, each of which has a slot in `params`. The cases are listed at
/// [`decide`].
fn exact(params: &[ParamTy], member: &Ty<DeclName>) -> bool {
    let exact = match member {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Class(..)
        | Ty::Enum(_)
        | Ty::List(_)
        | Ty::Map { .. } => true,
        Ty::Interface(..)
        | Ty::TypeVar(_)
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Unknown
        | Ty::Function { .. }
        | Ty::Tuple(_)
        | Ty::Future(..)
        | Ty::TypeAlias(_)
        | Ty::Never => false,
        other => panic!("internal compiler error: a dispatch on a value declared `{other:?}`"),
    };
    // A type variable without a slot is a `let type` binding's.
    exact
        && !baml_type::contains_ty_where(
            member,
            &|ty| matches!(ty, Ty::TypeVar(param) if !params.contains(param)),
        )
}

/// The language's structural default for `iface_tn`'s `method` on `ty`,
/// when that is what the checker's selection names for it: no explicit impl
/// applies and `ty` has no type variables. For `==`, which calls it directly
/// only where `ty` is a closed builtin type; this is not a dispatch the
/// checker accepted, so no selection is not a compiler bug.
pub(crate) fn structural_default<'db>(
    db: &'db dyn crate::Db,
    ty: &Ty<DeclName>,
    iface_tn: &DeclName,
    method: &Name,
) -> Option<Resolved<'db>> {
    if has_type_variable(ty) {
        return None;
    }
    let selection = resolve_interface_method(db, ty, iface_tn, &[], method)?;
    selection.structural.then_some(selection.resolved)
}

/// What the checker's selection, `resolve_implementation`, names for
/// `method` of `iface_tn<iface_args>` on a value of type `self_ty`, its type
/// variables held rigid. An explicit impl is found by `resolve_impl`, the
/// selection the optimizer's devirtualization uses, and names the method it
/// provides or the interface default it adopts (`method_with_frame`). The
/// language's default for a structural interface names its native function
/// for the interface's primary method, and the interface's default body,
/// over `[Self]`, for every other method. Where the implementation lives does
/// not matter: a package served from its interface is resolved like one
/// compiled from source.
fn resolve_interface_method<'db>(
    db: &'db dyn crate::Db,
    self_ty: &Ty<DeclName>,
    iface_tn: &DeclName,
    iface_args: &[Ty<DeclName>],
    method: &Name,
) -> Option<Selection<'db>> {
    use baml_compiler2_hir_ty::impls::{
        ResolvedImplementation, interface_default_body, resolve_implementation,
    };
    use baml_type::interned::{ClosedTy, InferInterface, Ty as Interned};
    let plain = |ty: &Interned| ClosedTy::try_from(ty).ok().map(|ty| ty.to_plain());
    let receiver = Interned::from_plain(self_ty);
    let interface = InferInterface::new(
        iface_tn.clone(),
        iface_args.iter().map(Interned::from_plain).collect(),
        Box::new([]),
    );
    match resolve_implementation(db, &receiver, &interface)? {
        ResolvedImplementation::Explicit(resolved) => {
            // A bounded parameter bound to a type with type variables holds
            // only for the realizations that satisfy the bound.
            let unbounded_explicit = resolved
                .facts
                .generic_params
                .iter()
                .filter(|(_, bounds)| !bounds.is_empty())
                .all(|(param, _)| {
                    resolved
                        .bindings
                        .get(param)
                        .and_then(plain)
                        .is_some_and(|binding| !has_type_variable(&binding))
                });
            let (func, frame) = resolved.method_with_frame(db, &receiver, method)?;
            let frame = frame.iter().map(plain).collect::<Option<_>>()?;
            Some(Selection {
                resolved: Resolved { func, frame },
                unbounded_explicit,
                structural: false,
            })
        }
        ResolvedImplementation::DefaultImpl(default_impl) => {
            let func = default_impl.method_body(db, iface_tn, method)?;
            let frame = vec![self_ty.clone()];
            Some(Selection {
                resolved: Resolved { func, frame },
                unbounded_explicit: false,
                structural: true,
            })
        }
        ResolvedImplementation::StructuralDefault(kind) => {
            let resolved = if let Some(native_fn) = kind.native_function_for(method.as_str()) {
                let func = baml_compiler2_hir_ty::callable::lang_function(
                    db,
                    baml_base::LangPackage::Baml,
                    &[],
                    native_fn,
                )?;
                let frame = if kind.native_type_arg_count() == 0 {
                    Vec::new()
                } else {
                    vec![self_ty.clone()]
                };
                Resolved { func, frame }
            } else {
                // The structural interfaces are not generic, so a default
                // body's frame is `[Self]`.
                Resolved {
                    func: interface_default_body(db, iface_tn, method)?,
                    frame: vec![self_ty.clone()],
                }
            };
            Some(Selection {
                resolved,
                unbounded_explicit: false,
                structural: true,
            })
        }
    }
}

/// What [`resolve_interface_method`] selected, and how.
struct Selection<'db> {
    resolved: Resolved<'db>,
    /// An explicit impl none of whose bounded parameters is bound to a type
    /// with type variables: it selects the same function for every
    /// realization of those variables.
    unbounded_explicit: bool,
    /// The language's structural default.
    structural: bool,
}

/// [`decide`] for the dispatch on `receiver` through `iface`'s `method` in
/// `body`, with the receiver's declared type. `None` when no declaration
/// states the operand's type (a capture), which nothing can judge.
pub(crate) fn decide_dispatch<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    body: &MirFunctionBody,
    receiver: &Operand,
    iface: &TyTemplateInterface,
    method: &str,
) -> Option<(DeclRuntimeTy, Decision<'db>)> {
    let ty = operand_ty(lookup, body.declared(), receiver)?;
    let decision = decide_through(lookup, params, &Ty::from(ty.clone()), iface, method);
    Some((ty, decision))
}

/// [`decide`] for a type-keyed reference whose `Self` is `self_ty`.
pub(crate) fn decide_type_keyed<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    self_ty: &TyTemplate,
    iface: &TyTemplateInterface,
    method: &str,
) -> Decision<'db> {
    match frame_ty(lookup, self_ty, params) {
        // A union for `Self` (a generic callee copied in at `T?`) has no
        // value whose member a test could pick: the run-time lookup on the
        // type decides, as it does for a `Self` nothing here sees.
        Some(self_ty) => match decide_through(lookup, params, &self_ty, iface, method) {
            Decision::Split(_) => Decision::Stays,
            decision @ (Decision::Stays | Decision::Direct(_)) => decision,
        },
        None => Decision::Stays,
    }
}

/// [`decide_type_keyed`] for the class a value was found to be, at a call
/// that control may never reach: a test the call sits behind may rule the
/// class out (a `Fish` copied into `if (v is Walks) { v.walk() }`), and the
/// class then need not implement the interface. The call stays as it is
/// there.
pub(crate) fn decide_found_class<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    class: &TyTemplate,
    iface: &TyTemplateInterface,
    method: &str,
) -> Decision<'db> {
    let implemented = || {
        let class = frame_ty(lookup, class, params)?;
        let iface_name = lookup.resolve_type_def(iface.name)?;
        let iface_args = iface
            .generics
            .iter()
            .map(|arg| frame_ty(lookup, arg, params))
            .collect::<Option<Vec<_>>>()?;
        resolve_interface_method(
            lookup.db(),
            &class,
            &iface_name,
            &iface_args,
            &Name::new(method),
        )
    };
    if implemented().is_none() {
        return Decision::Stays;
    }
    decide_type_keyed(lookup, params, class, iface, method)
}

fn decide_through<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    params: &[ParamTy],
    receiver: &Ty<DeclName>,
    iface: &TyTemplateInterface,
    method: &str,
) -> Decision<'db> {
    let Some(iface_tn) = lookup.resolve_type_def(iface.name) else {
        return Decision::Stays;
    };
    let Some(iface_args) = iface
        .generics
        .iter()
        .map(|arg| frame_ty(lookup, arg, params))
        .collect::<Option<Vec<_>>>()
    else {
        return Decision::Stays;
    };
    decide(
        lookup.db(),
        params,
        receiver,
        &iface_tn,
        &iface_args,
        &Name::new(method),
    )
}

/// `template` as a type in a frame whose slots hold `params`, each slot read
/// as its type variable. `None` when it reads a slot past them (one a
/// `let type` binding adds while its block runs).
fn frame_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    template: &TyTemplate,
    params: &[ParamTy],
) -> Option<Ty<DeclName>> {
    let mut beyond = false;
    template.for_each_type_arg_ref(&mut |slot| beyond |= slot as usize >= params.len());
    if beyond {
        return None;
    }
    let resolved = lookup.resolve_template(template);
    let slots: Vec<DeclRuntimeTy> = params.iter().cloned().map(DeclRuntimeTy::TypeVar).collect();
    Some(Ty::from(resolved.substitute_symbolic(&slots)))
}

/// The declared type of what `operand` reads, when a declaration says: a
/// local's, the value in a local's cell, a tuple element, an array element
/// or map value, a class field declared without the class's type
/// parameters, or a constant's (a global's is its declared type). `None`
/// where no declaration says ([`place_ty`]) and for a function constant.
pub(crate) fn operand_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    declared: Declared<'_>,
    operand: &Operand,
) -> Option<DeclRuntimeTy> {
    let db = lookup.db();
    match operand {
        Operand::Copy(place) | Operand::Move(place) => place_ty(lookup, declared, place),
        Operand::Constant(constant) => match constant {
            Constant::Int(_) => Some(DeclRuntimeTy::Int),
            Constant::Bigint(_) => Some(DeclRuntimeTy::Bigint),
            Constant::Float(_) => Some(DeclRuntimeTy::Float),
            Constant::String(_) => Some(DeclRuntimeTy::String),
            Constant::Bool(_) => Some(DeclRuntimeTy::Bool),
            Constant::Null => Some(DeclRuntimeTy::Null),
            Constant::EnumVariant { enum_ref, .. } => {
                Some(DeclRuntimeTy::Enum(lookup.resolve_type_def(*enum_ref)?))
            }
            // A global's value has the type its declaration gives every
            // reader, in its own package's aliases.
            Constant::GlobalItem(global_id) => {
                let global = lookup.resolve_global(*global_id)?;
                let (ty, package) = match global {
                    baml_compiler2_hir::loc::DeclRef::Source(binding) => (
                        baml_compiler2_hir_ty::globals::global_value_type(db, binding)?,
                        binding.file(db).source_root(db),
                    ),
                    baml_compiler2_hir::loc::DeclRef::External(binding) => (
                        baml_compiler2_hir_ty::extern_loc::extern_let_row(db, binding)
                            .ty
                            .clone(),
                        binding.head(db).root(),
                    ),
                };
                Some(RuntimeLowering::of(db, package).convert(&ty))
            }
            Constant::OmittedArg
            | Constant::Function(_)
            | Constant::GenericFunction { .. }
            | Constant::GlobalInitializer(_) => None,
        },
    }
}

/// The declared type of `place` in a body with the declarations
/// `declared`: a local's, the value in a local's cell or behind a capture,
/// an array element or map value, a tuple element or a class field, with
/// the base's class arguments in place of the class's type parameters
/// (read through a base whose `null` was excluded before it). `None` for a
/// capture's cell itself, a capture whose type lowering did not know, and
/// anything reached through either.
pub(crate) fn place_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    declared: Declared<'_>,
    place: &Place,
) -> Option<DeclRuntimeTy> {
    use baml_compiler2_hir_ty::layout;
    let db = lookup.db();
    match place {
        Place::Local(local) | Place::Deref(CellId::Local(local)) => {
            Some(lookup.resolve_runtime_ty(&declared.locals[local.0].ty))
        }
        Place::Deref(CellId::Capture(capture)) => declared
            .captures
            .get(*capture)?
            .as_ref()
            .map(|ty| lookup.resolve_runtime_ty(ty)),
        Place::Capture(_) => None,
        Place::Index { base, .. } => {
            let element = |container: &DeclRuntimeTy| match container {
                DeclRuntimeTy::List(element) => Some((**element).clone()),
                DeclRuntimeTy::Map { value, .. } => Some((**value).clone()),
                DeclRuntimeTy::Uint8Array => Some(DeclRuntimeTy::Int),
                _ => None,
            };
            match place_ty(lookup, declared, base)? {
                DeclRuntimeTy::Union(containers) => {
                    let elements: Option<Vec<_>> = containers.iter().map(element).collect();
                    let facts = baml_compiler2_hir_ty::facts::Facts::new(db, lookup.root());
                    Some(crate::ir::union_of(&facts, elements?))
                }
                container => element(&container),
            }
        }
        Place::Field { base, field } => match place_ty(lookup, declared, base)?.strip_null() {
            DeclRuntimeTy::Tuple(elements) => elements.get(*field).cloned(),
            DeclRuntimeTy::Class(head, args) => {
                let class = layout::class_ref_of(db, &head)?;
                let (_, declared) = layout::class_fields(db, class).into_iter().nth(*field)?;
                let generics = layout::class_generic_params(db, class);
                let through_parameter = baml_type::contains_ty_where(
                    &declared,
                    &|ty| matches!(ty, Ty::TypeVar(param) if generics.contains(param)),
                );
                // A field's declaration may name an alias, which its package expands.
                let aliases = &crate::resolved_aliases_for_package(db, head.root()).0;
                if !through_parameter {
                    return baml_type::lower_to_runtime(&declared, aliases).ok();
                }
                if args.len() != generics.len() {
                    return None;
                }
                let bindings = baml_type::unify::bind_type_vars(
                    &generics,
                    &args.iter().map(Ty::from).collect::<Vec<_>>(),
                );
                baml_type::lower_to_runtime(
                    &baml_type::unify::substitute_ty(&declared, &bindings),
                    aliases,
                )
                .ok()
            }
            _ => None,
        },
    }
}

/// The type parameters the frame of `root` has a slot for, in slot order:
/// a function's (a lambda's frame is its enclosing function's), or none for
/// a global initializer.
pub(crate) fn frame_params(db: &dyn crate::Db, root: Option<FunctionLoc<'_>>) -> Vec<ParamTy> {
    root.map_or_else(Vec::new, |root| {
        baml_type::RuntimeGenericLayout::new(&baml_compiler2_hir_ty::lower::function_generic_frame(
            db, root,
        ))
        .params()
        .to_vec()
    })
}
