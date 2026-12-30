//! A function whose signature projects a type parameter (`T.Item` with
//! `T extends Source`), written once per implementation of the interface.
//!
//! Generators that type `T.Item` statically read the pool before
//! [`crate::without_projections`] erases it. A language with overloads
//! (Python's `.pyi`) writes one overload per [`ProjectionInstance`]; a
//! language with conditional types (TypeScript) reads the implementations
//! through [`projected_interface`] instead.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Function, Implementation, Interface, Name, Symbol, SymbolPool, Ty};

/// The function's signature with each projected type parameter replaced by
/// one implementation's type, and each projection by that implementation's
/// binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectionInstance {
    pub arg_tys: Vec<Ty>,
    pub return_ty: Ty,
    /// The type parameters this signature still has: the function's own
    /// that are not projected, then each chosen implementation's.
    pub generic_params: Vec<baml_base::Name>,
}

/// Each type parameter of `function` that a projection in its signature
/// reads, with the interface and the member, when every projection of that
/// parameter names one interface without generic arguments, and the pool
/// has its table. `None` when the signature has no projection or one this
/// module does not type (the generator keeps it `unknown`).
pub fn projected_params<'p>(
    pool: &'p SymbolPool,
    function: &Function,
) -> Option<BTreeMap<baml_base::Name, (&'p Interface, BTreeSet<baml_base::Name>)>> {
    let mut found: BTreeMap<baml_base::Name, (Name, BTreeSet<baml_base::Name>)> = BTreeMap::new();
    let mut typed = true;
    let mut visit = |ty: &Ty| {
        crate::visit_type(ty, &mut |node| {
            let Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } = node
            else {
                return;
            };
            let Ty::TypeVar(param) = base.as_ref() else {
                typed = false;
                return;
            };
            if !interface.generics.is_empty()
                || !interface.associated_types.is_empty()
                || !function.generic_params.iter().any(|p| p == param.name())
            {
                typed = false;
                return;
            }
            let entry = found
                .entry(param.name().clone())
                .or_insert_with(|| (interface.name.clone(), BTreeSet::new()));
            if entry.0 != interface.name {
                typed = false;
            }
            entry.1.insert(member.clone());
        });
    };
    for argument in &function.arguments {
        visit(&argument.ty);
    }
    visit(&function.return_type);
    if found.is_empty() || !typed {
        return None;
    }
    let mut out = BTreeMap::new();
    for (param, (interface, members)) in found {
        let Some(Symbol::Interface(table)) = pool.get(&interface) else {
            return None;
        };
        if table.implementations.is_empty() {
            return None;
        }
        out.insert(param, (table, members));
    }
    Some(out)
}

/// What `member` is for `implementation`: its binding, else the interface's
/// default.
pub fn binding_of<'p>(
    interface: &'p Interface,
    implementation: &'p Implementation,
    member: &baml_base::Name,
) -> Option<&'p Ty> {
    implementation
        .associated_types
        .iter()
        .find(|(name, _)| name == member)
        .map(|(_, ty)| ty)
        .or_else(|| {
            interface
                .associated_types
                .iter()
                .find(|assoc| &assoc.name == member)
                .and_then(|assoc| assoc.default.as_ref())
        })
}

/// `function`'s signature once per combination of implementations of its
/// projected type parameters, in the pool's implementation order. `None`
/// when [`projected_params`] is `None`, when a binding is missing, when an
/// implementation's own type parameter shares a name with one still in
/// the signature, or when there would be more than `limit` instances.
pub fn projection_instances(
    pool: &SymbolPool,
    function: &Function,
    limit: usize,
) -> Option<Vec<ProjectionInstance>> {
    let params = projected_params(pool, function)?;
    let total = params.values().try_fold(1usize, |n, (table, _)| {
        n.checked_mul(table.implementations.len())
    })?;
    if total > limit {
        return None;
    }
    // Each combination: one implementation per projected parameter.
    let mut combos: Vec<Vec<(&baml_base::Name, &Interface, &Implementation)>> = vec![Vec::new()];
    for (param, (table, _)) in &params {
        combos = combos
            .into_iter()
            .flat_map(|combo| {
                table.implementations.iter().map(move |implementation| {
                    let mut next = combo.clone();
                    next.push((param, *table, implementation));
                    next
                })
            })
            .collect();
    }
    let kept: Vec<baml_base::Name> = function
        .generic_params
        .iter()
        .filter(|p| !params.contains_key(*p))
        .cloned()
        .collect();
    let mut out = Vec::with_capacity(combos.len());
    for combo in combos {
        let mut generic_params = kept.clone();
        for (_, _, implementation) in &combo {
            for p in &implementation.generic_params {
                if generic_params.contains(p) {
                    return None;
                }
                generic_params.push(p.clone());
            }
        }
        let mut missing = false;
        let mut substitute = |ty: &Ty| -> Ty {
            fn walk(
                ty: &Ty,
                combo: &[(&baml_base::Name, &Interface, &Implementation)],
                missing: &mut bool,
            ) -> Ty {
                match ty {
                    Ty::AssociatedTypeProjection { base, member, .. } => {
                        if let Ty::TypeVar(p) = base.as_ref()
                            && let Some((_, table, implementation)) =
                                combo.iter().find(|(param, _, _)| *param == p.name())
                        {
                            return match binding_of(table, implementation, member) {
                                Some(binding) => binding.clone(),
                                None => {
                                    *missing = true;
                                    Ty::Unknown
                                }
                            };
                        }
                        ty.map_children(&mut |child| walk(child, combo, missing))
                    }
                    Ty::TypeVar(p) => combo
                        .iter()
                        .find(|(param, _, _)| *param == p.name())
                        .map_or_else(|| ty.clone(), |(_, _, imp)| imp.for_ty.clone()),
                    _ => ty.map_children(&mut |child| walk(child, combo, missing)),
                }
            }
            walk(ty, &combo, &mut missing)
                .projections_unknown()
                .canonicalize()
        };
        let arg_tys = function
            .arguments
            .iter()
            .map(|argument| substitute(&argument.ty))
            .collect();
        let return_ty = substitute(&function.return_type);
        if missing {
            return None;
        }
        out.push(ProjectionInstance {
            arg_tys,
            return_ty,
            generic_params,
        });
    }
    Some(out)
}
