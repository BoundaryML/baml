//! Merges the crates of a build into one.
//!
//! This is Charon's `multi_crate::merge`, step for step, done faster. Charon
//! rewrites every mention of a type once per mention; here each distinct type
//! is rewritten once ([`Memo`]). And giving each crate's items their numbers
//! in the merged crate ([`Renumber`]) is done by the process that reads that
//! crate alone, so it is done to many crates at a time.

use charon_lib::ast::{
    AstVisitable, Binder, BinderKind, Body, FileId, FnPtr, FnPtrKind, FunDeclId, FunDeclRef,
    FunSource, GlobalDeclId, GlobalDeclRef, HashConsed, ImplElem, ItemId, Name, PathElem,
    SeqHashMap, TraitDeclId, TraitDeclRef, TraitImplHeader, TraitImplId, TraitImplRef,
    TraitMethodId, TranslatedCrate, TypeDeclId, TypeDeclRef, VisitAst, VisitAstMut,
    WithCachedTypeInfo,
};
use charon_lib::export::{CharonVersion, CrateData};
use charon_lib::utils::hash_cons::HashConsable;
use charon_lib::utils::type_map::{Mappable, Mapper, TypeMap};
use derive_generic_visitor::Visitor;
use petgraph::prelude::DiGraphMap;
use petgraph::visit::{Dfs, Walker};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::fmt::Debug;
use std::ops::ControlFlow;

/// What a rewrite made of each shared value it has met. A rewrite that turns
/// equal values into equal values, wherever they are, need not do one twice.
#[derive(Default)]
struct Memo {
    cached: TypeMap<Rewritten>,
    names: FxHashMap<Name, Name>,
    headers: FxHashMap<TraitImplHeader, TraitImplHeader>,
}

struct Rewritten;

impl Mapper for Rewritten {
    type Value<T: Mappable> = FxHashMap<HashConsed<T>, HashConsed<T>>;
}

/// A rewrite that goes through each shared value once.
trait Memoized: VisitAstMut + Visitor<Break = Infallible> {
    fn memo(&mut self) -> &mut Memo;

    fn cached<T: AstVisitable + HashConsable>(
        &mut self,
        x: &mut HashConsed<WithCachedTypeInfo<T>>,
    ) -> ControlFlow<Infallible> {
        let done = self.memo().cached.get::<WithCachedTypeInfo<T>>();
        if let Some(to) = done.and_then(|done| done.get(x)) {
            x.clone_from(to);
            return ControlFlow::Continue(());
        }
        // The copy keeps the value as it was: one rewritten in place would
        // be found again where the result is meant.
        let from = x.clone();
        self.visit_inner(x)?;
        let done = self.memo().cached.or_default::<WithCachedTypeInfo<T>>();
        done.insert(from, x.clone());
        ControlFlow::Continue(())
    }

    fn name(&mut self, x: &mut Name) -> ControlFlow<Infallible> {
        if let Some(to) = self.memo().names.get(x) {
            x.clone_from(to);
            return ControlFlow::Continue(());
        }
        let from = x.clone();
        self.visit_inner(x)?;
        self.memo().names.insert(from, x.clone());
        ControlFlow::Continue(())
    }

    fn header(&mut self, x: &mut TraitImplHeader) -> ControlFlow<Infallible> {
        if let Some(to) = self.memo().headers.get(x) {
            x.clone_from(to);
            return ControlFlow::Continue(());
        }
        let from = x.clone();
        self.visit_inner(x)?;
        self.memo().headers.insert(from, x.clone());
        ControlFlow::Continue(())
    }
}

/// How many items of each kind the crates before one have: what the merge
/// adds to that crate's numbers.
#[derive(Serialize, Deserialize, Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Counts {
    types: usize,
    funs: usize,
    globals: usize,
    trait_decls: usize,
    trait_impls: usize,
}

