//! How BAML holds local types that no handle can: what `boundary::compute`
//! asks for when only that keeps a call from crossing.

use std::collections::BTreeSet;

use charon_lib::ast::{FunDeclId, FunSource, TraitImplId, TranslatedCrate, Ty, TyKind, TypeDeclId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Convention {
    /// An iterator that borrows what it goes over is the list of its items.
    /// It then runs to the end when it is made, as nothing can change what it
    /// borrows until then.
    List(TypeDeclId),
    /// A type others only see as a `&'static T`, as `encoding_rs::Encoding`
    /// is: something returns one or holds one as a global, and nothing can
    /// change or clone it. What such a reference points to can matter (two
    /// may be equal only if they are the same), so a handle holds the
    /// reference itself.
    StaticRef(TypeDeclId),
}

impl Convention {
    /// The type it is for.
    pub(crate) fn of(self) -> TypeDeclId {
        match self {
            Convention::List(t) | Convention::StaticRef(t) => t,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Conventions {
    pub(crate) lists: BTreeSet<TypeDeclId>,
    pub(crate) static_refs: BTreeSet<TypeDeclId>,
}

impl Conventions {
    /// Adds those of `asked`, and says how many are new, with the functions
    /// that are local no more.
    pub(crate) fn extend(
        &mut self,
        k: &mut TranslatedCrate,
        asked: &BTreeSet<Convention>,
    ) -> (usize, Vec<FunDeclId>) {
        let mut lists = BTreeSet::new();
        let mut added = 0;
        for c in asked {
            added += usize::from(match c {
                Convention::List(t) => self.lists.insert(*t) && lists.insert(*t),
                Convention::StaticRef(t) => self.static_refs.insert(*t),
            });
        }
        (added, mark_lists(k, &lists))
    }
}

/// Makes the iterators `of` foreign ones: a list in BAML, with what `iter.rs`
/// maps for any other. Gives the functions that are local no more.
fn mark_lists(k: &mut TranslatedCrate, of: &BTreeSet<TypeDeclId>) -> Vec<FunDeclId> {
    let impls: BTreeSet<TraitImplId> = k
        .trait_impls
        .iter()
        .filter(|imp| {
            matches!(imp.impl_trait.generics.types.iter().next().map(Ty::kind),
                Some(TyKind::Adt(r)) if of.contains(&r.id))
        })
        .map(|imp| imp.def_id)
        .collect();
    for id in of {
        k.type_decls[*id].item_meta.is_local = false;
    }
    for id in &impls {
        k.trait_impls[*id].item_meta.is_local = false;
    }
    let mut fns = vec![];
    for d in &mut k.fun_decls {
        if matches!(&d.src, FunSource::TraitImpl { impl_ref, .. } if impls.contains(&impl_ref.id))
            && d.item_meta.is_local
        {
            d.item_meta.is_local = false;
            fns.push(d.def_id);
        }
    }
    fns
}
