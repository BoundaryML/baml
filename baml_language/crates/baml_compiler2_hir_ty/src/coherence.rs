use std::cell::OnceCell;

use baml_base::{Name, Span};
pub use baml_type::unify::Overlap;
use baml_type::{
    DeclName, FunctionParamTy, ParamTy, RealizedTy, Ty,
    interned::{ClosedInterface, InferInterface},
    normalize::TypeContext as _,
    unify::{
        AliasEquivCtx, EnumVariants, TupleElements, TypeBindings, chase_var,
        contains_bound_typevar, nf, substitute_ty, unify_into, var_under_union_with_aliases,
    },
};

use crate::{
    impls::{ImplFacts, package_impl_locs},
    interfaces::{
        ImplData, enum_variant_names, impl_data, impl_data_source_map, interface_loc_qtn,
        normalized_alias_map,
    },
};

fn overlap_violation(overlap: Overlap) -> Option<bool> {
    match overlap {
        Overlap::No => None,
        Overlap::Yes => Some(false),
        Overlap::Unknown => Some(true),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoherenceViolation {
    pub primary: Span,
    pub secondary: Span,
    pub indeterminate: bool,
}

#[salsa::tracked(returns(ref))]
pub fn package_coherence_diagnostics(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<CoherenceViolation> {
    let mut own = package_impls_with_spans(db, pkg_id);
    if own.is_empty() {
        return Vec::new();
    }
    own.sort_by_key(|p| {
        (
            p.span.file_id.as_u32(),
            u32::from(p.span.range.start()),
            u32::from(p.span.range.end()),
        )
    });
    let deps = baml_compiler2_hir::package::package_dependency_closure(db, pkg_id);

    let aliases = normalized_alias_map(db, pkg_id);

    let dep_impls: Vec<PreparedImpl> = deps
        .iter()
        .flat_map(|dep| package_impls_with_spans(db, *dep))
        .collect();

    let mut violations = Vec::new();
    for (i, own_impl) in own.iter().enumerate() {
        for other in &own[i + 1..] {
            if let Some(indeterminate) =
                overlap_violation(impls_conflict(db, pkg_id, own_impl, other, aliases))
            {
                violations.push(CoherenceViolation {
                    primary: other.span,
                    secondary: own_impl.span,
                    indeterminate,
                });
            }
        }
        for dep in &dep_impls {
            if let Some(indeterminate) =
                overlap_violation(impls_conflict(db, pkg_id, own_impl, dep, aliases))
            {
                violations.push(CoherenceViolation {
                    primary: own_impl.span,
                    secondary: dep.span,
                    indeterminate,
                });
            }
        }
    }
    violations
}

fn package_impls_with_spans(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<PreparedImpl<'_>> {
    package_impl_locs(db, pkg_id)
        .iter()
        .filter_map(|&loc| {
            let data = impl_data(db, loc).as_ref().ok()?;
            let span = impl_data_source_map(db, loc).impl_span;
            Some(PreparedImpl {
                data,
                span,
                interface: interface_loc_qtn(db, data.interface),
                loc,
                valid_subject: OnceCell::new(),
            })
        })
        .collect()
}

struct PreparedImpl<'db> {
    data: &'db ImplData<'db>,
    span: Span,
    interface: Option<DeclName>,
    loc: baml_compiler2_hir::loc::ImplLoc<'db>,
    valid_subject: OnceCell<bool>,
}

impl<'db> PreparedImpl<'db> {
    fn valid_subject(&self, db: &'db dyn baml_compiler2_hir::Db) -> bool {
        *self.valid_subject.get_or_init(|| {
            matches!(
                crate::impls::impl_facts(db, self.loc),
                crate::impls::ImplHeaderResolution::Resolved(_)
            )
        })
    }
}

fn impls_conflict<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    a: &PreparedImpl<'db>,
    b: &PreparedImpl<'db>,
    aliases: &crate::interfaces::NormalizedAliasMap,
) -> Overlap {
    let (Some(a_qtn), Some(b_qtn)) = (&a.interface, &b.interface) else {
        return Overlap::No;
    };
    if a_qtn != b_qtn {
        return Overlap::No;
    }
    if !a.valid_subject(db) || !b.valid_subject(db) {
        return Overlap::No;
    }
    let alias_ctx = AliasEquivCtx {
        aliases,
        lang: baml_compiler2_hir::package::lang_roots(db),
        tuple_elements: TupleElements::StopAtDisjoint,
    };
    impls_overlap(
        &a.data.subject(),
        &b.data.subject(),
        &alias_ctx,
        &|qtn: &DeclName| enum_variant_names(db, qtn),
        |witness, bound, param_witnesses| {
            let bound = bound.map_tys(|t| substitute_ty(t, param_witnesses));
            if !bound.tys().all(|t| RealizedTy::try_from(t).is_ok()) {
                return Overlap::Yes;
            }
            match crate::interfaces::lookup_implements_block(db, pkg_id, witness, &bound, aliases) {
                crate::interfaces::ImplLookup::Found(_) => Overlap::Yes,
                crate::interfaces::ImplLookup::NotFound => Overlap::No,
                crate::interfaces::ImplLookup::Exhausted => Overlap::Unknown,
            }
        },
    )
}

struct ImplSubject<'a, B> {
    generic_params: &'a [(ParamTy, Vec<B>)],
    for_ty: &'a Ty,
    args: &'a [Ty],
}