impl Counts {
    pub(crate) fn of(k: &TranslatedCrate) -> Counts {
        Counts {
            types: k.type_decls.slot_count(),
            funs: k.fun_decls.slot_count(),
            globals: k.global_decls.slot_count(),
            trait_decls: k.trait_decls.slot_count(),
            trait_impls: k.trait_impls.slot_count(),
        }
    }

    pub(crate) fn plus(self, other: Counts) -> Counts {
        Counts {
            types: self.types + other.types,
            funs: self.funs + other.funs,
            globals: self.globals + other.globals,
            trait_decls: self.trait_decls + other.trait_decls,
            trait_impls: self.trait_impls + other.trait_impls,
        }
    }
}

/// Gives the items and the files of one crate their numbers in the merged one.
#[derive(Visitor)]
struct Renumber<'a> {
    files: &'a [FileId],
    before: Counts,
    memo: Memo,
}

impl Memoized for Renumber<'_> {
    fn memo(&mut self) -> &mut Memo {
        &mut self.memo
    }
}

impl VisitAstMut for Renumber<'_> {
    fn enter_file_id(&mut self, id: &mut FileId) {
        *id = self.files[id.index()];
    }
    fn enter_type_decl_id(&mut self, id: &mut TypeDeclId) {
        *id += self.before.types;
    }
    fn enter_fun_decl_id(&mut self, id: &mut FunDeclId) {
        *id += self.before.funs;
    }
    fn enter_global_decl_id(&mut self, id: &mut GlobalDeclId) {
        *id += self.before.globals;
    }
    fn enter_trait_decl_id(&mut self, id: &mut TraitDeclId) {
        *id += self.before.trait_decls;
    }
    fn enter_trait_impl_id(&mut self, id: &mut TraitImplId) {
        *id += self.before.trait_impls;
    }
    fn visit_with_cached_type_info<T: AstVisitable + HashConsable>(
        &mut self,
        x: &mut HashConsed<WithCachedTypeInfo<T>>,
    ) -> ControlFlow<Infallible> {
        self.cached(x)
    }
    fn visit_name(&mut self, x: &mut Name) -> ControlFlow<Infallible> {
        self.name(x)
    }
    fn visit_trait_impl_header(&mut self, x: &mut TraitImplHeader) -> ControlFlow<Infallible> {
        self.header(x)
    }
}

/// Renumbers `k`, which is read alone, and what was left out of it, for a
/// merge after crates with `before` items; `files` is the number of each of
/// its files in the merged crate. Its file table is left empty: the merged
/// crate has the one all crates share.
pub(crate) fn renumber(
    k: &mut TranslatedCrate,
    left_out: &mut [LeftOut],
    files: &[FileId],
    before: Counts,
) {
    k.files = charon_lib::ast::IndexVec::new();
    let mut renumber = Renumber {
        files,
        before,
        memo: Memo::default(),
    };
    let ControlFlow::Continue(()) = k.drive_mut(&mut renumber);
    for out in left_out {
        let funs = out.redirected.iter_mut().chain(&mut out.plain);
        for f in funs.chain([&mut out.fun]) {
            *f += before.funs;
        }
        for (of, _) in &mut out.methods {
            *of += before.trait_decls;
        }
    }
}

/// Points what mentions an item at the item kept for it.
#[derive(Visitor)]
struct Redirect<'a> {
    to: &'a FxHashMap<ItemId, ItemId>,
    memo: Memo,
}

impl<'a> Redirect<'a> {
    fn new(to: &'a FxHashMap<ItemId, ItemId>) -> Self {
        Redirect {
            to,
            memo: Memo::default(),
        }
    }

    fn map<Id>(&self, id: &mut Id)
    where
        Id: Copy + Into<ItemId>,
        ItemId: TryInto<Id, Error: Debug>,
    {
        if let Some(&kept) = self.to.get(&(*id).into()) {
            *id = kept
                .try_into()
                .expect("an item is kept for one of its kind");
        }
    }
}

