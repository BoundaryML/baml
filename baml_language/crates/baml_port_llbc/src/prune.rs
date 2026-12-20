//! Keeps what the crates the port is of reach. Each crate they depend on is
//! translated whole, and most of it is code nothing here calls: dropping it
//! before anything else looks at the crate saves the time and the memory
//! every later step would spend on it.
//!
//! Most of that is the bodies of functions, and reading them into the merged
//! crate only to drop them is most of what a port's memory goes to. So before
//! the merge each crate tells what its items mention ([`Outline`]), and the
//! bodies that all of those put together say cannot be reached are left out
//! of what the merge reads ([`may_reach`]). That is a guess, made before the
//! merge decides which items of two crates are the same: [`to_roots`] is
//! what decides, on the merged crate.

use crate::visit::VisitOnce;
use charon_lib::ast::{
    AstVisitable, FunDeclId, GlobalDeclId, HashConsed, ItemId, PathElem, TraitDeclId, TraitImplId,
    TranslatedCrate, TypeDeclId, VisitAst, WithCachedTypeInfo,
};
use charon_lib::ast::{TraitImpl, TraitRef};
use charon_lib::formatter::IntoFormatter;
use charon_lib::pretty::Pretty;
use charon_lib::utils::hash_cons::HashConsable;
use derive_generic_visitor::Visitor;
use rustc_hash::{FxHashMap, FxHashSet, FxHasher};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::convert::Infallible;
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;

/// The traits whose impls the language uses without naming them: drop glue,
/// copies, and what may cross threads.
const IMPLICIT: [&str; 4] = [
    "core::ops::drop::Drop",
    "core::marker::Copy",
    "core::marker::Send",
    "core::marker::Sync",
];

/// Leaves out of `k` what no item of the crates `roots` reaches. An
/// implementation is reached once its trait and every type it names are,
/// or, for a trait of [`IMPLICIT`], once those types are.
pub(crate) fn to_roots(k: &mut TranslatedCrate, roots: &BTreeSet<String>) {
    let kept = reached(k, roots);
    let gone: Vec<ItemId> = k
        .all_items_with_ids()
        .map(|(id, _)| id)
        .filter(|id| !kept.contains(id))
        .collect();
    for id in gone {
        match id {
            ItemId::Type(id) => {
                k.type_decls.remove(id);
            }
            ItemId::Fun(id) => {
                k.fun_decls.remove(id);
            }
            ItemId::Global(id) => {
                k.global_decls.remove(id);
            }
            ItemId::TraitDecl(id) => {
                k.trait_decls.remove(id);
                k.assoc_item_names.remove(id);
            }
            ItemId::TraitImpl(id) => {
                k.trait_impls.remove(id);
            }
        }
    }
    k.item_names.retain(|id, _| kept.contains(id));
    k.short_names.retain(|id, _| kept.contains(id));
}

/// Collects the items that what it visits mentions. Equal types are one
/// shared value, and so are equal trait proofs: the items one mentions are
/// collected the first time it is met, in whichever item that is.
#[derive(Visitor)]
struct Uses {
    found: Vec<ItemId>,
    /// The addresses of the shared values already visited.
    seen: FxHashSet<usize>,
}

impl VisitAst for Uses {
    fn enter_type_decl_id(&mut self, id: &TypeDeclId) {
        self.found.push(ItemId::Type(*id));
    }
    fn enter_fun_decl_id(&mut self, id: &FunDeclId) {
        self.found.push(ItemId::Fun(*id));
    }
    fn enter_global_decl_id(&mut self, id: &GlobalDeclId) {
        self.found.push(ItemId::Global(*id));
    }
    fn enter_trait_decl_id(&mut self, id: &TraitDeclId) {
        self.found.push(ItemId::TraitDecl(*id));
    }
    fn enter_trait_impl_id(&mut self, id: &TraitImplId) {
        self.found.push(ItemId::TraitImpl(*id));
    }
    fn visit_with_cached_type_info<X: AstVisitable + HashConsable>(
        &mut self,
        x: &HashConsed<WithCachedTypeInfo<X>>,
    ) -> ControlFlow<Infallible> {
        if self.seen.insert(std::ptr::from_ref(x.inner()) as usize) {
            self.visit_inner(x)
        } else {
            ControlFlow::Continue(())
        }
    }
}

/// Collects the types that an impl's header names outside of the proofs of
/// bounds, which are the ones it names whichever bounds turn out unused.
#[derive(Visitor, Default)]
struct NamedTypes(Vec<TypeDeclId>);

impl VisitAst for NamedTypes {
    fn enter_type_decl_id(&mut self, id: &TypeDeclId) {
        self.0.push(*id);
    }
    fn visit_trait_ref(&mut self, _: &TraitRef) -> ControlFlow<Infallible> {
        ControlFlow::Continue(())
    }
}