impl ImplData<'_> {
    fn subject(&self) -> ImplSubject<'_, baml_type::Interface> {
        ImplSubject {
            generic_params: &self.generic_params,
            for_ty: &self.for_ty_pattern,
            args: &self.interface_args,
        }
    }
}

pub fn source_mounted_impl_conflict(
    db: &dyn baml_compiler2_hir::Db,
    source_package: baml_base::SourceRoot,
    source: &ImplFacts<'_>,
    mounted: &crate::package_interface::ExportedImpl,
) -> Overlap {
    let mounted = crate::impls::exported_impl_facts(mounted);
    if source.interface.name != mounted.interface.name {
        return Overlap::No;
    }
    let (a_for, a_iface) = (
        source.for_ty_pattern.to_plain(),
        source.interface.to_plain(),
    );
    let (b_for, b_iface) = (
        mounted.for_ty_pattern.to_plain(),
        mounted.interface.to_plain(),
    );
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    impls_overlap(
        &ImplSubject {
            generic_params: &source.generic_params,
            for_ty: &a_for,
            args: &a_iface.generics,
        },
        &ImplSubject {
            generic_params: &mounted.generic_params,
            for_ty: &b_for,
            args: &b_iface.generics,
        },
        &AliasEquivCtx {
            aliases: normalized_alias_map(db, source_package),
            lang: baml_compiler2_hir::package::lang_roots(db),
            tuple_elements: TupleElements::All,
        },
        &|qtn: &DeclName| facts.enum_variants(qtn),
        |witness, bound: &ClosedInterface, param_witnesses| {
            let bound = bound
                .to_plain()
                .map_tys(|t| substitute_plain(t, param_witnesses));
            if !bound.tys().all(|t| RealizedTy::try_from(t).is_ok()) {
                return Overlap::Yes;
            }
            match crate::impls::resolve_impl_checked(
                db,
                &crate::impls::interned_ty(witness),
                &InferInterface::from_constraint(&bound),
            ) {
                crate::impls::ImplResolution::Resolved(_) => Overlap::Yes,
                crate::impls::ImplResolution::NotFound => Overlap::No,
                crate::impls::ImplResolution::Exhausted => Overlap::Unknown,
            }
        },
    )
}

fn impls_overlap<B>(
    a: &ImplSubject<'_, B>,
    b: &ImplSubject<'_, B>,
    aliases: &AliasEquivCtx<'_>,
    enum_variants: EnumVariants,
    check_bound: impl Fn(&Ty, &B, &TypeBindings) -> Overlap,
) -> Overlap {
    let (a_for, a_args) = renamed_subject(a, 'a', enum_variants);
    let (b_for, b_args) = renamed_subject(b, 'b', enum_variants);
    if a_args.len() != b_args.len() {
        return Overlap::No;
    }
    let mut vars: Vec<ParamTy> =
        Vec::with_capacity(a.generic_params.len() + b.generic_params.len());
    vars.extend((0..a.generic_params.len()).map(|i| renamed_var('a', i)));
    vars.extend((0..b.generic_params.len()).map(|i| renamed_var('b', i)));

    let mut bindings = TypeBindings::default();
    let mut result = unify_into(&a_for, &b_for, &vars, aliases, &mut bindings);
    if result == Overlap::No {
        return Overlap::No;
    }
    for (x, y) in a_args.iter().zip(b_args.iter()) {
        match unify_into(x, y, &vars, aliases, &mut bindings) {
            Overlap::No => return Overlap::No,
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::Yes => {}
        }
    }

    let a_subject: Vec<&Ty> = std::iter::once(&a_for).chain(a_args.iter()).collect();
    let b_subject: Vec<&Ty> = std::iter::once(&b_for).chain(b_args.iter()).collect();
    for outcome in [
        bounds_hold_at_common_instance(a, 'a', &vars, &bindings, &a_subject, aliases, &check_bound),
        bounds_hold_at_common_instance(b, 'b', &vars, &bindings, &b_subject, aliases, &check_bound),
    ] {
        match outcome {
            Overlap::No => return Overlap::No,
            Overlap::Unknown => result = Overlap::Unknown,
            Overlap::Yes => {}
        }
    }
    result
}