impl Memoized for Redirect<'_> {
    fn memo(&mut self) -> &mut Memo {
        &mut self.memo
    }
}

impl VisitAstMut for Redirect<'_> {
    fn visit_body(&mut self, x: &mut Body) -> ControlFlow<Infallible> {
        match x {
            // Only a merge of the targets of one crate makes these.
            Body::TargetDispatch(_) => ControlFlow::Continue(()),
            _ => self.visit_inner(x),
        }
    }
    fn enter_type_decl_ref(&mut self, x: &mut TypeDeclRef) {
        self.map(&mut x.id);
    }
    fn enter_fun_decl_ref(&mut self, x: &mut FunDeclRef) {
        self.map(&mut x.id);
    }
    fn enter_global_decl_ref(&mut self, x: &mut GlobalDeclRef) {
        self.map(&mut x.id);
    }
    fn enter_trait_decl_ref(&mut self, x: &mut TraitDeclRef) {
        self.map(&mut x.id);
    }
    fn enter_trait_impl_ref(&mut self, x: &mut TraitImplRef) {
        self.map(&mut x.id);
    }
    fn enter_fn_ptr(&mut self, x: &mut FnPtr) {
        if let FnPtrKind::Fun(id) = x.kind.as_mut() {
            self.map(id);
        }
    }
    fn enter_impl_elem(&mut self, x: &mut ImplElem) {
        if let ImplElem::Trait { impl_id, .. } = x {
            self.map(impl_id);
        }
    }
    fn enter_binder<T: AstVisitable>(&mut self, x: &mut Binder<T>) {
        if let BinderKind::TraitType(trait_id, _) | BinderKind::TraitMethod(trait_id, _) =
            &mut x.kind
        {
            self.map(trait_id);
        }
    }
    fn visit_with_cached_type_info<T: AstVisitable + HashConsable>(
        &mut self,
        x: &mut HashConsed<WithCachedTypeInfo<T>>,
    ) -> ControlFlow<Infallible> {
        self.cached(x)
    }
    fn visit_name(&mut self, x: &mut Name) -> ControlFlow<Infallible> {
        self.name(x)
    }
    fn visit_trait_impl_header(&mut self, x: &mut TraitImplHeader) -> ControlFlow<Infallible> {
        self.header(x)
    }
}

/// The crates of a build one after the other, each of which [`renumber`]
/// made ready with the counts of those before it.
pub(crate) struct Concatenated {
    pub data: CrateData,
    /// The name of each crate.
    crates: Vec<String>,
    /// The crate each item is from.
    sources: FxHashMap<ItemId, usize>,
    entry_points: Vec<FunDeclRef>,
}

pub(crate) fn concatenate(krates: Vec<CrateData>) -> Concatenated {
    let mut all = Concatenated {
        data: CrateData {
            charon_version: CharonVersion(charon_lib::VERSION.to_owned()),
            translated: TranslatedCrate::default(),
            has_errors: false,
        },
        crates: vec![],
        sources: FxHashMap::default(),
        entry_points: vec![],
    };
    for (index, krate) in krates.into_iter().enumerate() {
        all.data.has_errors |= krate.has_errors;
        let k = krate.translated;
        let m = &mut all.data.translated;
        if index == 0 {
            m.runtime_checks = k.runtime_checks;
        } else {
            assert_eq!(
                m.runtime_checks, k.runtime_checks,
                "cannot merge crates with different runtime-check settings"
            );
        }
        all.crates.push(k.crate_name);
        m.target_information.extend(k.target_information);
        all.entry_points.extend(k.entry_point);
        all.sources
            .extend(k.item_names.keys().map(|&id| (id, index)));
        m.item_names.extend(k.item_names);
        // The names of a trait's items are found by the trait's number.
        let unnamed = m.trait_decls.slot_count() - m.assoc_item_names.slot_count();
        m.assoc_item_names.reserve_slots(unnamed);
        m.assoc_item_names.extend_from_other(k.assoc_item_names);
        m.type_decls.extend_from_other(k.type_decls);
        m.fun_decls.extend_from_other(k.fun_decls);
        m.global_decls.extend_from_other(k.global_decls);
        m.trait_decls.extend_from_other(k.trait_decls);
        m.trait_impls.extend_from_other(k.trait_impls);
    }
    all
}

