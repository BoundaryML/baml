use std::hash::{Hash, Hasher};

use baml_type::{Name, StructuralInterface};
use bex_vm_types::{HeapPtr, RealizedTy, RootVisitor, TypeHead};
use indexmap::{Equivalent, IndexMap};
use rustc_hash::FxBuildHasher;

const CAPACITY: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct World {
    pub(crate) root: HeapPtr,
    pub(crate) additional: Option<HeapPtr>,
    pub(crate) lexical: HeapPtr,
}

#[derive(Debug, PartialEq, Hash)]
pub(crate) struct Query<'a> {
    pub(crate) world: World,
    pub(crate) self_ty: &'a RealizedTy,
    pub(crate) interface: TypeHead,
    pub(crate) args: &'a [RealizedTy],
    pub(crate) assoc: &'a [(Name, RealizedTy)],
}

impl Query<'_> {
    fn to_key(&self) -> Key {
        Key {
            world: self.world,
            self_ty: self.self_ty.clone(),
            interface: self.interface,
            args: self.args.into(),
            assoc: self.assoc.into(),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Key {
    world: World,
    self_ty: RealizedTy,
    interface: TypeHead,
    args: Box<[RealizedTy]>,
    assoc: Box<[(Name, RealizedTy)]>,
}

impl Key {
    fn as_query(&self) -> Query<'_> {
        Query {
            world: self.world,
            self_ty: &self.self_ty,
            interface: self.interface,
            args: &self.args,
            assoc: &self.assoc,
        }
    }

    fn forward(&mut self, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
        let mut live = follow(&mut self.world.root);
        live &= follow(&mut self.world.lexical);
        if let Some(additional) = &mut self.world.additional {
            live &= follow(additional);
        }
        live &= forward_head(&mut self.interface, follow);
        live &= forward_ty(&mut self.self_ty, follow);
        for arg in &mut self.args {
            live &= forward_ty(arg, follow);
        }
        for (_, ty) in &mut self.assoc {
            live &= forward_ty(ty, follow);
        }
        live
    }
}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.as_query().hash(state);
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.as_query() == other.as_query()
    }
}

impl Eq for Key {}

impl Equivalent<Key> for Query<'_> {
    fn equivalent(&self, key: &Key) -> bool {
        *self == key.as_query()
    }
}

pub(crate) type Entries<V> = IndexMap<Key, V, FxBuildHasher>;

#[derive(Clone, Debug)]
pub(crate) struct CachedRule {
    pub(crate) rule: HeapPtr,
    pub(crate) is_static: bool,
    pub(crate) bindings: Vec<RealizedTy>,
}

impl CachedRule {
    fn forward(&mut self, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
        let mut live = follow(&mut self.rule);
        for ty in &mut self.bindings {
            live &= forward_ty(ty, follow);
        }
        live
    }
}

#[derive(Clone, Debug)]
pub(crate) enum CachedImplementation {
    Explicit(CachedRule),
    Structural(StructuralInterface),
}

pub(crate) trait Answer: Clone {
    fn entries(cache: &mut ImplCache) -> &mut Entries<Self>;

    fn forward(&mut self, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool;
}

impl Answer for Option<CachedRule> {
    fn entries(cache: &mut ImplCache) -> &mut Entries<Self> {
        &mut cache.rules
    }

    fn forward(&mut self, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
        self.as_mut().is_none_or(|rule| rule.forward(follow))
    }
}

impl Answer for Option<CachedImplementation> {
    fn entries(cache: &mut ImplCache) -> &mut Entries<Self> {
        &mut cache.implementations
    }

    fn forward(&mut self, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
        match self {
            Some(CachedImplementation::Explicit(rule)) => rule.forward(follow),
            Some(CachedImplementation::Structural(_)) | None => true,
        }
    }
}

impl Answer for bool {
    fn entries(cache: &mut ImplCache) -> &mut Entries<Self> {
        &mut cache.memberships
    }

    fn forward(&mut self, _follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
        true
    }
}

#[derive(Default)]
pub(crate) struct ImplCache {
    generation: u64,
    rules: Entries<Option<CachedRule>>,
    implementations: Entries<Option<CachedImplementation>>,
    memberships: Entries<bool>,
}

impl ImplCache {
    pub(crate) fn get<V: Answer>(&mut self, generation: u64, query: &Query<'_>) -> Option<&V> {
        if self.generation != generation {
            self.rules.clear();
            self.implementations.clear();
            self.memberships.clear();
            self.generation = generation;
        }
        V::entries(self).get(query)
    }

    pub(crate) fn insert<V: Answer>(
        &mut self,
        started: u64,
        now: u64,
        query: &Query<'_>,
        answer: V,
    ) {
        if started != now || self.generation != started {
            return;
        }
        let entries = V::entries(self);
        if entries.len() >= CAPACITY {
            entries.clear();
        }
        entries.insert(query.to_key(), answer);
    }

    pub(crate) fn visit_weak(&mut self, visitor: &mut dyn RootVisitor) {
        let mut follow = |ptr: &mut HeapPtr| ptr.is_null() || visitor.visit_weak(ptr);
        forward_entries(&mut self.rules, &mut follow);
        forward_entries(&mut self.implementations, &mut follow);
        forward_entries(&mut self.memberships, &mut follow);
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.rules.len() + self.implementations.len() + self.memberships.len()
    }

    #[cfg(test)]
    pub(crate) fn cached_rules(&self) -> impl Iterator<Item = HeapPtr> + '_ {
        self.rules.values().flatten().map(|rule| rule.rule).chain(
            self.implementations.values().flatten().filter_map(
                |implementation| match implementation {
                    CachedImplementation::Explicit(rule) => Some(rule.rule),
                    CachedImplementation::Structural(_) => None,
                },
            ),
        )
    }
}

fn forward_entries<V: Answer>(
    entries: &mut Entries<V>,
    follow: &mut impl FnMut(&mut HeapPtr) -> bool,
) {
    if entries.is_empty() {
        return;
    }
    let old = std::mem::take(entries);
    for (mut key, mut answer) in old {
        if key.forward(follow) && answer.forward(follow) {
            entries.insert(key, answer);
        }
    }
}

fn forward_head(head: &mut TypeHead, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
    if !head.is_resolved() {
        return true;
    }
    let mut ptr = head.ptr();
    let live = follow(&mut ptr);
    head.forward_to(ptr);
    live
}

fn forward_ty(ty: &mut RealizedTy, follow: &mut impl FnMut(&mut HeapPtr) -> bool) -> bool {
    let mut live = true;
    ty.visit_heads_mut(&mut |head| live &= forward_head(head, follow));
    live
}
