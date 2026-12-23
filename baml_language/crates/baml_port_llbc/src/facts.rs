//! What a context reads the whole crate for, kept from one context to the
//! next: a function is read again only after it changes, and a name is made
//! again only for an item that is new.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
};

use charon_lib::ast::{FunDecl, FunDeclId, ItemId, TranslatedCrate, Ty, TypeDeclId, TypeVarId};
use rustc_hash::FxHashMap;

/// What every function gives for one question, and what they make together.
pub(crate) struct Fact<P, T> {
    state: Mutex<State<P, T>>,
}

struct State<P, T> {
    parts: FxHashMap<FunDeclId, Arc<P>>,
    all: Option<Arc<T>>,
}

impl<P, T> Default for Fact<P, T> {
    fn default() -> Self {
        let (parts, all) = (FxHashMap::default(), None);
        Fact {
            state: Mutex::new(State { parts, all }),
        }
    }
}

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<P, T> Fact<P, T> {
    /// What `all` makes of what `part` gives for each function of `k`, in
    /// their order. `part` reads nothing but its function, and what no
    /// function's body changes. Neither runs while this is locked, as they
    /// may ask for what another thread is making; a thread that asks
    /// meanwhile makes it itself, of the parts there are and those it finds
    /// missing.
    pub(crate) fn of(
        &self,
        k: &TranslatedCrate,
        part: impl Fn(&FunDecl) -> P,
        all: impl FnOnce(&mut dyn Iterator<Item = (&FunDecl, &P)>) -> T,
    ) -> Arc<T> {
        let mut parts = {
            let state = &*locked(&self.state);
            if let Some(all) = &state.all {
                return Arc::clone(all);
            }
            state.parts.clone()
        };
        let mut new = vec![];
        for d in &k.fun_decls {
            parts.entry(d.def_id).or_insert_with(|| {
                let part = Arc::new(part(d));
                new.push((d.def_id, Arc::clone(&part)));
                part
            });
        }
        let made = Arc::new(all(&mut k
            .fun_decls
            .iter()
            .map(|d| (d, &*parts[&d.def_id]))));
        let state = &mut *locked(&self.state);
        state.parts.extend(new);
        state.all = Some(Arc::clone(&made));
        made
    }

    fn forget(&self, changed: &[FunDeclId]) {
        let state = &mut *locked(&self.state);
        for f in changed {
            state.parts.remove(f);
        }
        state.all = None;
    }
}

/// The name of a group of items that would share it, with its namespace.
pub(crate) type GroupKey = (Vec<String>, String);

/// The names of the items of one scope.
#[derive(Clone, Default)]
pub(crate) struct Scope {
    /// The items that would have each name, in the order they are named in.
    pub groups: BTreeMap<GroupKey, Vec<ItemId>>,
    pub names: BTreeMap<ItemId, String>,
    /// The names of the items that share a group.
    pub given: BTreeSet<GroupKey>,
}

impl Scope {
    /// Whether an item of `ns` has `name`.
    pub(crate) fn has(&self, key: &GroupKey) -> bool {
        self.groups.get(key).is_some_and(|ids| ids.len() == 1) || self.given.contains(key)
    }

    /// Puts `id` in the group `key`: functions and types come before the
    /// other items of a group, and items of a kind in the order of their
    /// numbers.
    pub(crate) fn add(&mut self, key: GroupKey, id: ItemId) {
        let place = |id: &ItemId| match id {
            ItemId::Fun(f) => (0, f.index()),
            ItemId::Type(t) => (0, t.index()),
            ItemId::Global(g) => (1, g.index()),
            ItemId::TraitDecl(t) => (1, t.index()),
            ItemId::TraitImpl(i) => (2, i.index()),
        };
        let ids = self.groups.entry(key).or_default();
        let at = ids.partition_point(|other| place(other) < place(&id));
        ids.insert(at, id);
    }

    pub(crate) fn remove(&mut self, key: &GroupKey, id: ItemId) {
        if let Some(ids) = self.groups.get_mut(key) {
            ids.retain(|other| *other != id);
            if ids.is_empty() {
                self.groups.remove(key);
            }
        }
    }
}

/// The scopes there were, and what they were made of.
#[derive(Default)]
pub(crate) struct Names {
    pub types: Option<Arc<Scope>>,
    /// How many types there were when `types` was made.
    pub type_slots: usize,
    pub values: Option<Arc<Scope>>,
    /// How many functions there were when `values` was made, and whether
    /// nothing changed since.
    pub fun_slots: usize,
    pub values_hold: bool,
    /// The functions whose group depends on more than their declaration
    /// and the names of types.
    pub unsettled: Vec<FunDeclId>,
    /// The functions whose group has the name of each type or trait.
    pub named_for: FxHashMap<ItemId, Vec<FunDeclId>>,
    /// The group of each function that may move to another.
    pub groups: FxHashMap<FunDeclId, GroupKey>,
    /// The types and traits with another name than when `values` was made.
    pub renamed: Vec<ItemId>,
}

/// Type parameters of types: those that methods iterate over, and those
/// whose length methods read.
pub(crate) type Iterated = (Vec<(TypeDeclId, TypeVarId)>, Vec<(TypeDeclId, TypeVarId)>);

#[derive(Default)]
pub(crate) struct Facts {
    /// The boxes each function makes a trait object of, as the types of
    /// the object and of what is boxed.
    pub coercions: Fact<Vec<(Ty, Ty)>, crate::drops::Coercions>,
    /// See `Cx::changed`.
    pub changed: Fact<BTreeSet<TypeDeclId>, BTreeSet<TypeDeclId>>,
    /// The locals of each function that a `match` tells the variant of a
    /// `Cow` in, and the functions that return a flag (see `cows.rs`).
    pub flagged: Fact<Vec<usize>, BTreeSet<FunDeclId>>,
    pub iterated: Fact<Iterated, BTreeSet<(TypeDeclId, TypeVarId)>>,
    /// See `Cx::namespaced`. No copy of a function is of another crate.
    pub namespaced: OnceLock<bool>,
    names: Mutex<Names>,
}

impl Facts {
    /// Forgets what the functions `changed` gave, whose bodies did; there
    /// may be new functions and new types.
    pub(crate) fn forget(&self, changed: &[FunDeclId]) {
        self.coercions.forget(changed);
        self.changed.forget(changed);
        self.flagged.forget(changed);
        self.iterated.forget(changed);
        locked(&self.names).values_hold = false;
    }

    /// The scopes, which are another thread's until it has made them: what
    /// makes one asks for no other while it has this.
    pub(crate) fn names(&self) -> MutexGuard<'_, Names> {
        locked(&self.names)
    }
}