/// What the items of one crate mention, read alone. Items are numbered as
/// [`items`] lists them.
#[derive(Serialize, Deserialize)]
pub(crate) struct Outline {
    /// For each item a number that the item has in every crate that has it:
    /// two crates number one item differently, and name it the same.
    keys: Vec<u64>,
    /// The items of the crates the port is of.
    roots: Vec<u32>,
    /// The items each item mentions.
    uses: Vec<Vec<u32>>,
    /// Each impl with its trait and the types its header names.
    impls: Vec<(u32, u32, Vec<u32>)>,
    /// The traits of [`IMPLICIT`].
    implicit: Vec<u32>,
}

/// The items of `k`, named or declared, in an order that only depends on `k`.
fn items(k: &TranslatedCrate) -> Vec<ItemId> {
    let named = k.item_names.keys().copied();
    let unnamed = k.all_items_with_ids().map(|(id, _)| id);
    named
        .chain(unnamed.filter(|id| !k.item_names.contains_key(id)))
        .collect()
}

/// What the items of `k` mention; `roots` are the crates the port is of.
/// Short names differ from crate to crate, so `k` must have none.
pub(crate) fn outline(k: &TranslatedCrate, roots: &BTreeSet<String>) -> Outline {
    assert!(
        k.short_names.is_empty(),
        "short names are not the same in every crate"
    );
    let items = items(k);
    let number: FxHashMap<ItemId, u32> = (0u32..).zip(&items).map(|(n, id)| (*id, n)).collect();
    let fmt = k.into_fmt();
    let key = |id: &ItemId| {
        let mut hasher = FxHasher::default();
        std::mem::discriminant(id).hash(&mut hasher);
        match k.item_names.get(id) {
            Some(name) => name.to_string_with_ctx(&fmt).hash(&mut hasher),
            // Nothing tells that it is an item of another crate too.
            None => (&k.crate_name, id).hash(&mut hasher),
        }
        hasher.finish()
    };
    let of_root = |id: &ItemId| {
        matches!(k.item_names.get(id).and_then(|n| n.first()),
            Some(PathElem::Ident(krate, _)) if roots.contains(krate.as_str()))
    };
    let entry = k.entry_point.as_ref().map(|f| ItemId::Fun(f.id));
    let numbered = |ids: &mut dyn Iterator<Item = ItemId>| -> Vec<u32> {
        let mut numbers: Vec<u32> = ids.filter_map(|id| number.get(&id).copied()).collect();
        numbers.sort_unstable();
        numbers.dedup();
        numbers
    };
    let mut uses = Uses {
        found: vec![],
        seen: FxHashSet::default(),
    };
    let mut used = |id: &ItemId| {
        uses.seen.clear();
        let ControlFlow::Continue(()) = match k.get_item(*id) {
            Some(item) => item.drive(&mut uses),
            None => k
                .item_names
                .get(id)
                .map_or(ControlFlow::Continue(()), |n| n.drive(&mut uses)),
        };
        numbered(&mut uses.found.drain(..))
    };
    let header = |imp: &TraitImpl| {
        let mut types = NamedTypes::default();
        let ControlFlow::Continue(()) = imp.impl_trait.drive(&mut types);
        let named = numbered(&mut types.0.into_iter().map(ItemId::Type));
        let of = number.get(&ItemId::TraitDecl(imp.impl_trait.id));
        (number[&ItemId::TraitImpl(imp.def_id)], of.copied(), named)
    };
    let headers: Vec<_> = k.trait_impls.iter().map(header).collect();
    let implicit = |id: &&ItemId| {
        matches!(id, ItemId::TraitDecl(_)) && IMPLICIT.contains(&path(k, **id).as_str())
    };
    Outline {
        keys: items.iter().map(key).collect(),
        // An impl of a trait this crate does not know is not left out.
        roots: numbered(
            &mut (items.iter().copied().filter(of_root).chain(entry)).chain(
                (headers.iter().filter(|(_, of, _)| of.is_none()))
                    .map(|(imp, _, _)| items[*imp as usize]),
            ),
        ),
        uses: items.iter().map(&mut used).collect(),
        impls: (headers.iter())
            .filter_map(|(imp, of, named)| Some((*imp, (*of)?, named.clone())))
            .collect(),
        implicit: numbered(&mut items.iter().filter(implicit).copied()),
    }
}

/// The items that the items of the crate `k` is the translation of mention.
pub(crate) fn mentioned_by_own(k: &TranslatedCrate) -> FxHashSet<ItemId> {
    let mut uses = Uses {
        found: vec![],
        seen: FxHashSet::default(),
    };
    for item in k.all_items().filter(|item| item.item_meta().is_local) {
        let ControlFlow::Continue(()) = item.drive(&mut uses);
    }
    uses.found.into_iter().collect()
}

