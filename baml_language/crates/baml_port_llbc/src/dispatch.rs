//! Which trait methods a generic function can reach through the bounds on
//! its type parameters. A caller that hands it an impl depends on those
//! methods of the impl, not on the rest.

use crate::cx::Cx;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    FnPtr, FnPtrKind, FunDecl, FunDeclId, GenericArgs, TraitDeclId, TraitMethodId, TraitRef,
    TraitRefKind,
};
use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// A method of a trait, or any of them.
type Method = (TraitDeclId, Option<TraitMethodId>);

/// What the body of one function calls.
#[derive(PartialEq)]
pub(crate) struct Calls {
    /// The functions it names.
    named: Vec<FunDeclId>,
    /// The methods it calls through a bound.
    bound: BTreeSet<Method>,
}

impl Calls {
    pub(crate) fn of(cx: &Cx, d: &FunDecl) -> Self {
        let mut named = vec![];
        d.body.visit_once(|g: &FunDeclId| named.push(*g));
        let mut bound = BTreeSet::new();
        d.body.visit_once(|p: &FnPtr| match &*p.kind {
            FnPtrKind::Trait(tref, m) if is_bound(tref) => {
                bound.insert((trait_of(tref), Some(*m)));
            }
            FnPtrKind::Trait(..) => {}
            // What a function without a body does with a bound is unknown.
            FnPtrKind::Fun(id) if !has_body(cx, *id) => {
                p.generics.visit_once(|g: &GenericArgs| {
                    let trefs = g.trait_refs.iter().map(|t| &t.0.skip_binder);
                    let bounds = trefs.filter(|t| is_bound(t));
                    bound.extend(bounds.map(|t| (trait_of(t), None)));
                });
            }
            FnPtrKind::Fun(_) => {}
        });
        Calls { named, bound }
    }
}

/// The functions that have each method of a trait for a body.
type Bodies = HashMap<(TraitDeclId, TraitMethodId), Vec<FunDeclId>>;

/// The methods each function, or what it calls, calls through a bound.
/// Functions that call each other share a set, and so does a function that
/// only adds to what one callee reaches.
#[derive(Default)]
pub(crate) struct Dispatch {
    /// Which bit of a set each method is.
    bits: HashMap<Method, usize>,
    bodies: Bodies,
    /// The functions each function can run, by their indices and in their
    /// order: those it names, and the bodies of the methods it calls
    /// through a bound.
    callees: Vec<Vec<u32>>,
    /// The functions that can run each, likewise.
    callers: Vec<Vec<u32>>,
    /// The set of each function, by the function's index.
    reached: Vec<Option<Rc<[u64]>>>,
}

fn has_bit(set: &[u64], bit: usize) -> bool {
    set[bit / 64] & (1 << (bit % 64)) != 0
}

fn count(set: &[u64]) -> u32 {
    set.iter().map(|word| word.count_ones()).sum()
}

impl Dispatch {
    /// Whether `f`, or what it calls, can call the method `m` of an impl of
    /// `t` it is given.
    pub(crate) fn can_call(&self, cx: &Cx, f: FunDeclId, t: TraitDeclId, m: TraitMethodId) -> bool {
        if !has_body(cx, f) {
            return true;
        }
        let Some(reached) = self.reached.get(f.index()).and_then(Option::as_ref) else {
            return false;
        };
        let has = |m: Method| self.bits.get(&m).is_some_and(|bit| has_bit(reached, *bit));
        has((t, None)) || has((t, Some(m)))
    }

