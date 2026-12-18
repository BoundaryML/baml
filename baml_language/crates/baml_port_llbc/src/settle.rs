//! Settles what stays in Rust and how the rest is held, before anything is
//! written.

use crate::boundary::{self, Boundary, Overrides};
use crate::scans::Scans;
use crate::{conventions, conversions, cx, outline, patch, shim, specialize};
use charon_lib::ast::{FunDeclId, PathElem, TranslatedCrate};
use charon_lib::export::CrateData;
use std::collections::{BTreeMap, BTreeSet};

/// What a port decides about the crates.
pub(crate) struct Choices {
    pub ov: boundary::Overrides,
    pub scalars: BTreeSet<charon_lib::ast::TypeDeclId>,
    pub conventions: conventions::Conventions,
    pub specializer: specialize::Specializer,
    pub scans: Scans<boundary::Scan>,
    pub mentions: crate::mentions::Mentions,
    pub found: boundary::Memo,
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
            self.mentions.forget(plan.callers());
            self.found.forget(&plan.callers().collect());
            let new = self.specializer.apply(k, plan);
            // The types of a copy can tell which function converts.
            conversions::resolve(k, &new);
            plan = self.specializer.plan(&self.cx(k), new, wanted);
        }
    }

    pub(crate) fn boundary(
        &self,
        cx: &cx::Cx,
        sources: &patch::Sources,
        stages: &mut crate::Stages,
    ) -> boundary::Boundary {
        let open = |id| sources.is_open(&shim::source_path(cx, id));
        let outliner = outline::Outliner::new(cx, sources, &self.outlines);
        let outline: boundary::FindOutlines =
            &|d, callees, holes, accept| outliner.outline(d, callees, holes, accept);
        let mentioned = self.mentions.of(cx, &self.ov);
        stages.part("mentions");
        let memos = (&self.scans, &self.found);
        // Of a crate that is only depended on, the port has what the
        // others use; a copy is there for the calls of it.
        let is_root = |f: FunDeclId| {
            let selected = match cx.k.item_name(f).first() {
                Some(PathElem::Ident(name, _)) => {
                    sources.crates.get(name.as_str()).is_none_or(|k| k.selected)
                }
                _ => true,
            };
            selected && !cx.copies.contains_key(&f)
        };
        boundary::compute(cx, &self.ov, (&open, &is_root), outline, memos, &mentioned)
    }
}

/// Makes every choice, and gives `then` the port they make. One choice can
/// call for another: a function that stays in Rust can make a type a handle,
/// which a copy of a generic function then takes. So this goes on until none
/// does.
pub(crate) fn settle<R>(
    data: &mut CrateData,
    sources: &patch::Sources,
    choices: &mut Choices,
    stages: &mut crate::Stages,
    then: impl FnOnce(&cx::Cx, &Boundary, crate::Port, &mut crate::Stages) -> R,
) -> R {
    let mut verdicts = Verdicts::default();
    loop {
        let cx = choices.cx(&data.translated);
        let boundary = choices.boundary(&cx, sources, stages);
        stages.done("settle: boundary");
        if !boundary.conventions.is_empty() {
            drop(cx);
            let asked = &boundary.conventions;
            let (added, mut seeing) = choices.conventions.extend(&mut data.translated, asked);
            let of: Vec<_> = asked.iter().map(|c| c.of()).collect();
            seeing.extend(choices.scans.forget_types(&data.translated, &of));
            for f in &seeing {
                choices.outlines.forget(*f);
            }
            choices.mentions.forget_types(seeing.into_iter());
            choices.found.forget_stages();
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
        stages.part("plan");
        if !plan.is_empty() {
            drop(cx);
            choices.copy(&mut data.translated, plan, &wanted);
            stages.done("settle: copies");
            continue;
        }
        let port = crate::build(&cx, &boundary, sources, &choices.outlines, stages);
        // Without a check there is no native build to keep holes out of.
        if choices.binds && verdicts.revise(&cx, &boundary, &port.keys, &mut choices.ov) {
            continue;
        }
        return then(&cx, &boundary, port, stages);
    }
}

/// The functions `main` or a test runs as BAML that have a hole, which would
/// panic:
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
struct Verdicts {
    tried: BTreeMap<FunDeclId, BTreeSet<BTreeSet<FunDeclId>>>,
    /// How many times each got another try. Functions that call each other
    /// would otherwise take turns for ever.
    retries: BTreeMap<FunDeclId, usize>,
}

impl Verdicts {
    /// Keeps in Rust what the port of `b` shows can't run as BAML or be
    /// called from it, and says whether `ov` changed.
    fn revise(&mut self, cx: &cx::Cx, b: &Boundary, keys: &shim::Keys, ov: &mut Overrides) -> bool {
        let holes = reached_holes(cx, b);
        let mut uncallable = keys.uncallable.clone();
        uncallable.retain(|f, _| !ov.opaque.contains_key(f));
        if !holes.is_empty() {
            for (f, holes) in holes {
                ov.add_holes(f, holes);
            }
            self.record(b, ov);
        } else if !uncallable.is_empty() || !keys.unoutlinable.is_empty() {
            ov.opaque.extend(uncallable);
            ov.outlines.extend(keys.unoutlinable.clone());
        } else if self.retry(b, ov) == 0 {
            return false;
        }
        true
    }

    /// Records that the functions `ov` adds to those `b` keeps in Rust did
    /// not port in `b`.
    fn record(&mut self, b: &Boundary, ov: &Overrides) {
        for f in ov.unported.keys().chain(ov.holes.keys()) {
            if !b.overrides.unported.contains_key(f) && !b.overrides.holes.contains_key(f) {
                let tried = self.tried.entry(*f).or_default();
                tried.insert(rust_callees(b, *f));
            }
        }
    }

    /// Takes out of `ov` the functions that may port now, and returns how
    /// many.
    fn retry(&mut self, b: &Boundary, ov: &mut Overrides) -> usize {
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
    let kept = |g: &FunDeclId| b.in_rust(*g) && !b.is_unused(*g);
    b.callees(f).filter(kept).collect()
}
