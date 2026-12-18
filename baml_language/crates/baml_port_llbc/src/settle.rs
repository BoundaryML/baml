//! Settles what stays in Rust and how the rest is held, before anything is
//! written.

use crate::boundary::{self, Boundary, Overrides};
use crate::scans::Scans;
use crate::{conventions, conversions, cx, outline, patch, shim, specialize};
use charon_lib::ast::{FunDeclId, TranslatedCrate};
use charon_lib::export::CrateData;
use std::collections::{BTreeMap, BTreeSet};

/// What a port decides about the crates.
pub(crate) struct Choices {
    pub ov: boundary::Overrides,
    pub scalars: BTreeSet<charon_lib::ast::TypeDeclId>,
    pub conventions: conventions::Conventions,
    pub specializer: specialize::Specializer,
    pub scans: Scans<boundary::Scan>,
    pub outlines: outline::Memo,
    /// Whether what can't be ported stays in Rust.
    pub binds: bool,
}

impl Choices {
    pub(crate) fn cx<'k>(&self, k: &'k TranslatedCrate) -> cx::Cx<'k> {
        let mut cx = cx::Cx::new(k);
        cx.scalars.clone_from(&self.scalars);
        cx.conventions.clone_from(&self.conventions);
        cx.copies.clone_from(&self.specializer.names);
        cx.copy_ids.clone_from(&self.specializer.copies);
        cx
    }

    /// Makes the copies `plan` asks for, and those that the new ones ask for.
    fn copy(
        &mut self,
        k: &mut TranslatedCrate,
        mut plan: specialize::Plan,
        wanted: &specialize::Wants,
    ) {
        while !plan.is_empty() {
            for f in plan.callers() {
                self.outlines.forget(f);
            }
            self.scans.forget(plan.callers());
            let new = self.specializer.apply(k, plan);
            // The types of a copy can tell which function converts.
            conversions::resolve(k, &new);
            plan = self.specializer.plan(&self.cx(k), new, wanted);
        }
    }

    pub(crate) fn boundary(&self, cx: &cx::Cx, sources: &patch::Sources) -> boundary::Boundary {
        let open = |id| sources.is_open(&shim::source_path(cx, id));
        let outliner = outline::Outliner::new(cx, sources, &self.outlines);
        let outline: boundary::FindOutlines =
            &|d, callees, holes, accept| outliner.outline(d, callees, holes, accept);
        boundary::compute(cx, &self.ov, &open, outline, &self.scans)
    }
}

/// Makes every choice. One can call for another: a function that stays in
/// Rust can make a type a handle, which a copy of a generic function then
/// takes. So this goes on until none does.
pub(crate) fn settle(
    data: &mut CrateData,
    sources: &patch::Sources,
    choices: &mut Choices,
    stages: &mut crate::Stages,
) {
    let mut verdicts = Verdicts::default();
    loop {
        let cx = choices.cx(&data.translated);
        let boundary = choices.boundary(&cx, sources);
        stages.done("settle: boundary");
        if !boundary.conventions.is_empty() {
            drop(cx);
            let asked = &boundary.conventions;
            let added = choices.conventions.extend(&mut data.translated, asked);
            let of: Vec<_> = asked.iter().map(|c| c.of()).collect();
            for f in choices.scans.forget_types(&data.translated, &of) {
                choices.outlines.forget(f);
            }
            assert!(added > 0, "asked twice for {asked:?}");
            continue;
        }
        let (callers, generic) = specialize::candidates(&cx, &boundary, &|krate| {
            sources.crates.get(krate).is_some_and(|k| k.member)
        });
        let wanted = specialize::Wants {
            generic,
            handles: boundary.bound_types.keys().cloned().collect(),
        };
        let plan = choices.specializer.plan(&cx, callers, &wanted);
        if !plan.is_empty() {
            drop(cx);
            choices.copy(&mut data.translated, plan, &wanted);
            stages.done("settle: copies");
            continue;
        }
        if !choices.binds {
            return;
        }
        let keys = crate::build(&cx, &boundary, sources, stages).keys;
        let holes = reached_holes(&cx, &boundary);
        let mut uncallable = keys.uncallable;
        uncallable.retain(|f, _| !choices.ov.opaque.contains_key(f));
        let unoutlinable = keys.unoutlinable;
        if !holes.is_empty() {
            for (f, holes) in holes {
                choices.ov.add_holes(f, holes);
            }
            verdicts.record(&boundary, &choices.ov);
        } else if !uncallable.is_empty() || !unoutlinable.is_empty() {
            choices.ov.opaque.extend(uncallable);
            choices.ov.outlines.extend(unoutlinable);
        } else if verdicts.retry(&boundary, &mut choices.ov) == 0 {
            return;
        }
    }
}

/// The functions `main` runs as BAML that have a hole, which would panic:
/// they, or the statements that need it, stay in Rust instead, so the port
/// always runs.
fn reached_holes(
    cx: &cx::Cx,
    boundary: &boundary::Boundary,
) -> BTreeMap<charon_lib::ast::FunDeclId, cx::Holes> {
    let holed = cx.holed.borrow();
    boundary::reach(cx, boundary)
        .into_iter()
        .flat_map(|r| r.ported)
        .filter_map(|f| Some((f, holed.get(&f)?.clone())))
        .collect()
}

/// How often one function that did not port gets another try.
const RETRIES: usize = 3;

/// The callees each function had in Rust when it did not port. One found
/// wanting while its callees were still in BAML may port once they are not:
/// a type it could not express is a handle by then.
#[derive(Default)]
pub(crate) struct Verdicts {
    tried: BTreeMap<FunDeclId, BTreeSet<BTreeSet<FunDeclId>>>,
    /// How many times each got another try. Functions that call each other
    /// would otherwise take turns for ever.
    retries: BTreeMap<FunDeclId, usize>,
}

impl Verdicts {
    /// Records that the functions `ov` adds to those `b` keeps in Rust did
    /// not port in `b`.
    pub(crate) fn record(&mut self, b: &Boundary, ov: &Overrides) {
        for f in ov.unported.keys().chain(ov.holes.keys()) {
            if !b.overrides.unported.contains_key(f) && !b.overrides.holes.contains_key(f) {
                let tried = self.tried.entry(*f).or_default();
                tried.insert(rust_callees(b, *f));
            }
        }
    }

    /// Takes out of `ov` the functions that may port now, and returns how
    /// many.
    pub(crate) fn retry(&mut self, b: &Boundary, ov: &mut Overrides) -> usize {
        let mut stale: BTreeSet<FunDeclId> = ov.unported.keys().copied().collect();
        stale.extend(ov.holes.keys());
        stale.retain(|f| {
            let now = rust_callees(b, *f);
            let settled = self.tried.get(f).is_some_and(|t| t.contains(&now));
            !settled && self.retries.get(f).is_none_or(|n| *n < RETRIES)
        });
        for f in &stale {
            *self.retries.entry(*f).or_default() += 1;
            ov.unported.remove(f);
            ov.holes.remove(f);
        }
        stale.len()
    }
}

fn rust_callees(b: &Boundary, f: FunDeclId) -> BTreeSet<FunDeclId> {
    let callees = b.callees.get(&f).into_iter().flatten();
    callees.copied().filter(|g| b.in_rust(*g)).collect()
}