    /// Brings what each function reaches up to the `calls` of each, of
    /// which those of `changed` are new: the functions it names, and what
    /// it calls through a bound, which can run the bodies of every impl of
    /// the method. Only `changed` and what reaches them reach anything
    /// else than before.
    pub(crate) fn update(
        &mut self,
        cx: &Cx,
        calls: &HashMap<FunDeclId, Calls>,
        changed: &[FunDeclId],
    ) {
        let mut bodies = Bodies::new();
        for imp in &cx.k.trait_impls {
            for (m, f) in imp.methods.iter_enumerated() {
                let key = (imp.impl_trait.id, m);
                bodies.entry(key).or_default().push(f.skip_binder.id);
            }
        }
        let called = |f: &FunDeclId| calls.get(f).into_iter().flat_map(|c| &c.bound);
        let unknown = |m: &Method| !self.bits.contains_key(m);
        // A set has a bit for each method, and an edge for each body, so
        // with other methods or bodies every set is made again.
        let all: Vec<FunDeclId>;
        let whole = self.reached.is_empty()
            || bodies != self.bodies
            || changed.iter().flat_map(called).any(unknown);
        let changed = if whole {
            let methods: BTreeSet<Method> =
                calls.values().flat_map(|c| &c.bound).copied().collect();
            *self = Dispatch {
                bits: methods.into_iter().zip(0..).collect(),
                bodies,
                ..Dispatch::default()
            };
            all = cx.k.fun_decls.iter().map(|d| d.def_id).collect();
            &all
        } else {
            changed
        };
        let slots = cx.k.fun_decls.slot_count();
        self.callees.resize(slots, vec![]);
        self.callers.resize(slots, vec![]);
        self.reached.resize(slots, None);
        let index = |g: &FunDeclId| (g.index() < slots).then_some(g.index() as u32);
        for f in changed {
            let Some(calls) = calls.get(f) else {
                continue;
            };
            let mut callees: Vec<u32> = calls.named.iter().filter_map(index).collect();
            for (t, m) in &calls.bound {
                let bodies = m.and_then(|m| self.bodies.get(&(*t, m)));
                callees.extend(bodies.into_iter().flatten().filter_map(index));
            }
            callees.sort_unstable();
            callees.dedup();
            let f = f.index() as u32;
            for g in &self.callees[f as usize] {
                let callers = &mut self.callers[*g as usize];
                if let Ok(at) = callers.binary_search(&f) {
                    callers.remove(at);
                }
            }
            for g in &callees {
                let callers = &mut self.callers[*g as usize];
                if let Err(at) = callers.binary_search(&f) {
                    callers.insert(at, f);
                }
            }
            self.callees[f as usize] = callees;
        }
        // The functions whose sets are made: where each is among them.
        let mut place: Vec<u32> = vec![u32::MAX; slots];
        let mut made: Vec<u32> = vec![];
        let mut next: Vec<u32> = changed.iter().filter_map(index).collect();
        while let Some(f) = next.pop() {
            if place[f as usize] == u32::MAX {
                place[f as usize] = made.len() as u32;
                made.push(f);
                next.extend(&self.callers[f as usize]);
            }
        }
        let mut graph: DiGraph<(), (), u32> = DiGraph::with_capacity(made.len(), 0);
        for _ in &made {
            graph.add_node(());
        }
        for (i, f) in made.iter().enumerate() {
            let among = self.callees[*f as usize].iter().map(|g| place[*g as usize]);
            for g in among.filter(|g| *g != u32::MAX) {
                graph.add_edge(NodeIndex::new(i), NodeIndex::new(g as usize), ());
            }
        }
        let words = self.bits.len().div_ceil(64);
        // Tarjan's algorithm gives each group of functions that call each other
        // after every group it calls.
        let groups = tarjan_scc(&graph);
        let none: Rc<[u64]> = vec![0; words].into();
        // Which group each function whose set is made is in, once the
        // group is met.
        let mut group_of: Vec<usize> = vec![usize::MAX; made.len()];
        for (i, group) in groups.iter().enumerate() {
            for f in group {
                group_of[f.index()] = i;
            }
            let fns = group.iter().map(|f| made[f.index()]);
            let own = fns
                .clone()
                .filter_map(|f| calls.get(&FunDeclId::new(f as usize)));
            let mut own = own.flat_map(|c| &c.bound).peekable();
            // The sets of what the group calls: those of a group before it,
            // and those that stay as they were.
            let called = fns.clone().flat_map(|f| &self.callees[f as usize]);
            let outside = called.filter(|g| {
                let at = place[**g as usize];
                at == u32::MAX || group_of[at as usize] != i
            });
            let mut sets: Vec<&Rc<[u64]>> = outside
                .filter_map(|g| self.reached[*g as usize].as_ref())
                .filter(|set| set.iter().any(|word| *word != 0))
                .collect();
            sets.sort_unstable_by_key(|set| Rc::as_ptr(set).cast::<u64>());
            sets.dedup_by_key(|set| Rc::as_ptr(set).cast::<u64>());
            // Most functions call nothing through a bound and reach nothing
            // that does.
            let reached = if own.peek().is_none() && sets.is_empty() {
                Rc::clone(&none)
            } else {
                let mut set = vec![0u64; words];
                for m in own {
                    let bit = self.bits[m];
                    set[bit / 64] |= 1 << (bit % 64);
                }
                for of in &sets {
                    for (word, of) in set.iter_mut().zip(of.iter()) {
                        *word |= of;
                    }
                }
                // A set that holds a callee's and has as many methods is it.
                let methods = count(&set);
                let same = sets.iter().find(|of| count(of) == methods);
                same.map_or_else(|| set.into(), |of| Rc::clone(of))
            };
            for f in fns {
                self.reached[f as usize] = Some(Rc::clone(&reached));
            }
        }
        debug_assert!(whole || self.agrees(cx, calls));
    }

    /// Whether every function reaches what it would if every set were made
    /// again.
    fn agrees(&self, cx: &Cx, calls: &HashMap<FunDeclId, Calls>) -> bool {
        let mut again = Dispatch::default();
        again.update(cx, calls, &[]);
        let methods = |of: &Dispatch, f: usize| -> BTreeSet<Method> {
            let set = of.reached.get(f).and_then(Option::as_ref);
            let has = |bit: &usize| set.is_some_and(|set| has_bit(set, *bit));
            let bits = of.bits.iter().filter(|(_, bit)| has(bit));
            bits.map(|(m, _)| *m).collect()
        };
        (0..self.reached.len()).all(|f| methods(self, f) == methods(&again, f))
    }
}

fn has_body(cx: &Cx, f: FunDeclId) -> bool {
    cx.k.fun_decls
        .get(f)
        .is_some_and(|d| matches!(d.body, charon_lib::ast::Body::Structured(_)))
}

fn is_bound(t: &TraitRef) -> bool {
    !matches!(t.kind, TraitRefKind::TraitImpl(_))
}

fn trait_of(t: &TraitRef) -> TraitDeclId {
    t.trait_decl_ref.id
}
