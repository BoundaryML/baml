//! Settles what stays in Rust and how the rest is held, before anything is
//! written.

use crate::boundary::{self, Boundary, Overrides};
use crate::facts::Facts;
use crate::scans::Scans;
use crate::{conventions, conversions, cx, outline, patch, shim, specialize};
use charon_lib::ast::{FunDeclId, PathElem, TranslatedCrate};
use charon_lib::export::CrateData;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::Arc;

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
    pub opened: RefCell<boundary::Opened>,
    pub facts: Arc<Facts>,
    /// Whether what can't be ported stays in Rust.
    pub binds: bool,
}

impl Choices {
    pub(crate) fn cx<'k>(&self, k: &'k TranslatedCrate) -> cx::Cx<'k> {
        self.fresh(k)()
    }

    /// What makes a context of these choices for `k`, as each thread that
    /// reads the crate needs one of its own.
    fn fresh<'s, 'k: 's>(
        &'s self,
        k: &'k TranslatedCrate,
    ) -> impl Fn() -> cx::Cx<'k> + Sync + use<'s, 'k> {
        let (scalars, conventions) = (&self.scalars, &self.conventions);
        let (names, copies) = (&self.specializer.names, &self.specializer.copies);
        let (origins, facts) = (&self.specializer.origins, &self.facts);
        move || {
            let mut cx = cx::Cx::new(k);
            cx.facts = Arc::clone(facts);
            cx.scalars.clone_from(scalars);
            cx.conventions.clone_from(conventions);
            cx.copies.clone_from(names);
            cx.copy_ids.clone_from(copies);
            cx.copy_origins.clone_from(origins);
            cx
        }
    }

    /// Makes the copies `plan` asks for, and those that the new ones ask for.
    fn copy(
        &mut self,
        k: &mut TranslatedCrate,
        mut plan: specialize::Plan,
        wanted: &specialize::Wants,
    ) {
        let forwards = conversions::Forwards::of(k);
        while !plan.is_empty() {
            // What a caller had no BAML for was found in the body it had.
            for f in plan.callers() {
                self.outlines.forget(f);
                self.ov.forget(f);
            }
            self.scans.forget(plan.callers());
            self.mentions.forget(plan.callers());
            self.found.forget(&plan.callers().collect());
            self.facts.forget(&plan.callers().collect::<Vec<_>>());
            let new = self.specializer.apply(k, plan);
            // The types of a copy can tell which function converts.
            conversions::resolve(k, &forwards, &new);
            plan = self.specializer.plan(&self.cx(k), new, wanted);
        }
    }

    pub(crate) fn boundary(
        &self,
        cx: &cx::Cx,
        sources: &patch::Sources,
        stages: &mut crate::Stages,
    ) -> boundary::Boundary {
        let is_open = |id| sources.is_open(&shim::source_path(cx, id));
        self.opened.borrow_mut().read(cx, &is_open);
        let open = self.opened.borrow();
        let outliner = outline::Outliner::new(cx, sources, &self.outlines);
        let outline: boundary::FindOutlines =
            &|d, callees, holes, accept| outliner.outline(d, callees, holes, accept);
        let trial = shim::Trial::new(self.cx(cx.k), sources, &outliner);
        let shim = boundary::Shim {
            uncallable: &|handles, plain, f| trial.uncallable(handles, plain, f),
            unoutlinable: &|handles, plain, f, o| trial.unoutlinable(handles, plain, f, o),
        };
        let fresh = self.fresh(cx.k);
        let contexts = crate::par::Contexts::new(&fresh);
        let mentioned = self.mentions.of(cx, &self.ov, &contexts);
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
        let seek = (outline, &shim);
        let places = (&*open, &is_root as &dyn Fn(FunDeclId) -> bool);
        boundary::compute(cx, &self.ov, places, &contexts, seek, memos, &mentioned)
    }
}