impl Concatenated {
    /// One crate named `name`: an item several crates have is kept once.
    /// `left_out` are the bodies [`leave_out`] left out of the crates.
    pub(crate) fn link(self, name: String, left_out: &[LeftOut]) -> CrateData {
        let Concatenated {
            data: mut merged,
            crates,
            sources,
            mut entry_points,
        } = self;
        let k = &mut merged.translated;
        let groups = groups(k, &sources);
        let to = kept(k, groups, &crates);
        if !to.is_empty() {
            let mut redirect = Redirect::new(&to);
            let ControlFlow::Continue(()) = k.drive_mut(&mut redirect);
            let ControlFlow::Continue(()) = entry_points.drive_mut(&mut redirect);
        }
        // A program has one entry point.
        k.entry_point = match entry_points.split_first() {
            Some((first, rest)) if rest.iter().all(|e| e == first) => Some(first.clone()),
            _ => None,
        };
        remove_unmentioned_methods(k, left_out, &to);
        k.crate_name = name;
        merged
    }
}

type Group = SeqHashMap<usize, ItemId>;

/// The items that have one name in several crates, by crate. Names that two
/// items of one crate have are in no group.
fn groups(k: &TranslatedCrate, sources: &FxHashMap<ItemId, usize>) -> Vec<Group> {
    let mut by_name: SeqHashMap<(Name, std::mem::Discriminant<ItemId>), Group> =
        SeqHashMap::default();
    for (&id, name) in &k.item_names {
        let mut name = name.clone();
        // Impls of one trait for one type are the same impl.
        name.map_elems(&mut |elem| {
            if let PathElem::Impl(ImplElem::Trait { impl_id, .. }) = elem {
                *impl_id = TraitImplId::ZERO;
            }
        });
        let group = by_name
            .entry((name, std::mem::discriminant(&id)))
            .or_default();
        if group.contains_key(&sources[&id]) {
            group.clear();
        } else {
            group.insert(sources[&id], id);
        }
    }
    // Names mention impls and types, so putting items in one group can make
    // more names the same.
    loop {
        let before = by_name.len();
        let mut same = FxHashMap::default();
        for ids in by_name.values() {
            if let Some(&first) = ids.values().next() {
                let rest = ids.values().filter(|id| **id != first);
                same.extend(rest.map(|&id| (id, first)));
            }
        }
        let mut redirect = Redirect::new(&same);
        for ((mut name, kind), ids) in std::mem::take(&mut by_name) {
            let ControlFlow::Continue(()) = name.drive_mut(&mut redirect);
            let group = by_name.entry((name, kind)).or_default();
            for (krate, id) in ids {
                if group.contains_key(&krate) {
                    group.clear();
                    break;
                }
                group.insert(krate, id);
            }
        }
        by_name.retain(|_, ids| !ids.is_empty());
        if before == by_name.len() {
            return by_name.into_values().collect();
        }
    }
}

