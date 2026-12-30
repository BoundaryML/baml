//! Pure walks over `Ty<N>`: which type variables a type holds, substitution
//! and erasure.
//!
//! Anything needing the compiler database or `TypeExpr` stays compiler-side.

use baml_type::{Head, ParamTy, Ty};
pub use baml_type::{
    contains_ty_where,
    unify::{bind_type_vars, normalize_union_members, substitute_ty},
};

/// Check if a type contains any `Ty::TypeVar` anywhere in its structure.
pub fn contains_typevar<N: Head>(ty: &Ty<N>) -> bool {
    contains_ty_where(ty, &|t| matches!(t, Ty::TypeVar(_)))
}

/// Returns `true` if `ty` contains any type variable for which `pred` returns
/// `true`. A general form of [`contains_typevar`] used by call validation to
/// distinguish *rigid* type variables (the pinned `Self`, caller-scope generic
/// params) — which must be checked — from genuinely-uninferred ones (callee
/// generics, free inference/effect vars) — which are deferred.
pub fn contains_typevar_where<N: Head>(ty: &Ty<N>, pred: &dyn Fn(&ParamTy) -> bool) -> bool {
    contains_ty_where(ty, &|t| matches!(t, Ty::TypeVar(param) if pred(param)))
}

/// Replace selected type variables with `unknown` for runtime-facing metadata.
///
/// Bounded generic parameters are compile-time evidence, not concrete runtime
/// type tags. MIR and bytecode metadata both need the same erasure behavior, so
/// keep the recursive shape walk here beside the other generic utilities.
pub fn erase_typevars_matching<N: Head>(
    ty: &Ty<N>,
    should_erase: &impl Fn(&ParamTy) -> bool,
) -> Ty<N> {
    if !contains_typevar(ty) {
        return ty.clone();
    }

    match ty {
        Ty::TypeVar(name) if should_erase(name) => Ty::Unknown,
        // Not left to `map_children`: `map_tys` also puts the pins in name order.
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(erase_typevars_matching(base, should_erase)),
            interface: Box::new(interface.map_tys(|t| erase_typevars_matching(t, should_erase))),
            member: member.clone(),
        },
        // A union keeps its members as written, `unknown` beside the rest.
        _ => ty.map_children(&mut |child| erase_typevars_matching(child, should_erase)),
    }
}