/// Makes every choice, and gives `then` the port they make. One choice can
/// call for another: a function that stays in Rust can make a type a handle,
/// which a copy of a generic function then takes, and what lowering a
/// function finds it has no BAML for keeps it, or statements of it, in Rust.
/// So this goes on until none does. Each boundary is lowered for what that
/// finds, in every function it has as BAML whether it runs or not, with the
/// copies it calls for still to make, so that the next has both; only the
/// last is built into a port.
pub(crate) fn settle<R>(
    data: &mut CrateData,
    sources: &patch::Sources,
    choices: &mut Choices,
    stages: &mut crate::Stages,
    then: impl FnOnce(&cx::Cx, &Boundary, crate::Port, &mut crate::Stages) -> R,
) -> R {
    loop {
        let cx = choices.cx(&data.translated);
        let boundary = choices.boundary(&cx, sources, stages);
        stages.done("settle: boundary");
        if !boundary.conventions.is_empty() {
            drop(cx);
            let asked = &boundary.conventions;
            let (added, mut seeing) = choices.conventions.extend(&mut data.translated, asked);
            // What is local changed, and what every type is held as.
            choices.facts = Arc::default();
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
        choices.ov.applied.clone_from(&boundary.overrides.applied);
        let (callers, mut generic) = specialize::candidates(&cx, &boundary, &|krate| {
            sources.crates.get(krate).is_some_and(|k| k.member)
        });
        let handles = boundary.bound_types.keys().cloned().collect();
        // A generic function with a hole stays in Rust wherever it would
        // run, and a copy may have none.
        let holed = |ov: &Overrides| -> Vec<FunDeclId> {
            let holed = ov.holes.keys().copied();
            holed.filter(|f| boundary::is_generic(&cx, *f)).collect()
        };
        generic.extend(holed(&choices.ov));
        let mut wanted = specialize::Wants { generic, handles };
        let mut plan = choices
            .specializer
            .plan(&cx, callers.iter().copied(), &wanted);
        stages.part("plan");
        // Without a check there is no native build to keep holes out of, and
        // without a `main` or a test nothing that a hole would stop: such a
        // boundary is lowered only for its port.
        let runs = choices.binds && crate::emit::roots(&cx).is_some();
        // A function whose calls are to go to copies is lowered once they
        // do: it is another function then.
        let later = plan.callers().collect();
        let items = runs.then(|| crate::lower(&cx, &boundary, &later, stages));
        let revised = runs && revise(&cx, &boundary, &mut choices.ov);
        // The uses of a generic function just found to have a hole get
        // their copies with the rest.
        let known = wanted.generic.len();
        wanted.generic.extend(holed(&choices.ov));
        if wanted.generic.len() > known {
            plan = choices.specializer.plan(&cx, callers, &wanted);
            stages.part("plan");
        }
        if !plan.is_empty() {
            drop(items);
            drop(cx);
            choices.copy(&mut data.translated, plan, &wanted);
            stages.done("settle: copies");
            continue;
        }
        if revised {
            continue;
        }
        let items = items.unwrap_or_else(|| crate::lower(&cx, &boundary, &later, stages));
        let port = crate::build(&cx, &boundary, items, sources, &choices.outlines, stages);
        return then(&cx, &boundary, port, stages);
    }
}

/// Notes what the functions lowered for `b` have no BAML for, and says
/// whether the next boundary differs for it. One that `main` or a test runs
/// as BAML would panic at a hole, so the next boundary keeps it, or the
/// statements that need it, in Rust: the port always runs. What another has
/// no BAML for counts once a boundary has it run (see `boundary::compute`),
/// and changes nothing until then.
fn revise(cx: &cx::Cx, b: &Boundary, ov: &mut Overrides) -> bool {
    let mut revised = false;
    for (f, holes) in cx.holed.borrow().iter() {
        // Outlines held what was known of a function that ran as BAML.
        let held = b.overrides.applied.contains(f) && !b.in_rust(*f);
        let news = ov.add_holes(*f, holes.clone(), held);
        revised |= news && ov.applied.contains(f);
    }
    let wanting = boundary::wanting(cx, b, ov, &ov.applied);
    revised |= !wanting.is_empty();
    ov.applied.extend(wanting);
    revised
}