/// For each crate, the items the roots may reach: all those [`to_roots`] will
/// keep of the merged crate, when the items the merge finds to be one have one
/// key, and then some. An impl is reached with its trait and the types its
/// header names whichever bounds are unused, since `to_roots` looks at it
/// after the unused ones are gone.
pub(crate) fn may_reach(outlines: &[Outline]) -> Vec<Vec<u32>> {
    let mut with_key: FxHashMap<u64, Vec<(usize, u32)>> = FxHashMap::default();
    for (krate, outline) in outlines.iter().enumerate() {
        for (n, key) in (0u32..).zip(&outline.keys) {
            with_key.entry(*key).or_default().push((krate, n));
        }
    }
    let key = |krate: usize, n: u32| outlines[krate].keys[n as usize];
    let mut implicit: FxHashSet<u64> = FxHashSet::default();
    let mut work: Vec<u64> = vec![];
    for (krate, outline) in outlines.iter().enumerate() {
        implicit.extend(outline.implicit.iter().map(|n| key(krate, *n)));
        work.extend(outline.roots.iter().map(|n| key(krate, *n)));
    }
    let mut reached: FxHashSet<u64> = FxHashSet::default();
    loop {
        while let Some(k) = work.pop() {
            if !reached.insert(k) {
                continue;
            }
            for &(krate, n) in &with_key[&k] {
                let used = outlines[krate].uses[n as usize]
                    .iter()
                    .map(|u| key(krate, *u));
                work.extend(used.filter(|u| !reached.contains(u)));
            }
        }
        for (krate, outline) in outlines.iter().enumerate() {
            let is = |n: &u32| reached.contains(&key(krate, *n));
            let now = (outline.impls.iter())
                .filter(|(imp, of, named)| {
                    !is(imp)
                        && (is(of) || implicit.contains(&key(krate, *of)))
                        && named.iter().all(is)
                })
                .map(|(imp, _, _)| key(krate, *imp));
            work.extend(now);
        }
        if work.is_empty() {
            break;
        }
    }
    let of = |outline: &Outline| -> Vec<u32> {
        let all = (0u32..).zip(&outline.keys);
        all.filter(|(_, k)| reached.contains(k))
            .map(|(n, _)| n)
            .collect()
    };
    outlines.iter().map(of).collect()
}

/// The functions of `k` that are not among `reached`, the items of `k` that
/// [`may_reach`] found for it.
pub(crate) fn unreached(k: &TranslatedCrate, reached: &[u32]) -> Vec<FunDeclId> {
    let reached: FxHashSet<u32> = reached.iter().copied().collect();
    let all = (0u32..).zip(items(k));
    all.filter(|(n, _)| !reached.contains(n))
        .filter_map(|(_, id)| id.as_fun().copied())
        .collect()
}

fn reached(k: &TranslatedCrate, roots: &BTreeSet<String>) -> HashSet<ItemId> {
    let of_root = |id: &ItemId| {
        matches!(k.item_names.get(id).and_then(|n| n.first()),
            Some(PathElem::Ident(krate, _)) if roots.contains(krate.as_str()))
    };
    let mut kept: HashSet<ItemId> = HashSet::new();
    let mut work: Vec<ItemId> = k
        .all_items_with_ids()
        .map(|(id, _)| id)
        .filter(of_root)
        .chain(k.entry_point.iter().map(|f| ItemId::Fun(f.id)))
        .collect();
    let implicit: HashSet<TraitDeclId> = k
        .trait_decls
        .iter()
        .filter(|d| IMPLICIT.contains(&path(k, ItemId::TraitDecl(d.def_id)).as_str()))
        .map(|d| d.def_id)
        .collect();
    let impls: Vec<(TraitImplId, TraitDeclId, Vec<TypeDeclId>)> = k
        .trait_impls
        .iter()
        .map(|imp| {
            let mut types = vec![];
            imp.impl_trait.visit_once(|t: &TypeDeclId| types.push(*t));
            (imp.def_id, imp.impl_trait.id, types)
        })
        .collect();
    let mut uses = Uses {
        found: vec![],
        seen: FxHashSet::default(),
    };
    loop {
        while let Some(id) = work.pop() {
            if !kept.insert(id) {
                continue;
            }
            let Some(item) = k.get_item(id) else {
                continue;
            };
            let ControlFlow::Continue(()) = item.drive(&mut uses);
            work.extend(uses.found.drain(..).filter(|u| !kept.contains(u)));
        }
        let types_kept =
            |types: &[TypeDeclId]| types.iter().all(|t| kept.contains(&ItemId::Type(*t)));
        work.extend(
            impls
                .iter()
                .filter(|(imp, _, _)| !kept.contains(&ItemId::TraitImpl(*imp)))
                .filter(|(_, tr, types)| {
                    types_kept(types)
                        && (implicit.contains(tr) || kept.contains(&ItemId::TraitDecl(*tr)))
                })
                .map(|(imp, _, _)| ItemId::TraitImpl(*imp)),
        );
        if work.is_empty() {
            return kept;
        }
    }
}

/// The identifiers of the path of `id`, as `core::ops::drop::Drop`.
fn path(k: &TranslatedCrate, id: ItemId) -> String {
    let Some(name) = k.item_names.get(&id) else {
        return String::new();
    };
    let idents = name.elems().filter_map(|e| match e {
        PathElem::Ident(s, _) => Some(s.as_str()),
        _ => None,
    });
    idents.collect::<Vec<_>>().join("::")
}