/// Keeps one item of each group, the one of the crate it is defined in if
/// there is one, and returns which item is kept for each one dropped.
fn kept(
    k: &mut TranslatedCrate,
    groups: Vec<Group>,
    crates: &[String],
) -> FxHashMap<ItemId, ItemId> {
    let mut to = FxHashMap::default();
    for group in groups {
        let is_local = |id: &ItemId| k.get_item(*id).is_some_and(|i| i.item_meta().is_local);
        let locals: Vec<(&usize, &ItemId)> = group.iter().filter(|(_, id)| is_local(id)).collect();
        let kept = match *locals.as_slice() {
            [(_, &id)] => id,
            [] => {
                let with_item = group.values().min_by_key(|id| k.get_item(**id).is_none());
                *with_item.expect("a group has an item")
            }
            // What several crates define, such as an anonymous constant, is
            // of the crate it is named after.
            [(_, &first), ..] => {
                let owner = match k.item_name(first).first() {
                    Some(PathElem::Ident(name, _)) => Some(name.as_str()),
                    _ => None,
                };
                let owned = |(c, _): &&(&usize, &ItemId)| Some(crates[**c].as_str()) == owner;
                locals.iter().find(owned).map_or(first, |&(_, &id)| id)
            }
        };
        let dropped = group.values().filter(|id| **id != kept);
        to.extend(dropped.map(|&id| (id, kept)));
    }
    for &id in to.keys() {
        k.remove_item(id);
    }
    to
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Node {
    Root,
    Method(TraitDeclId, TraitMethodId),
    Fun(FunDeclId),
}

/// Collects the functions and the trait methods that a body mentions. What a
/// type mentions is collected the first time the type is met.
#[derive(Visitor, Default)]
struct Mentions {
    found: Vec<Node>,
    /// The functions among `found` that are mentioned where [`Redirect`]
    /// points a mention at the item kept, once for each such mention.
    redirected: Vec<FunDeclId>,
    /// The addresses of the shared values already visited.
    seen: FxHashSet<usize>,
}

impl VisitAst for Mentions {
    fn enter_fun_decl_id(&mut self, id: &FunDeclId) {
        self.found.push(Node::Fun(*id));
    }
    fn enter_fun_decl_ref(&mut self, x: &FunDeclRef) {
        self.redirected.push(x.id);
    }
    fn enter_fn_ptr(&mut self, f: &FnPtr) {
        match f.kind.as_ref() {
            FnPtrKind::Trait(trait_ref, method) => {
                self.found.push(Node::Method(trait_ref.trait_id(), *method));
            }
            FnPtrKind::Fun(id) => self.redirected.push(*id),
        }
    }
    fn visit_with_cached_type_info<T: AstVisitable + HashConsable>(
        &mut self,
        x: &HashConsed<WithCachedTypeInfo<T>>,
    ) -> ControlFlow<Infallible> {
        if self.seen.insert(std::ptr::from_ref(x.inner()) as usize) {
            self.visit_inner(x)
        } else {
            ControlFlow::Continue(())
        }
    }
}

/// What the body of a function mentions, for when the body is left out.
#[derive(Serialize, Deserialize)]
pub(crate) struct LeftOut {
    pub fun: FunDeclId,
    /// The functions it mentions where [`Redirect`] points a mention at the
    /// item kept, and those it mentions elsewhere.
    redirected: Vec<FunDeclId>,
    plain: Vec<FunDeclId>,
    methods: Vec<(TraitDeclId, TraitMethodId)>,
}

/// Leaves out the bodies of the functions `funs` of `k`, which is read alone
/// and not yet renumbered, and returns what the merge needs of them.
pub(crate) fn leave_out(k: &mut TranslatedCrate, funs: &[FunDeclId]) -> Vec<LeftOut> {
    let mut mentions = Mentions::default();
    let mut left_out = vec![];
    for &id in funs {
        let Some(fun) = k.fun_decls.get_mut(id).filter(|f| f.body.has_contents()) else {
            continue;
        };
        mentions.seen.clear();
        let ControlFlow::Continue(()) = fun.body.drive(&mut mentions);
        fun.body = Body::Opaque;
        let mut out = LeftOut {
            fun: id,
            redirected: std::mem::take(&mut mentions.redirected),
            plain: vec![],
            methods: vec![],
        };
        // Every mention is in `found`; the ones `Redirect` leaves alone are
        // those that are not in `redirected` too.
        let mut redirected: FxHashMap<FunDeclId, usize> = FxHashMap::default();
        for f in &out.redirected {
            *redirected.entry(*f).or_default() += 1;
        }
        for mentioned in mentions.found.drain(..) {
            match mentioned {
                Node::Root => {}
                Node::Method(of, method) => out.methods.push((of, method)),
                Node::Fun(f) => match redirected.get_mut(&f).filter(|n| **n > 0) {
                    Some(n) => *n -= 1,
                    None => out.plain.push(f),
                },
            }
        }
        left_out.push(out);
    }
    left_out
}

/// Drops the trait methods that have a default and that no code mentions,
/// with their implementations: Charon does not translate those when it
/// translates a program as one crate. `left_out` are the bodies that were
/// not read, and `to` the item kept for each one dropped.
fn remove_unmentioned_methods(
    k: &mut TranslatedCrate,
    left_out: &[LeftOut],
    to: &FxHashMap<ItemId, ItemId>,
) {
    let mut graph: DiGraphMap<Node, (), FxBuildHasher> = DiGraphMap::new();
    graph.add_node(Node::Root);
    let mut mentions = Mentions::default();
    for (id, fun) in k.fun_decls.iter_indexed() {
        let node = Node::Fun(id);
        graph.add_node(node);
        match &fun.src {
            FunSource::TraitDefault {
                trait_ref, item_id, ..
            }
            | FunSource::TraitImpl {
                trait_ref, item_id, ..
            } => {
                // A method is mentioned when any function for it is.
                let method = Node::Method(trait_ref.id, *item_id);
                graph.add_edge(method, node, ());
                graph.add_edge(node, method, ());
            }
            FunSource::TargetDependent { .. } => {}
            _ => {
                graph.add_edge(Node::Root, node, ());
            }
        }
        mentions.seen.clear();
        mentions.redirected.clear();
        let ControlFlow::Continue(()) = fun.body.drive(&mut mentions);
        for mentioned in mentions.found.drain(..) {
            graph.add_edge(node, mentioned, ());
        }
    }
    let kept = |id: ItemId| to.get(&id).copied().unwrap_or(id);
    for out in left_out.iter().filter(|o| k.fun_decls.get(o.fun).is_some()) {
        let node = Node::Fun(out.fun);
        for f in &out.redirected {
            if let ItemId::Fun(f) = kept(ItemId::Fun(*f)) {
                graph.add_edge(node, Node::Fun(f), ());
            }
        }
        for f in &out.plain {
            graph.add_edge(node, Node::Fun(*f), ());
        }
        for (of, method) in &out.methods {
            if let ItemId::TraitDecl(of) = kept(ItemId::TraitDecl(*of)) {
                graph.add_edge(node, Node::Method(of, *method), ());
            }
        }
    }
    for decl in k.trait_decls.iter() {
        for (id, method) in decl.methods.iter_enumerated() {
            if method.skip_binder.default.is_none() {
                graph.add_edge(Node::Root, Node::Method(decl.def_id, id), ());
            }
        }
    }
    let reached: FxHashSet<Node> = Dfs::new(&graph, Node::Root).iter(&graph).collect();
    let mut unused: FxHashMap<TraitDeclId, FxHashSet<TraitMethodId>> = FxHashMap::default();
    for node in graph.nodes().filter(|n| !reached.contains(n)) {
        match node {
            Node::Root => {}
            Node::Method(of, method) => {
                unused.entry(of).or_default().insert(method);
            }
            Node::Fun(id) => {
                k.remove_item(ItemId::Fun(id));
            }
        }
    }
    for imp in k.trait_impls.iter_mut() {
        if let Some(unused) = unused.get(&imp.impl_trait.id) {
            imp.methods.retain(|id, _| !unused.contains(&id));
        }
    }
    for (of, unused) in unused {
        if let Some(decl) = k.trait_decls.get_mut(of) {
            decl.methods.retain(|id, _| !unused.contains(&id));
        }
    }
}