fn bounds_hold_at_common_instance<B>(
    side: &ImplSubject<'_, B>,
    prefix: char,
    vars: &[ParamTy],
    bindings: &TypeBindings,
    subject: &[&Ty],
    aliases: &AliasEquivCtx<'_>,
    check_bound: &impl Fn(&Ty, &B, &TypeBindings) -> Overlap,
) -> Overlap {
    let param_witnesses: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(j, (param, _))| {
            (
                param.clone(),
                chase_var(&Ty::TypeVar(renamed_var(prefix, j)), vars, bindings),
            )
        })
        .collect();

    let mut outcome = Overlap::Yes;
    for (i, (param, bounds)) in side.generic_params.iter().enumerate() {
        if bounds.is_empty() {
            continue;
        }
        let var_i = renamed_var(prefix, i);
        if subject
            .iter()
            .any(|t| var_under_union_with_aliases(&var_i, t, aliases))
        {
            continue;
        }
        let witness = &param_witnesses[param];
        if contains_bound_typevar(witness, vars) || RealizedTy::try_from(witness).is_err() {
            continue;
        }
        for bound in bounds {
            match check_bound(witness, bound, &param_witnesses) {
                Overlap::No => return Overlap::No,
                Overlap::Unknown => outcome = Overlap::Unknown,
                Overlap::Yes => {}
            }
        }
    }
    outcome
}

fn renamed_var(prefix: char, idx: usize) -> ParamTy {
    ParamTy::new(
        u32::try_from(idx).expect("coherence variable index fits in u32"),
        Name::new(format!("__coherence_{prefix}_{idx}")),
    )
}

fn renamed_subject<B>(
    side: &ImplSubject<'_, B>,
    prefix: char,
    enum_variants: EnumVariants,
) -> (Ty, Vec<Ty>) {
    let rename: TypeBindings = side
        .generic_params
        .iter()
        .enumerate()
        .map(|(i, (param, _bounds))| (param.clone(), Ty::TypeVar(renamed_var(prefix, i))))
        .collect();
    let for_ty = nf(&substitute_ty(side.for_ty, &rename), enum_variants);
    let args = side
        .args
        .iter()
        .map(|arg| nf(&substitute_ty(arg, &rename), enum_variants))
        .collect();
    (for_ty, args)
}

fn substitute_plain(ty: &Ty, bindings: &TypeBindings) -> Ty {
    match ty {
        Ty::TypeVar(param) => bindings.get(param).cloned().unwrap_or_else(|| ty.clone()),
        Ty::Union(members) => Ty::Union(
            members
                .iter()
                .map(|m| substitute_plain(m, bindings))
                .collect(),
        ),
        Ty::Tuple(elements) => Ty::Tuple(
            elements
                .iter()
                .map(|e| substitute_plain(e, bindings))
                .collect(),
        ),
        Ty::Class(name, args) => Ty::Class(
            name.clone(),
            args.iter().map(|a| substitute_plain(a, bindings)).collect(),
        ),
        Ty::GenericTypeAlias(name, args) => Ty::GenericTypeAlias(
            name.clone(),
            args.iter().map(|a| substitute_plain(a, bindings)).collect(),
        ),
        Ty::Interface(name, args, assoc) => Ty::Interface(
            name.clone(),
            args.iter().map(|a| substitute_plain(a, bindings)).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.clone(), substitute_plain(t, bindings)))
                .collect(),
        ),
        Ty::List(inner) => Ty::List(Box::new(substitute_plain(inner, bindings))),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(substitute_plain(key, bindings)),
            value: Box::new(substitute_plain(value, bindings)),
        },
        Ty::Future(value, error) => Ty::Future(
            Box::new(substitute_plain(value, bindings)),
            Box::new(substitute_plain(error, bindings)),
        ),
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(substitute_plain(base, bindings)),
            interface: Box::new(interface.map_tys(|t| substitute_plain(t, bindings))),
            member: member.clone(),
        },
        Ty::Function {
            params,
            ret,
            throws,
        } => Ty::Function {
            params: params
                .iter()
                .map(|p| FunctionParamTy {
                    name: p.name.clone(),
                    ty: substitute_plain(&p.ty, bindings),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(substitute_plain(ret, bindings)),
            throws: Box::new(substitute_plain(throws, bindings)),
        },
        _ => ty.clone(),
    }
}
