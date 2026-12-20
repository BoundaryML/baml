//! Std functions that only call a trait's method: `into` and `try_into`, whose
//! impls for every type call `From::from` and `TryFrom::try_from`, and
//! `str::parse`, which calls `FromStr::from_str`. This makes each such call
//! the one it makes, so everything after sees which function converts.

use crate::cx::Cx;
use crate::names::name_key;
use charon_lib::ast::{
    AstVisitable, FnPtr, FnPtrKind, FunDecl, FunDeclId, GenericArgs, Region, TraitDeclId,
    TraitImplId, TraitMethodId, TraitRefKind, TranslatedCrate,
};
use std::collections::{BTreeMap, BTreeSet};

/// A trait, and the lifetime parameters of its one method.
#[derive(Clone, Copy)]
struct Target {
    id: TraitDeclId,
    lifetimes: usize,
}

/// The trait whose method each of these calls. A copy of a function is
/// called with no arguments that say which method, so the copies made
/// since are not missed.
#[derive(Default)]
pub(crate) struct Forwards {
    /// By the method of the impl.
    impls: BTreeMap<TraitImplId, Target>,
    functions: BTreeMap<FunDeclId, Target>,
}

pub(crate) fn resolve(k: &mut TranslatedCrate, forwards: &Forwards, within: &[FunDeclId]) {
    let within: BTreeSet<FunDeclId> = within.iter().copied().collect();
    crate::visit::each_body_mut(
        k,
        |d| within.contains(&d.def_id),
        |body| {
            body.body.dyn_visit_mut(|f: &mut FnPtr| {
                if let Some(to) = forwarded(f, forwards) {
                    *f = to;
                }
            });
        },
    );
}

impl Forwards {
    pub(crate) fn of(k: &TranslatedCrate) -> Self {
        forwards(&Cx::new(k))
    }
}

fn forwards(cx: &Cx) -> Forwards {
    let mut out = Forwards::default();
    let target = |key: &str| {
        let t =
            cx.k.trait_decls
                .iter()
                .find(|t| cx.item_key(t.def_id) == key)?;
        let method = t.methods.get(TraitMethodId::ZERO)?;
        Some(Target {
            id: t.def_id,
            lifetimes: method.params.regions.len(),
        })
    };
    for imp in cx.k.trait_impls.iter().filter(|i| !i.item_meta.is_local) {
        let to = match cx.item_key(imp.impl_trait.id).as_str() {
            "core::convert::Into" => "core::convert::From",
            "core::convert::TryInto" => "core::convert::TryFrom",
            _ => continue,
        };
        if let Some(to) = target(to) {
            out.impls.insert(imp.def_id, to);
            if let Some(m) = imp.methods.get(TraitMethodId::ZERO) {
                out.functions.insert(m.skip_binder.id, to);
            }
        }
    }
    if let Some(to) = target("core::str::traits::FromStr") {
        let parses = |d: &&FunDecl| name_key(cx, &d.item_meta.name) == "str::parse";
        let functions = cx.k.fun_decls.iter().filter(parses);
        out.functions.extend(functions.map(|d| (d.def_id, to)));
    }
    out
}

/// The method `f` calls.
fn forwarded(f: &FnPtr, forwards: &Forwards) -> Option<FnPtr> {
    // A direct call of an impl's method takes the arguments of the impl.
    let (to, generics) = match &*f.kind {
        FnPtrKind::Fun(id) => (forwards.functions.get(id)?, &f.generics),
        FnPtrKind::Trait(tref, _) => match &tref.kind {
            TraitRefKind::TraitImpl(iref) => (forwards.impls.get(&iref.id)?, &iref.generics),
            _ => return None,
        },
    };
    let mut clauses = generics.trait_refs.iter().map(|t| &t.0.skip_binder);
    let conversion = clauses.find(|t| t.trait_decl_ref.id == to.id)?;
    Some(FnPtr::new(
        FnPtrKind::Trait(conversion.clone(), TraitMethodId::ZERO),
        GenericArgs {
            regions: std::iter::repeat_n(Region::Erased, to.lifetimes).collect(),
            ..GenericArgs::empty()
        },
    ))
}
