//! Which items stay in Rust, behind generated BEP-092 `rust function`s and
//! `rust class`es, because BAML cannot express them.
//!
//! The check runs on LLBC. The only crate names it looks at are those of the
//! leaves, the crates the user wants to keep in Rust. An item with a `Blocker`
//! is unportable. If its signature can cross into BAML it is bound; otherwise
//! its callers become unportable in turn, until the boundary reaches
//! signatures that cross.

use crate::conventions::Convention;
use crate::cx::{Adt, Cx, Holes};
use crate::inst::{self, FnInst, Inst, TypeInst};
use crate::mentions::{Copied, Dropped, Mentioned, Use};
use crate::noted::Noted;
use crate::outline::{Exit, Outline};
use crate::scans::Scans;
use crate::visit::VisitOnce;
use charon_lib::ast::llbc_ast::StatementKind;
use charon_lib::ast::{
    AggregateKind, AstVisitable, Body, BodyVisitable, BorrowKind, CastKind, FieldId, FunDecl,
    FunDeclId, FunSig, FunSource, GlobalDeclId, ItemId, Operand, Place, PlaceKind, ProjectionElem,
    RefKind, Region, Rvalue, ScalarTy, SpanData, SwitchScrutinee, Ty, TyKind, TypeDeclId,
    TypeDeclKind, TypeDeclRef, TypeSource, TypeVarId, UnOp, VariantId,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::rc::Rc;

/// Paths of platform-specific SIMD types and intrinsics.
const ARCH_PREFIXES: &[&str] = &["core::core_arch::", "core::arch::", "std::arch::"];

/// Why an item can't be expressed in BAML.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Blocker {
    InlineAsm,
    /// A call to a function declared in an `extern` block.
    Ffi(FunDeclId),
    /// A call to a compiler intrinsic or a `core::arch` function.
    Intrinsic(FunDeclId),
    /// A raw pointer type anywhere in the signature or body.
    RawPtr,
    /// A `core::arch` SIMD type.
    SimdTy(TypeDeclId),
    Union(TypeDeclId),
    Transmute,
    /// Reads or builds the fields of a bound type, which BAML sees only as a handle.
    Opaque(TypeDeclId),
    /// Charon produced no body.
    NoBody,
    /// Calls an unportable function whose signature can't cross into BAML.
    Calls(FunDeclId),
    /// A type bound because this unportable function's signature needs it as a handle.
    Handle(FunDeclId),
    /// A use of a generic type that holds a use of this one, which is bound.
    Holds(TypeDeclId),
    /// Has holes that no outline holds.
    Unported,
    /// BAML has nothing for some of its statements.
    Holed,
    /// A function of a crate the user keeps in Rust.
    Leaf,
    /// Names a static that can change and that code kept in Rust reaches: a
    /// BAML copy of it would be a second one.
    Static(GlobalDeclId),
}

/// What lowering and the shim found wanting (see `settle.rs`).
#[derive(Default, Clone)]
pub(crate) struct Overrides {
    /// The crates and paths whose functions all stay in Rust.
    pub leaves: BTreeSet<String>,
    /// Functions with more holes than outlines hold.
    pub unported: BTreeMap<FunDeclId, String>,
    /// Bound functions the shim can't call, with why.
    pub opaque: BTreeMap<FnInst, String>,
    /// Outlines the shim can't make, by function and source.
    pub outlines: BTreeMap<(FunDeclId, String), String>,
    /// Functions `main` reaches that have holes, which stay in Rust where
    /// no outline holds them.
    pub holes: BTreeMap<FunDeclId, Holes>,
}

impl Overrides {
    /// Keeps the statements of `f` that have `holes` in Rust, or all of it
    /// when outlines for them left those holes.
    pub(crate) fn add_holes(&mut self, f: FunDeclId, holes: Holes) {
        let known = match self.holes.entry(f) {
            Entry::Vacant(e) => {
                e.insert(holes);
                return;
            }
            Entry::Occupied(e) => e.into_mut(),
        };
        let new: Option<Vec<_>> = known
            .sites
            .as_ref()
            .zip(holes.sites)
            .map(|(had, sites)| sites.into_iter().filter(|s| !had.contains(s)).collect());
        match (&mut known.sites, new) {
            (Some(had), Some(new)) if !new.is_empty() => had.extend(new),
            _ => {
                self.unported
                    .insert(f, format!("not ported: {}", holes.what));
            }
        }
    }
}

/// A read of a handle's contents that a generated `rust function` serves,
/// so the code that makes it can be ported. A field of an enum is read in
/// the arm of a match on its `Tag`, so it names the variant.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Access {
    /// The index of the enum's variant.
    Tag,
    /// A copy of a field, or of one inside it at the end of a path of struct
    /// fields: data that crosses by value, or a handle nothing can change.
    /// The handle keeps its value.
    Read(Option<VariantId>, FieldId, Vec<FieldId>),
    /// A field moved out of an owned handle: the handle is consumed, as the
    /// Rust code moves out of its value.
    Take(Option<VariantId>, FieldId),
    /// A new handle of a value made of its fields.
    Make(Option<VariantId>),
    /// The handle formatted by its `Display` impl, or its `Debug` impl when
    /// `debug`, in place of the impl's `fmt`, which takes a `Formatter`.
    Fmt { debug: bool },
}

/// Whether a signature can cross the BEP-092 boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Crossable {
    Yes,
    /// Crosses once these local types are bound.
    NeedsTypes(BTreeSet<TypeInst>),
    No(String),
    /// Might, with a type held another way.
    Asks(Convention, String),
}

#[derive(Default)]
pub(crate) struct Boundary {
    /// Functions whose bodies stay in Rust, so they have no BAML body.
    pub(crate) unportable: BTreeMap<FunDeclId, Vec<Blocker>>,
    /// Uses of unportable functions BAML calls through a generated `rust function`.
    pub(crate) bound_fns: BTreeMap<FnInst, Vec<Blocker>>,
    /// Types kept in Rust as opaque `rust class` handles: a whole
    /// declaration, or one use of a generic one.
    pub(crate) bound_types: BTreeMap<TypeInst, Vec<Blocker>>,
    /// Unportable functions with no caller to move the boundary to, and why they can't be bound.
    pub(crate) unbindable: BTreeMap<FunDeclId, String>,
    /// Uses of unportable functions that can't be bound, and why.
    pub(crate) uncrossable: BTreeMap<FnInst, String>,
    /// Ported functions that call into the boundary, and what they call.
    pub(crate) callers: BTreeMap<FunDeclId, BTreeSet<FnInst>>,
    /// Every local function each local function mentions.
    pub(crate) callees: BTreeMap<FunDeclId, BTreeSet<FunDeclId>>,
    /// Those mentions that only pass a function to callees, and the callees.
    pub(crate) passed: BTreeMap<(FunDeclId, FunDeclId), BTreeSet<FunDeclId>>,
    /// Local types that cross by value, as their ported BAML class, enum or
    /// union (see [`plain_types`]).
    pub(crate) by_value: BTreeSet<TypeDeclId>,
    /// The accessors ported code uses.
    pub(crate) accessors: BTreeSet<(TypeInst, Access)>,
    /// Ported functions that keep statements in Rust (see `outline`).
    pub(crate) outlines: BTreeMap<FunDeclId, Vec<Outline>>,
    /// Functions kept in Rust only for calls, and why no statement of
    /// theirs could hold the calls instead.
    pub(crate) not_outlined: BTreeMap<FunDeclId, String>,
    /// Why each type was bound, in order.
    pub(crate) bound_for: Vec<FirstBound>,
    /// What has to be held another way; the rest is then not settled.
    pub(crate) conventions: BTreeSet<Convention>,
    pub(crate) overrides: Overrides,
}

/// A type that became a handle, and why.
pub(crate) struct FirstBound {
    class: TypeInst,
    /// The function that needed it, then one it calls, and so on to one that
    /// stayed in Rust for more than its calls.
    calls: Vec<FunDeclId>,
    /// What kept the last of them in Rust.
    why: Vec<Blocker>,
}

impl Boundary {
    /// Whether `id` is kept in Rust and so has no BAML body.
    pub(crate) fn in_rust(&self, id: FunDeclId) -> bool {
        self.unportable.contains_key(&id)
    }

    /// Whether the non-generic function `id` is bound.
    pub(crate) fn is_bound(&self, id: FunDeclId) -> bool {
        self.bound_fns.contains_key(&Inst::whole(id))
    }

    /// Whether every use of the type `id` is a handle.
    pub(crate) fn is_bound_type(&self, id: TypeDeclId) -> bool {
        self.bound_types.contains_key(&Inst::whole(id))
    }
}

/// Whether `bound_types` has a use of `id`, with any arguments.
fn any_use<V>(bound_types: &BTreeMap<TypeInst, V>, id: TypeDeclId) -> bool {
    // Uses are ordered by item first, and the whole item comes first.
    let mut from = bound_types.range(Inst::whole(id)..);
    from.next().is_some_and(|(t, _)| t.id == id)
}

/// Whether `r` is a handle, given the types bound so far: its whole
/// declaration is, or this use of it. Code generic over the declaration
/// can't tell its uses apart, so a use with type parameters counts when any
/// use is bound.
pub(crate) fn is_handle(
    cx: &Cx,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    r: &TypeDeclRef,
) -> bool {
    if bound_types.contains_key(&Inst::whole(r.id)) || crate::os::handle(cx, r.id).is_some() {
        return true;
    }
    match inst::type_use(cx, r) {
        Some(u) => bound_types.contains_key(&u),
        None => any_use(bound_types, r.id),
    }
}

impl fmt::Display for Crossable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Crossable::Yes => f.write_str("crossable"),
            Crossable::NeedsTypes(ts) => write!(f, "needs {} bound types", ts.len()),
            Crossable::No(why) | Crossable::Asks(_, why) => f.write_str(why),
        }
    }
}

/// Finds the statements of a function that hold its calls to some callees.
pub(crate) type FindOutlines<'f> = &'f dyn Fn(
    &FunDecl,
    &BTreeSet<FunDeclId>,
    &[SpanData],
    crate::outline::Accept,
) -> Result<Vec<Outline>, String>;

/// What one boundary found that the next finds again (see [`Handled`]).
#[derive(Default)]
pub(crate) struct Memo {
    /// By the types that are handles.
    handled: RefCell<BTreeMap<Vec<TypeInst>, Rc<Handled>>>,
    /// How many boundaries there were.
    boundaries: Cell<usize>,
    /// The outlines the shim could not make, when those in `handled` were
    /// found.
    rejected: RefCell<BTreeMap<(FunDeclId, String), String>>,
}

/// What a function's statements that hold its calls to some callees and some
/// more places are.
type Outlined = HashMap<
    (FunDeclId, BTreeSet<FunDeclId>, Vec<SpanData>),
    (Result<Vec<Outline>, String>, Option<Box<Noted>>),
>;

/// Whether a use crosses, and what finding that noted.
type Crossed = (Rc<Crossable>, Option<Rc<Noted>>);

/// What holds while the same types are handles.
#[derive(Default)]
struct Handled {
    /// The last boundary with these handles.
    used: Cell<usize>,
    stage: RefCell<Option<Rc<Stage>>>,
    /// Whether each use asked about crosses.
    crossed: RefCell<FxHashMap<FnInst, Crossed>>,
    outlined: RefCell<Outlined>,
}

/// What holds while the same types are handles and no body changes.
struct Stage {
    /// The [`Mentioned::version`] it is for.
    version: usize,
    plain: BTreeSet<TypeDeclId>,
    /// What [`with_handles`] gives for each local function.
    scans: Vec<(FunDeclId, Rc<Scan>)>,
    /// See [`ran_drops`].
    ran_drops: BTreeSet<(FunDeclId, FunDeclId)>,
    /// See [`clones`].
    clones: BTreeMap<FunDeclId, BTreeSet<Use>>,
    /// The functions that call each `clone` for these.
    cloners: BTreeMap<FunDeclId, Vec<FunDeclId>>,
    /// See [`holders`].
    held: BTreeMap<TypeInst, TypeDeclId>,
    /// What keeps each function in Rust by itself, when nothing is outlined
    /// or overridden.
    kept: BTreeMap<FunDeclId, Vec<Blocker>>,
    /// The functions of leaves that nothing else keeps in Rust.
    portable_leaves: BTreeSet<FunDeclId>,
    /// The accessors each function's body needs.
    accesses: BTreeMap<FunDeclId, BTreeSet<(TypeInst, Access)>>,
    /// The statements that use a handle's fields in a way no accessor serves.
    opaque: BTreeMap<FunDeclId, Vec<SpanData>>,
    /// The mentioned functions that are a [`foreign_initializer`].
    initializers: Vec<FunDeclId>,
    /// What finding all but `scans` noted.
    noted: Option<Box<Noted>>,
}

impl Memo {
    /// Forgets what was found in the functions `changed`, whose bodies did.
    pub(crate) fn forget(&mut self, changed: &BTreeSet<FunDeclId>) {
        for handled in self.handled.get_mut().values() {
            let mut outlined = handled.outlined.borrow_mut();
            outlined.retain(|(f, ..), _| !changed.contains(f));
        }
    }

    /// Starts a boundary, for which the shim could not make `rejected`.
    fn start(&self, rejected: &BTreeMap<(FunDeclId, String), String>) {
        self.boundaries.set(self.boundaries.get() + 1);
        if *self.rejected.borrow() != *rejected {
            for handled in self.handled.borrow().values() {
                handled.outlined.borrow_mut().clear();
            }
            self.rejected.borrow_mut().clone_from(rejected);
        }
    }

    /// Forgets the handles the boundary did not have: the next is not
    /// likely to.
    fn end(&self) {
        let now = self.boundaries.get();
        let mut handled = self.handled.borrow_mut();
        handled.retain(|_, h| h.used.get() == now);
    }

    fn handled(&self, bound_types: &BTreeMap<TypeInst, Vec<Blocker>>) -> Rc<Handled> {
        let mut handled = self.handled.borrow_mut();
        let handles = bound_types.keys().cloned().collect();
        let handled = handled.entry(handles).or_default();
        handled.used.set(self.boundaries.get());
        Rc::clone(handled)
    }
}

/// What a boundary is found in.
struct Program<'a, 'c> {
    cx: &'a Cx<'c>,
    ov: &'a Overrides,
    open: &'a dyn Fn(TypeDeclId) -> bool,
    local_fns: &'a [&'c FunDecl],
    mentioned: &'a Mentioned,
    traits: &'a TraitImpls,
    /// The local functions that name each changing static.
    statics: BTreeMap<GlobalDeclId, BTreeSet<FunDeclId>>,
    /// What the binary's `main` reaches.
    reached: Option<BTreeSet<FunDeclId>>,
    /// The functions that a caller only passes to others, with those.
    passed: OnceCell<Vec<(FunDeclId, &'a BTreeSet<FunDeclId>)>>,
}

impl<'a> Program<'a, '_> {
    fn passed(&self) -> &[(FunDeclId, &'a BTreeSet<FunDeclId>)] {
        self.passed.get_or_init(|| {
            let uses = self.mentioned.uses.iter();
            let passed = uses.flat_map(|(callee, us)| {
                let to = us.iter().filter_map(|u| u.passed_to.as_ref());
                to.map(|to| (*callee, to))
            });
            passed.collect()
        })
    }

    /// The stage of `handled`, whose handles are `bound_types`.
    fn stage(
        &self,
        handled: &Handled,
        bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
        scans: &Scans<Scan>,
    ) -> Rc<Stage> {
        let (cx, mentioned) = (self.cx, self.mentioned);
        let old = handled.stage.borrow().clone();
        if let Some(old) = &old
            && old.version == mentioned.version
        {
            if let Some(noted) = &old.noted {
                noted.again(cx);
            }
            return Rc::clone(old);
        }
        let ((plain, clones, ran_drops, held), noted) = Noted::of(cx, || {
            (
                plain_types(cx, bound_types, &mentioned.pointed_to, self.open),
                clones(&mentioned.uses, &mentioned.copied, bound_types),
                ran_drops(cx, &mentioned.dropped, bound_types),
                holders(cx, &mentioned.type_uses, bound_types),
            )
        });
        // What crosses is the same until a type is bound or stops being plain.
        if old.is_some_and(|old| old.plain != plain) {
            handled.crossed.borrow_mut().clear();
            handled.outlined.borrow_mut().clear();
        }
        let access = AccessCx {
            cx,
            bound_types,
            plain: &plain,
            open: self.open,
            traits: self.traits,
        };
        let types = scans.types(bound_types.keys(), plain.iter());
        let scan = |d: &&FunDecl| {
            let fixed = || fixed_blockers(cx, d);
            let scan = scans.of(cx, d, &types, fixed, |fixed| {
                with_handles(cx, d, fixed, &access)
            });
            (d.def_id, scan)
        };
        let scans: Vec<_> = self.local_fns.iter().map(scan).collect();
        let (mut kept, mut portable_leaves) = (BTreeMap::new(), BTreeSet::new());
        let (mut accesses, mut opaque) = (BTreeMap::new(), BTreeMap::new());
        for (id, scan) in &scans {
            let (blockers, needs, sites) = &**scan;
            if !sites.is_empty() {
                opaque.insert(*id, sites.clone());
            }
            if !needs.is_empty() {
                accesses.insert(*id, needs.clone());
            }
            let leaf = mentioned.leaves.contains(id);
            if leaf && blockers.is_empty() {
                portable_leaves.insert(*id);
            }
            if leaf {
                kept.insert(*id, vec![Blocker::Leaf]);
            } else if !blockers.is_empty() {
                kept.insert(*id, blockers.clone());
            }
        }
        let mut cloners: BTreeMap<FunDeclId, Vec<FunDeclId>> = BTreeMap::new();
        for (clone, us) in &clones {
            for u in us {
                cloners.entry(u.caller).or_default().push(*clone);
            }
        }
        let mentions = mentioned.uses.keys().chain(clones.keys());
        let initializers = mentions.filter(|f| foreign_initializer(cx, **f));
        let stage = Rc::new(Stage {
            version: mentioned.version,
            initializers: initializers.copied().collect(),
            ran_drops,
            held,
            noted,
            plain,
            scans,
            clones,
            cloners,
            kept,
            portable_leaves,
            accesses,
            opaque,
        });
        *handled.stage.borrow_mut() = Some(Rc::clone(&stage));
        stage
    }
}

/// `open` says which local types the bindings can build and take apart
/// (see [`plain_types`]); `outline` finds the statements of a function
/// that hold every call of it to the given callees.
pub(crate) fn compute(
    cx: &Cx,
    ov: &Overrides,
    open: &dyn Fn(TypeDeclId) -> bool,
    outline: FindOutlines,
    (scans, memo): (&Scans<Scan>, &Memo),
    mentioned: &Mentioned,
) -> Boundary {
    let k = cx.k;
    memo.start(&ov.outlines);
    let local_fns: Vec<&FunDecl> = k
        .fun_decls
        .iter()
        .filter(|d| d.item_meta.is_local)
        .collect();
    let mut bound_types: BTreeMap<TypeInst, Vec<Blocker>> = BTreeMap::new();
    for d in k.type_decls.iter().filter(|d| d.item_meta.is_local) {
        let blockers = type_blockers(cx, d.def_id);
        if !blockers.is_empty() {
            bound_types.insert(Inst::whole(d.def_id), blockers);
        }
    }
    for t in &cx.conventions.static_refs {
        bound_types.insert(Inst::whole(*t), vec![Blocker::Leaf]);
    }
    let traits = TraitImpls::new(cx);
    let reached = crate::emit::binary_main(cx).map(|main| {
        let mut cloners: BTreeMap<FunDeclId, Vec<FunDeclId>> = BTreeMap::new();
        for c in &*mentioned.copied {
            for f in &c.by {
                cloners.entry(*f).or_default().push(c.clone);
            }
        }
        let callees = |f| [mentioned.callees.get(&f), cloners.get(&f)];
        closure(main, |f| {
            callees(f).into_iter().flatten().flatten().copied()
        })
    });
    let program = Program {
        cx,
        ov,
        open,
        local_fns: &local_fns,
        mentioned,
        traits: &traits,
        statics: crate::statics::readers(cx, &local_fns, &mentioned.globals),
        reached,
        passed: OnceCell::new(),
    };
    let mut freed = BTreeSet::new();
    let mut bound_for = vec![];
    // Binding a type blocks the functions that read its fields, which may
    // need more types bound, so this runs until no new type is needed.
    loop {
        let handled = memo.handled(&bound_types);
        let stage = program.stage(&handled, &bound_types, scans);
        let at = At {
            program: &program,
            bound_types: &bound_types,
            handled: &handled,
            stage: &stage,
        };
        // Outlining a function ports it, which can leave its callers kept
        // only for calls to it, so this runs until no new outline is found.
        let mut outlines: BTreeMap<FunDeclId, Vec<Outline>> = BTreeMap::new();
        let mut not_outlined = BTreeMap::new();
        let climb = loop {
            let climb = climb(&at, &outlines, &freed);
            if !climb.asked.is_empty() {
                break climb;
            }
            if !climb.freed.is_empty() {
                freed.extend(climb.freed);
                continue;
            }
            let mut found_now: BTreeMap<FunDeclId, Vec<Outline>> = BTreeMap::new();
            for (id, blockers) in &climb.unportable {
                let mut callees = BTreeSet::new();
                let outlines_could_hold = blockers.iter().all(|b| {
                    if let Blocker::Calls(f) = b {
                        callees.insert(*f);
                    }
                    matches!(b, Blocker::Calls(_) | Blocker::Holed | Blocker::Opaque(_))
                });
                if !outlines_could_hold || outlines.contains_key(id) {
                    continue;
                }
                let holes = match ov.holes.get(id) {
                    Some(h) => h.sites.clone(),
                    None => Some(vec![]),
                };
                let Some(mut sites) = holes else {
                    continue;
                };
                sites.extend(stage.opaque.get(id).into_iter().flatten());
                let key = (*id, callees, sites);
                let known = handled.outlined.borrow().get(&key).map(|(found, noted)| {
                    if let Some(noted) = noted {
                        noted.again(cx);
                    }
                    found.clone()
                });
                let found = known.unwrap_or_else(|| {
                    let (id, callees, sites) = &key;
                    let accept = |o: &Outline| {
                        if let Some(why) = ov.outlines.get(&(*id, o.source.clone())) {
                            return Err(format!("its outline is rejected: {why}"));
                        }
                        outline_crosses(cx, o, &bound_types, &stage.plain)
                    };
                    let d = &k.fun_decls[*id];
                    let (found, noted) = Noted::of(cx, || outline(d, callees, sites, &accept));
                    let mut outlined = handled.outlined.borrow_mut();
                    outlined.insert(key, (found.clone(), noted));
                    found
                });
                match found {
                    Ok(o) => {
                        found_now.insert(*id, o);
                    }
                    Err(why) => {
                        not_outlined.insert(*id, why);
                    }
                }
            }
            if found_now.is_empty() {
                break climb;
            }
            // A callee that ports with an outline of its own leaves its
            // callers less to outline, so callees go first.
            let ids: BTreeSet<FunDeclId> = found_now.keys().copied().collect();
            let leaf = |o: &[Outline]| o.iter().all(|o| o.callees.is_disjoint(&ids));
            if found_now.values().any(|o| leaf(o)) {
                found_now.retain(|_, o| leaf(o));
            }
            for (id, o) in found_now {
                not_outlined.remove(&id);
                outlines.insert(id, o);
            }
        };
        let mut asked = climb.asked.clone();
        asked.extend(bound_types.keys().filter_map(|t| {
            let seen = cx.conventions.static_refs.contains(&t.id);
            (t.is_whole() && !seen && is_only_static(cx, t.id))
                .then_some(Convention::StaticRef(t.id))
        }));
        if !asked.is_empty() {
            memo.end();
            return Boundary {
                conventions: asked,
                ..Boundary::default()
            };
        }
        let mut needed: BTreeMap<TypeInst, Vec<Blocker>> = BTreeMap::new();
        let crosses: BTreeMap<FnInst, Rc<Crossable>> = climb.crosses.into_iter().collect();
        for (f, c) in &crosses {
            if let Crossable::NeedsTypes(ts) = &**c {
                for t in ts {
                    needed
                        .entry(t.clone())
                        .or_default()
                        .push(Blocker::Handle(f.id));
                }
            }
        }
        for (t, held) in &stage.held {
            let holds = Blocker::Holds(*held);
            needed.entry(t.clone()).or_default().push(holds);
        }
        if needed.is_empty() {
            let mut b = finish(climb.unportable, crosses, &climb.formats, &at);
            outlines.retain(|id, _| !b.unportable.contains_key(id));
            b.outlines = outlines;
            b.not_outlined = not_outlined;
            b.bound_for = bound_for;
            b.overrides = ov.clone();
            b.by_value.clone_from(&stage.plain);
            b.bound_types = bound_types;
            memo.end();
            return b;
        }
        let mut new = vec![];
        for (t, bs) in needed {
            if let Some(Blocker::Handle(f)) = bs.first() {
                let calls = calls_to_cause(*f, &climb.unportable, &outlines);
                let last = calls.last().and_then(|f| climb.unportable.get(f));
                let why = last.cloned().unwrap_or_default();
                bound_for.push(FirstBound {
                    class: t.clone(),
                    calls,
                    why,
                });
            }
            new.push((t, bs));
        }
        bound_types.extend(new);
    }
}

/// Those of `type_uses`, uses of generic types, that hold a use of another
/// that is bound, with that other. The class of such a type has a field for any use of the other,
/// which can't hold the handle.
fn holders(
    cx: &Cx,
    type_uses: &[TypeDeclRef],
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
) -> BTreeMap<TypeInst, TypeDeclId> {
    let uses: BTreeSet<TypeDeclId> = bound_types
        .keys()
        .filter(|t| !t.is_whole())
        .map(|t| t.id)
        .collect();
    let may_hold: BTreeMap<TypeDeclId, Vec<Ty>> =
        cx.k.type_decls
            .iter()
            .filter(|d| {
                !d.generics.types.is_empty()
                    && !matches!(
                        d.src,
                        TypeSource::Closure { .. } | TypeSource::VTable { .. }
                    )
                    && !bound_types.contains_key(&Inst::whole(d.def_id))
            })
            .filter_map(|d| {
                let mut fields = field_types(cx, d.def_id);
                fields.retain(|t| {
                    let mut generic = false;
                    t.visit_once(|r: &TypeDeclRef| {
                        generic |= uses.contains(&r.id) && inst::type_use(cx, r).is_none();
                    });
                    generic
                });
                (!fields.is_empty()).then_some((d.def_id, fields))
            })
            .collect();
    let mut out = BTreeMap::new();
    if may_hold.is_empty() {
        return out;
    }
    for r in type_uses {
        if let Some(fields) = may_hold.get(&r.id)
            && let Some(of) = inst::type_use(cx, r)
            && !bound_types.contains_key(&of)
            && !out.contains_key(&of)
        {
            let mut held = None;
            for t in fields {
                inst::instantiate(t.clone(), &r.generics).visit_once(|r: &TypeDeclRef| {
                    if uses.contains(&r.id)
                        && inst::type_use(cx, r).is_some_and(|t| bound_types.contains_key(&t))
                    {
                        held = Some(r.id);
                    }
                });
            }
            out.extend(held.map(|held| (of, held)));
        }
    }
    out
}

/// The shortest calls from `f` to a function kept in Rust for more than its
/// calls.
fn calls_to_cause(
    f: FunDeclId,
    unportable: &BTreeMap<FunDeclId, Vec<Blocker>>,
    outlines: &BTreeMap<FunDeclId, Vec<Outline>>,
) -> Vec<FunDeclId> {
    let mut caller = BTreeMap::from([(f, f)]);
    let mut work = std::collections::VecDeque::from([f]);
    while let Some(at) = work.pop_front() {
        let blockers = unportable.get(&at);
        let called = blockers.into_iter().flatten().filter_map(|b| match b {
            Blocker::Calls(g) => Some(*g),
            _ => None,
        });
        let outlined = outlines.get(&at).filter(|_| blockers.is_none());
        let outlined = outlined.into_iter().flatten().flat_map(|o| &o.callees);
        let called: Vec<FunDeclId> = called.chain(outlined.copied()).collect();
        if blockers.is_some_and(|bs| called.len() < bs.len()) {
            let mut calls = vec![at];
            while let Some(&from) = calls.last().and_then(|f| caller.get(f))
                && Some(&from) != calls.last()
            {
                calls.push(from);
            }
            calls.reverse();
            return calls;
        }
        for g in called {
            caller.entry(g).or_insert_with(|| {
                work.push_back(g);
                at
            });
        }
    }
    vec![f]
}

/// What keeps a function in Rust by itself, the accessors its body needs, and
/// the statements no accessor serves.
pub(crate) type Scan = (Vec<Blocker>, BTreeSet<(TypeInst, Access)>, Vec<SpanData>);

/// Whether the type `id` qualifies for [`Convention::StaticRef`].
fn is_only_static(cx: &Cx, id: TypeDeclId) -> bool {
    cx.only_static
        .borrow_mut()
        .get_or_insert_with(|| {
            let k = cx.k;
            let mut out = BTreeSet::new();
            let mut add = |t: &Ty| {
                t.visit_once(|t: &Ty| {
                    if let TyKind::Ref(Region::Static, inner, RefKind::Shared) = t.kind()
                        && let TyKind::Adt(r) = inner.kind()
                        && matches!(cx.adt(r), Adt::Struct(_) | Adt::DataEnum(_))
                        && inst::type_use(cx, r).is_some_and(|t| t.is_whole())
                        && k.type_decls[r.id].generics.regions.is_empty()
                        && !cx.has_clone(r.id)
                        && frozen(cx, inner)
                    {
                        out.insert(r.id);
                    }
                });
            };
            for d in &k.fun_decls {
                add(&d.signature.output);
            }
            for d in &k.global_decls {
                add(&d.ty);
            }
            out
        })
        .contains(&id)
}

pub(crate) fn in_leaf(cx: &Cx, ov: &Overrides, id: impl Into<ItemId>) -> bool {
    if ov.leaves.is_empty() {
        return false;
    }
    let path = cx.item_key(id);
    path.match_indices("::")
        .map(|(end, _)| &path[..end])
        .chain([path.as_str()])
        .any(|prefix| ov.leaves.contains(prefix))
}

/// Where a boundary is sought: the types that are handles, and what holds
/// while they are.
struct At<'a, 'p, 'c> {
    program: &'a Program<'p, 'c>,
    bound_types: &'a BTreeMap<TypeInst, Vec<Blocker>>,
    handled: &'a Handled,
    stage: &'a Stage,
}

impl<'a> At<'a, '_, '_> {
    /// The mentions of `f`, with the calls of it as a `clone` (see [`clones`]).
    fn uses(&self, f: FunDeclId) -> Option<&'a BTreeSet<Use>> {
        let clones = self.stage.clones.get(&f);
        clones.or_else(|| self.program.mentioned.uses.get(&f))
    }

    /// Every function that has mentions, with them.
    fn all_uses(&self) -> impl Iterator<Item = (FunDeclId, &'a BTreeSet<Use>)> {
        let clones = &self.stage.clones;
        let rest = self.program.mentioned.uses.iter();
        let rest = rest.filter(|(f, _)| !clones.contains_key(f));
        rest.chain(clones).map(|(f, us)| (*f, us))
    }

    fn crossable(&self, i: &FnInst) -> Rc<Crossable> {
        let cx = self.program.cx;
        if let Some(why) = self.program.ov.opaque.get(i) {
            return Rc::new(Crossable::No(why.clone()));
        }
        if let Some((known, noted)) = self.handled.crossed.borrow().get(i) {
            if let Some(noted) = noted {
                noted.again(cx);
            }
            return Rc::clone(known);
        }
        let (bound_types, plain) = (self.bound_types, &self.stage.plain);
        let (c, noted) = Noted::of(cx, || crossable(cx, i, bound_types, plain));
        let c = Rc::new(c);
        let mut crossed = self.handled.crossed.borrow_mut();
        crossed.insert(i.clone(), (Rc::clone(&c), noted.map(Rc::from)));
        c
    }

    fn access(&self) -> AccessCx<'a, '_> {
        AccessCx {
            cx: self.program.cx,
            bound_types: self.bound_types,
            plain: &self.stage.plain,
            open: self.program.open,
            traits: self.program.traits,
        }
    }
}

struct Climb {
    unportable: BTreeMap<FunDeclId, Vec<Blocker>>,
    /// Whether the uses of those that ported code may make can cross.
    crosses: FxHashMap<FnInst, Rc<Crossable>>,
    /// The accessors each function needs in place of calls that format.
    formats: BTreeMap<FunDeclId, BTreeSet<(TypeInst, Access)>>,
    /// The functions of leaves that can't cross and that ported code calls.
    /// They are ported too, where nothing else keeps them in Rust.
    freed: BTreeSet<FunDeclId>,
    asked: BTreeSet<Convention>,
}

/// The unportable functions at `at`: those with a blocker, then the callers
/// of each one through a use whose signature can't cross.
fn climb(
    at: &At,
    outlines: &BTreeMap<FunDeclId, Vec<Outline>>,
    freed: &BTreeSet<FunDeclId>,
) -> Climb {
    let (program, stage) = (at.program, at.stage);
    let (cx, ov, mentioned) = (program.cx, program.ov, program.mentioned);
    let reached = program.reached.as_ref();
    let mut unportable = stage.kept.clone();
    let mut portable_leaves = Cow::Borrowed(&stage.portable_leaves);
    // The stage has what keeps the rest in Rust.
    let overridden = ov.unported.keys().chain(ov.holes.keys());
    for id in outlines.keys().chain(overridden).chain(freed) {
        let Ok(scan) = stage.scans.binary_search_by_key(id, |(f, _)| *f) else {
            continue;
        };
        let outlined = outlines.contains_key(id);
        let mut blockers = stage.scans[scan].1.0.clone();
        if outlined {
            blockers.retain(|b| !matches!(b, Blocker::Opaque(_)));
        }
        if ov.unported.contains_key(id) {
            blockers.push(Blocker::Unported);
        }
        if ov.holes.contains_key(id) && !outlined {
            blockers.push(Blocker::Holed);
        }
        let leaf = mentioned.leaves.contains(id) && !freed.contains(id);
        let portable = leaf && blockers.is_empty();
        if leaf {
            blockers = vec![Blocker::Leaf];
        }
        if portable && !portable_leaves.contains(id) {
            portable_leaves.to_mut().insert(*id);
        } else if !portable && portable_leaves.contains(id) {
            portable_leaves.to_mut().remove(id);
        }
        if blockers.is_empty() {
            unportable.remove(id);
        } else {
            unportable.insert(*id, blockers);
        }
    }
    for f in &stage.initializers {
        unportable.insert(*f, vec![Blocker::NoBody]);
    }
    let in_rust: BTreeSet<FunDeclId> = unportable.keys().copied().collect();
    let mut work: Vec<FunDeclId> = unportable.keys().rev().copied().collect();
    let mut crosses: FxHashMap<FnInst, Rc<Crossable>> = FxHashMap::default();
    // Types become handles for what `main` reaches, not for the rest, such
    // as tests.
    let matters = |f: FunDeclId| reached.is_none_or(|r| r.contains(&f));
    let mut asked = BTreeSet::new();
    let mut cross = |i: &FnInst, caller: FunDeclId| -> bool {
        if !crosses.contains_key(i) {
            crosses.insert(i.clone(), at.crossable(i));
        }
        match &*crosses[i] {
            Crossable::Yes => true,
            Crossable::NeedsTypes(_) => matters(caller),
            Crossable::Asks(how, _) => {
                if matters(caller) {
                    asked.insert(*how);
                }
                false
            }
            Crossable::No(_) => false,
        }
    };
    // The calls that ported code leaves to run in Rust; `drop` says whether
    // the callee, `id`, is a `Drop::drop`.
    let runs_in_rust = |u: &Use, id: FunDeclId, drop: bool| {
        let outlined = |os: &Vec<Outline>| os.iter().any(|o| o.callees.contains(&id));
        let by_handle = drop && !stage.ran_drops.contains(&(u.caller, id));
        by_handle
            || outlines.get(&u.caller).is_some_and(outlined)
            || u.passed_to
                .as_ref()
                .is_some_and(|to| to.is_subset(&in_rust))
    };
    let access = at.access();
    let mut formats: BTreeMap<FunDeclId, BTreeSet<(TypeInst, Access)>> = BTreeMap::new();
    let mut newly_freed = BTreeSet::new();
    while let Some(id) = work.pop().or_else(|| {
        share_statics(at, outlines, &mut unportable, &mut work);
        work.pop()
    }) {
        if !is_generic(cx, id) {
            cross(&Inst::whole(id), id);
        }
        let drop = mentioned.drops.contains(&id);
        for u in at.uses(id).into_iter().flatten() {
            if runs_in_rust(u, id, drop) {
                continue;
            }
            if u.inst.as_ref().is_some_and(|i| cross(i, u.caller)) {
                continue;
            }
            if let Some(a) = access.fmt_access(id, u.inst.as_ref()) {
                formats.entry(u.caller).or_default().insert(a);
                continue;
            }
            if !unportable.contains_key(&u.caller)
                && matters(u.caller)
                && portable_leaves.contains(&id)
            {
                newly_freed.insert(id);
                continue;
            }
            let blockers = unportable.entry(u.caller).or_default();
            if blockers.is_empty() {
                work.push(u.caller);
            }
            // Each function is worked on once, and its uses by one caller
            // follow each other.
            if blockers.last() != Some(&Blocker::Calls(id)) {
                blockers.push(Blocker::Calls(id));
            }
        }
    }
    // Nothing needs a binding of what only Rust calls.
    let mut called: FxHashSet<&FnInst> = FxHashSet::default();
    for id in unportable.keys() {
        let drop = mentioned.drops.contains(id);
        for u in at.uses(*id).into_iter().flatten() {
            if !unportable.contains_key(&u.caller) && !runs_in_rust(u, *id, drop) {
                called.extend(&u.inst);
            }
        }
    }
    let entry = |i: &FnInst, c: &Crossable| {
        at.uses(i.id).is_none() && (reached.is_none() || *c == Crossable::Yes)
    };
    crosses.retain(|i, c| {
        called.contains(i) || entry(i, c) || matches!(**c, Crossable::No(_) | Crossable::Asks(..))
    });
    Climb {
        unportable,
        crosses,
        formats,
        freed: newly_freed,
        asked,
    }
}

/// Moves every function that names a changing static to Rust, and into `work`,
/// once Rust reaches that static.
fn share_statics(
    at: &At,
    outlines: &BTreeMap<FunDeclId, Vec<Outline>>,
    unportable: &mut BTreeMap<FunDeclId, Vec<Blocker>>,
    work: &mut Vec<FunDeclId>,
) {
    let (program, stage) = (at.program, at.stage);
    let cx = program.cx;
    if program.statics.is_empty() {
        return;
    }
    let mut reached: BTreeSet<FunDeclId> = unportable.keys().copied().collect();
    for (callee, to) in program.passed() {
        if !to.is_empty() && to.iter().all(|f| unportable.contains_key(f)) {
            reached.insert(*callee);
        }
    }
    let mut named = BTreeSet::new();
    for (f, outlines) in outlines {
        let (fns, globals) = crate::statics::outlined(cx, &cx.k.fun_decls[*f], outlines);
        reached.extend(fns);
        named.extend(globals);
    }
    let mut next: Vec<FunDeclId> = reached.iter().copied().collect();
    while let Some(f) = next.pop() {
        let callees = [program.mentioned.callees.get(&f), stage.cloners.get(&f)];
        for g in callees.into_iter().flatten().flatten() {
            if reached.insert(*g) {
                next.push(*g);
            }
        }
    }
    for (g, readers) in &program.statics {
        let foreign = !cx.k.global_decls[*g].item_meta.is_local;
        if !foreign && !named.contains(g) && readers.is_disjoint(&reached) {
            continue;
        }
        for f in readers {
            if !unportable.contains_key(f) {
                unportable.insert(*f, vec![Blocker::Static(*g)]);
                work.push(*f);
            }
        }
    }
}

pub(crate) fn is_generic(cx: &Cx, id: FunDeclId) -> bool {
    let g = &cx.k.fun_decls[id].generics;
    !g.types.is_empty() || !g.const_generics.is_empty()
}

/// The boundary for what a climb found: `formats` has its [`Climb::formats`].
fn finish(
    unportable: BTreeMap<FunDeclId, Vec<Blocker>>,
    crosses: BTreeMap<FnInst, Rc<Crossable>>,
    formats: &BTreeMap<FunDeclId, BTreeSet<(TypeInst, Access)>>,
    at: &At,
) -> Boundary {
    let mut out = Boundary::default();
    for (f, needs) in at.stage.accesses.iter().chain(formats) {
        if !unportable.contains_key(f) {
            out.accessors.extend(needs.iter().cloned());
        }
    }
    for (id, mut blockers) in unportable {
        blockers.sort();
        out.unportable.insert(id, blockers);
    }
    for (i, c) in crosses {
        match &*c {
            Crossable::No(why) | Crossable::Asks(_, why) => {
                if at.uses(i.id).is_none() {
                    out.unbindable.insert(i.id, why.clone());
                }
                out.uncrossable.insert(i, why.clone());
            }
            Crossable::Yes | Crossable::NeedsTypes(_) => {
                let blockers = out.unportable[&i.id].clone();
                out.bound_fns.insert(i, blockers);
            }
        }
    }
    for (callee, us) in at.all_uses() {
        for u in us {
            out.callees.entry(u.caller).or_default().insert(callee);
            if let Some(to) = &u.passed_to {
                out.passed.insert((u.caller, callee), to.clone());
            }
            if let Some(i) = &u.inst
                && out.bound_fns.contains_key(i)
                && !out.in_rust(u.caller)
            {
                out.callers.entry(u.caller).or_default().insert(i.clone());
            }
        }
    }
    out
}

/// What the binary's `main` reaches through the call graph: the functions
/// that run as BAML, and those that stay in Rust.
pub(crate) struct Reach {
    pub ported: BTreeSet<FunDeclId>,
    pub rust: BTreeSet<FunDeclId>,
}

/// The functions `main` reaches. A function kept in Rust counts once and
/// is not followed: what it calls runs in Rust too.
pub(crate) fn reach(cx: &Cx, b: &Boundary) -> Option<Reach> {
    let main = crate::emit::binary_main(cx)?;
    let all = closure(main, |f| b.callees.get(&f).into_iter().flatten().copied());
    let mut ported = BTreeSet::new();
    let mut work = vec![main];
    while let Some(f) = work.pop() {
        if b.in_rust(f) || !ported.insert(f) {
            continue;
        }
        // What `f` only passes to Rust runs there.
        let runs = |g: &FunDeclId| {
            !b.passed
                .get(&(f, *g))
                .is_some_and(|to| to.iter().all(|c| b.in_rust(*c)))
        };
        let callees = b.callees.get(&f).into_iter().flatten().copied();
        work.extend(callees.filter(runs));
    }
    let rust = all.difference(&ported).copied().collect();
    Some(Reach { ported, rust })
}

/// `main` and all that `callees` leads to from it.
fn closure<I: Iterator<Item = FunDeclId>>(
    main: FunDeclId,
    callees: impl Fn(FunDeclId) -> I,
) -> BTreeSet<FunDeclId> {
    let mut all = BTreeSet::from([main]);
    let mut work = vec![main];
    while let Some(f) = work.pop() {
        for g in callees(f) {
            if all.insert(g) {
                work.push(g);
            }
        }
    }
    all
}

fn is_arch(key: &str) -> bool {
    ARCH_PREFIXES.iter().any(|p| key.starts_with(p))
}

fn type_blockers(cx: &Cx, id: TypeDeclId) -> Vec<Blocker> {
    let d = &cx.k.type_decls[id];
    if let TypeSource::VTable { .. } = d.src {
        return vec![];
    }
    let mut out = BTreeSet::new();
    if let TypeDeclKind::Union(_) = d.kind {
        out.insert(Blocker::Union(id));
    }
    if !matches!(d.src, TypeSource::Closure { .. }) {
        d.kind.visit_once(|t: &Ty| {
            if let TyKind::RawPtr(..) = t.kind() {
                out.insert(Blocker::RawPtr);
            }
        });
    }
    d.kind.visit_once(|t: &TypeDeclId| {
        if is_arch(&cx.item_key(*t)) {
            out.insert(Blocker::SimdTy(*t));
        }
    });
    out.into_iter().collect()
}

/// What keeps `d` in Rust whatever types are bound.
fn fixed_blockers(cx: &Cx, d: &FunDecl) -> Scan {
    let k = cx.k;
    let Body::Structured(body) = &d.body else {
        return (vec![Blocker::NoBody], BTreeSet::new(), vec![]);
    };
    let mut out = BTreeSet::new();
    let mut raw = false;
    d.visit_once(|t: &Ty| raw |= matches!(t.kind(), TyKind::RawPtr(..)));
    if raw && !crate::newtypes::only_recasts(cx, d, body) {
        out.insert(Blocker::RawPtr);
    }
    d.visit_once(|t: &TypeDeclId| {
        if is_arch(&cx.item_key(*t)) {
            out.insert(Blocker::SimdTy(*t));
        }
        if let Some(TypeDeclKind::Union(_)) = k.type_decls.get(*t).map(|d| &d.kind) {
            out.insert(Blocker::Union(*t));
        }
    });
    body.dyn_visit_in_body(|s: &StatementKind| {
        if let StatementKind::InlineAsm { .. } = s {
            out.insert(Blocker::InlineAsm);
        }
    });
    body.visit_once(|c: &CastKind| {
        if let CastKind::Transmute(_) = c {
            out.insert(Blocker::Transmute);
        }
    });
    body.visit_once(|f: &FunDeclId| {
        let Some(callee) = k.fun_decls.get(*f) else {
            return;
        };
        match &callee.body {
            Body::Extern { .. } => {
                out.insert(Blocker::Ffi(*f));
            }
            // A use that `byte_compares` left has raw pointers.
            Body::Intrinsic { name, .. } if name == crate::byte_compares::COMPARE_BYTES => {}
            Body::Intrinsic { .. } => {
                out.insert(Blocker::Intrinsic(*f));
            }
            _ if is_arch(&cx.item_key(*f)) => {
                out.insert(Blocker::Intrinsic(*f));
            }
            _ => {}
        }
    });
    body.dyn_visit_in_body(|r: &Rvalue| {
        if let Rvalue::UnaryOp(UnOp::Cast(CastKind::Transmute(_)), _) = r {
            out.insert(Blocker::Transmute);
        }
    });
    (out.into_iter().collect(), BTreeSet::new(), vec![])
}

/// What keeps `d` in Rust, which is `fixed` and how it uses handles, the
/// accessors its body needs, and the statements that use the fields of a
/// handle.
fn with_handles(cx: &Cx, d: &FunDecl, fixed: &Scan, access: &AccessCx) -> Scan {
    let bound_types = access.bound_types;
    let Body::Structured(body) = &d.body else {
        return fixed.clone();
    };
    let mut out: BTreeSet<Blocker> = fixed.0.iter().cloned().collect();
    let mut blocked = BTreeSet::new();
    let mut needs = access.body(body, &mut out, &mut blocked);
    let makes = |r: &Rvalue| match r {
        Rvalue::Aggregate(AggregateKind::Adt(r, v, _), fields) if is_handle(cx, bound_types, r) => {
            Some((r.id, access.make(r, *v, fields)))
        }
        _ => None,
    };
    let builds = |r: &Rvalue| makes(r).and_then(|(id, by)| by.is_none().then_some(id));
    body.dyn_visit_in_body(|r: &Rvalue| {
        out.extend(builds(r).map(Blocker::Opaque));
        needs.extend(makes(r).and_then(|(_, by)| by));
    });
    let opaque = |p: &Place| blocked.contains(&addr(p));
    let hit = |s: &charon_lib::ast::llbc_ast::Statement| {
        let mut hit = false;
        s.dyn_visit_in_body(|p: &Place| hit |= opaque(p));
        s.dyn_visit_in_body(|r: &Rvalue| hit |= builds(r).is_some());
        hit
    };
    let mut sites = vec![];
    crate::outline::leaf_spans(&body.body, &hit, &opaque, &mut sites);
    (out.into_iter().collect(), needs, sites)
}

/// What tells places apart: the visitors hand out a body's own nodes.
fn addr(p: &Place) -> usize {
    std::ptr::from_ref(p) as usize
}

/// What decides which reads of a handle an accessor can serve.
struct AccessCx<'c, 'a> {
    cx: &'c Cx<'a>,
    bound_types: &'c BTreeMap<TypeInst, Vec<Blocker>>,
    plain: &'c BTreeSet<TypeDeclId>,
    open: &'c dyn Fn(TypeDeclId) -> bool,
    traits: &'c TraitImpls,
}

/// Local types with a `Drop` impl, and the `fmt` method of
/// each `Display` and `Debug` impl.
struct TraitImpls {
    drop: BTreeSet<TypeDeclId>,
    /// The impl's `Self` type, and whether the impl is `Debug`'s.
    fmt: BTreeMap<FunDeclId, (Ty, bool)>,
}

impl TraitImpls {
    fn new(cx: &Cx) -> Self {
        let of = |key: &str| -> BTreeSet<TypeDeclId> {
            cx.k.trait_impls
                .iter()
                .filter(|imp| cx.item_key(imp.impl_trait.id) == key)
                .filter_map(
                    |imp| match imp.impl_trait.generics.types.iter().next()?.kind() {
                        TyKind::Adt(r) => Some(r.id),
                        _ => None,
                    },
                )
                .collect()
        };
        let fmt =
            cx.k.trait_impls
                .iter()
                .filter_map(|imp| {
                    let debug = match cx.item_key(imp.impl_trait.id).as_str() {
                        "core::fmt::Display" => false,
                        "core::fmt::Debug" => true,
                        _ => return None,
                    };
                    let self_ty = imp.impl_trait.generics.types.iter().next()?.clone();
                    let m = imp.methods.iter().next()?.skip_binder.id;
                    Some((m, (self_ty, debug)))
                })
                .collect();
        TraitImpls {
            drop: of("core::ops::drop::Drop"),
            fmt,
        }
    }
}

/// Whether the shim can copy a borrowed value of `t`: it has a `Clone`, or
/// is data in `plain`, which the shim copies field by field.
fn can_copy(cx: &Cx, t: &Ty, plain: &BTreeSet<TypeDeclId>) -> bool {
    can_clone(cx, t) || plain_field(cx, t, plain)
}

/// Whether a value of `t` can be cloned.
pub(crate) fn can_clone(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Scalar(_) | TyKind::Never => true,
        TyKind::Ref(_, _, RefKind::Shared) => true,
        TyKind::Array(e, ..) => can_clone(cx, e),
        TyKind::Adt(r) => {
            let args = || r.generics.types.iter().all(|a| can_clone(cx, a));
            match cx.adt(r) {
                Adt::Unit | Adt::Tuple | Adt::String | Adt::Vec | Adt::Option | Adt::Box => args(),
                Adt::Foreign(k) if k == "std::process::ExitCode" => true,
                _ => cx.time(r).is_some() || cx.has_clone(r.id) && args(),
            }
        }
        _ => false,
    }
}

/// Whether a shared reference to a `t` can't change what it holds by value,
/// as far as its fields are known.
fn frozen(cx: &Cx, t: &Ty) -> bool {
    is_frozen(cx, t, false, &mut BTreeSet::new())
}

/// [`frozen`], and the same for what `t` holds by reference. A trait object
/// counts as frozen, and so does a `LazyLock` of something frozen, which only
/// ever has one value.
pub(crate) fn frozen_through(cx: &Cx, t: &Ty) -> bool {
    is_frozen(cx, t, true, &mut BTreeSet::new())
}

fn is_frozen(cx: &Cx, t: &Ty, through: bool, seen: &mut BTreeSet<TypeDeclId>) -> bool {
    let mut frozen = |t: &Ty| is_frozen(cx, t, through, seen);
    match t.kind() {
        TyKind::DynTrait(_) => through,
        TyKind::Ref(_, inner, RefKind::Shared) if through => frozen(inner),
        TyKind::Scalar(_) | TyKind::Never | TyKind::TypeVar(_) | TyKind::FnPtr(..) => true,
        TyKind::Ref(_, _, RefKind::Shared) => true,
        TyKind::Array(e, ..) | TyKind::Slice(e, _) => frozen(e),
        TyKind::Adt(r) => {
            let args = r.generics.types.iter().all(&mut frozen);
            match cx.adt(r) {
                Adt::Shared => args || !through,
                // What a closure captures is all it can change.
                Adt::Closure if through => field_types(cx, r.id)
                    .iter()
                    .all(|f| is_frozen(cx, f, through, seen)),
                Adt::Cell | Adt::Closure => false,
                Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_) => {
                    args && (!seen.insert(r.id)
                        || field_types(cx, r.id)
                            .iter()
                            .all(|f| is_frozen(cx, f, through, seen)))
                }
                Adt::Foreign(key) if through && key.ends_with("::LazyLock") => args,
                Adt::Foreign(key) => {
                    args && !["::cell::", "::atomic::", "::sync::"]
                        .iter()
                        .any(|module| key.contains(module))
                }
                _ => args,
            }
        }
        _ => false,
    }
}

/// A place inside a handle: the handle's own place, and the fields that lead
/// from it to the place.
pub(crate) struct HandlePath<'p> {
    pub root: &'p Place,
    pub variant: Option<VariantId>,
    pub field: FieldId,
    /// Fields of the structs the first one holds, one inside the other.
    pub rest: Vec<FieldId>,
}

/// The path to the field `p` from the outermost handle that holds it.
pub(crate) fn handle_path<'p>(
    cx: &Cx,
    p: &'p Place,
    is_handle: &dyn Fn(&TypeDeclRef) -> bool,
) -> Option<HandlePath<'p>> {
    let mut steps: Vec<(Option<VariantId>, FieldId)> = vec![];
    let mut found = None;
    let mut at = p;
    while let PlaceKind::Projection(proj) = &at.kind {
        let (sub, elem) = &**proj;
        match elem {
            ProjectionElem::Field(v, f) => {
                if steps.last().is_some_and(|(v, _)| v.is_some()) {
                    break;
                }
                steps.push((*v, *f));
                if matches!(sub.ty.kind(), TyKind::Adt(r) if is_handle(r)) {
                    found = Some(HandlePath {
                        root: sub,
                        variant: *v,
                        field: *f,
                        rest: steps.iter().rev().skip(1).map(|(_, f)| *f).collect(),
                    });
                }
            }
            ProjectionElem::Deref if !steps.is_empty() && cx.adt_of(&sub.ty).is_some() => {}
            _ => break,
        }
        at = sub;
    }
    found
}

/// Each place in `p`'s chain of projections, `p` first.
fn chain(p: &Place) -> impl Iterator<Item = &Place> {
    std::iter::successors(Some(p), |p| match &p.kind {
        PlaceKind::Projection(proj) => Some(&proj.0),
        _ => None,
    })
}

impl AccessCx<'_, '_> {
    /// The accessors `body` needs. A read of a handle that none can serve
    /// blocks the function, as do a write to a handle's field, a mutable
    /// borrow of one, and a raw discriminant read; `blocked` gets the places
    /// they use.
    fn body(
        &self,
        body: &charon_lib::ast::llbc_ast::ExprBody,
        out: &mut BTreeSet<Blocker>,
        blocked: &mut BTreeSet<usize>,
    ) -> BTreeSet<(TypeInst, Access)> {
        use charon_lib::ast::llbc_ast::StatementKind as K;
        let mut written: BTreeSet<usize> = BTreeSet::new();
        let mut write = |p: &Place| written.extend(chain(p).map(addr));
        body.body.dyn_visit_in_body(|s: &K| match s {
            K::Assign(p, _) | K::SetDiscriminant(p, _) => write(p),
            K::Call { dest, .. } => write(dest),
            _ => {}
        });
        body.body.dyn_visit_in_body(|r: &Rvalue| match r {
            Rvalue::Ref { place, kind, .. }
                if !matches!(kind, BorrowKind::Shared | BorrowKind::Shallow) =>
            {
                write(place);
            }
            Rvalue::RawPtr { place, .. } => write(place),
            _ => {}
        });
        let mut moved: BTreeSet<usize> = BTreeSet::new();
        body.body.dyn_visit_in_body(|o: &Operand| {
            if let Operand::Move(p) = o {
                moved.insert(addr(p));
            }
        });
        let handle = |t: &Ty| match t.kind() {
            TyKind::Adt(r) if is_handle(self.cx, self.bound_types, r) => Some(r.clone()),
            _ => None,
        };
        let mut needs = BTreeSet::new();
        let mut block = |p: &Place, r: &TypeDeclRef| {
            out.insert(Blocker::Opaque(r.id));
            blocked.insert(addr(p));
        };
        // Whether an accessor serves the read.
        let mut need = |r: &TypeDeclRef, a: Access| {
            let inst = self.handle_inst(r);
            let served = inst.is_some();
            needs.extend(inst.map(|t| (t, a)));
            served
        };
        body.body.dyn_visit_in_body(|s: &SwitchScrutinee| {
            if let SwitchScrutinee::Discriminant(p) = s
                && let Some(r) = handle(&p.ty)
                && !need(&r, Access::Tag)
            {
                block(p, &r);
            }
        });
        body.body.dyn_visit_in_body(|r: &Rvalue| {
            if let Rvalue::Discriminant(p) = r
                && let Some(r) = handle(&p.ty)
            {
                block(p, &r);
            }
        });
        // What is formatted as a part of another value.
        for t in crate::debug::shown(self.cx, body) {
            t.visit_once(|r: &TypeDeclRef| {
                if is_handle(self.cx, self.bound_types, r)
                    && crate::debug::fmt(self.cx, r).is_some()
                {
                    need(r, Access::Fmt { debug: true });
                }
            });
        }
        let is_bound = |r: &TypeDeclRef| is_handle(self.cx, self.bound_types, r);
        // The places another reaches through, which are not read themselves.
        let mut passed: BTreeSet<usize> = BTreeSet::new();
        body.body.dyn_visit_in_body(|p: &Place| {
            if let Some(path) = handle_path(self.cx, p, &is_bound) {
                passed.extend(
                    chain(p)
                        .skip(1)
                        .take_while(|q| !std::ptr::eq(*q, path.root))
                        .map(addr),
                );
            }
        });
        let local_of = |p: &Place| match p.kind {
            PlaceKind::Local(l) => Some(l.index()),
            _ => None,
        };
        // The variants of the field reads of each handle local.
        let mut reads_of: BTreeMap<usize, Vec<Option<VariantId>>> = BTreeMap::new();
        body.body.dyn_visit_in_body(|p: &Place| {
            if !passed.contains(&addr(p))
                && let Some(path) = handle_path(self.cx, p, &is_bound)
                && let Some(l) = local_of(path.root)
            {
                reads_of.entry(l).or_default().push(path.variant);
            }
        });
        body.body.dyn_visit_in_body(|p: &Place| {
            if passed.contains(&addr(p)) {
                return;
            }
            // The fields on the way to `p`, the handle's own first.
            let mut steps: Vec<(&Place, HandlePath)> = chain(p)
                .filter_map(|q| Some((q, handle_path(self.cx, q, &is_bound)?)))
                .collect();
            steps.reverse();
            let Some((first, own)) = steps.first() else {
                return;
            };
            let TyKind::Adt(r) = own.root.ty.kind() else {
                return;
            };
            let data = |q: &Place| self.by_value(&q.ty) && can_copy(self.cx, &q.ty, self.plain);
            let clone = |q: &Place| {
                !moved.contains(&addr(q))
                    && can_clone(self.cx, &q.ty)
                    && self.moves_out(&q.ty)
                    && frozen(self.cx, &q.ty)
            };
            let opened = |path: &HandlePath| {
                let mut ty = field_of(self.cx, r, path.variant, path.field);
                path.rest.iter().all(|f| {
                    let Some((_, r)) = ty.as_ref().and_then(|t| self.cx.adt_of(t)) else {
                        return false;
                    };
                    ty = field_of(self.cx, &r, None, *f);
                    (self.open)(r.id)
                })
            };
            // An accessor reads what one handle holds, not a handle in it.
            let same_root = |path: &HandlePath| std::ptr::eq(path.root, own.root);
            let mut inner = steps.iter().filter(|(_, path)| same_root(path));
            let served = inner
                .clone()
                .find(|(q, path)| data(q) && opened(path))
                .or_else(|| {
                    let last = inner.next_back()?;
                    (clone(last.0) && opened(&last.1) && same_root(&steps.last()?.1))
                        .then_some(last)
                });
            if steps.iter().any(|(q, _)| written.contains(&addr(q))) {
                block(p, r);
                return;
            }
            if let Some((_, path)) = served {
                let a = Access::Read(path.variant, path.field, path.rest.clone());
                if !need(r, a) {
                    block(p, r);
                }
                return;
            }
            // Moving the field out consumes the handle, so it must be the
            // only read of an owned one whose type has no `Drop`, or the
            // reads must be of distinct variants, as in the arms of a match.
            let owned = local_of(own.root).is_some_and(|l| {
                let vs = &reads_of[&l];
                vs.len() == 1
                    || vs.iter().all(Option::is_some)
                        && vs.iter().collect::<BTreeSet<_>>().len() == vs.len()
            });
            let taken = moved.contains(&addr(first))
                && owned
                && self.moves_out(&first.ty)
                && !self.traits.drop.contains(&r.id)
                && need(r, Access::Take(own.variant, own.field));
            if !taken {
                block(p, r);
            }
        });
        needs
    }

    /// The accessor that makes the handle `r`, of the variant `v`, of its
    /// `fields`.
    fn make(
        &self,
        r: &TypeDeclRef,
        v: Option<VariantId>,
        fields: &[Operand],
    ) -> Option<(TypeInst, Access)> {
        let made = (self.handle_inst(r)?, Access::Make(v));
        let crosses = fields.iter().all(|f| self.moves_out(f.ty()));
        crosses.then_some(made)
    }

    /// The handle a use of a bound type is, when the shim can reach inside
    /// it: a non-generic handle, or a use with concrete arguments, of a
    /// type the patch opened.
    fn handle_inst(&self, r: &TypeDeclRef) -> Option<TypeInst> {
        if !(self.open)(r.id) {
            return None;
        }
        self.handle_of(r)
    }

    /// The handle a use of a bound type is, when the shim can lock it: a
    /// non-generic handle, or a use with concrete arguments.
    fn handle_of(&self, r: &TypeDeclRef) -> Option<TypeInst> {
        let decl = self.cx.k.type_decls.get(r.id)?;
        if !decl.generics.regions.is_empty() {
            return None;
        }
        let whole = Inst::whole(r.id);
        let t = if self.bound_types.contains_key(&whole) {
            (decl.generics.types.is_empty() && decl.generics.const_generics.is_empty())
                .then_some(whole)?
        } else {
            inst::type_use(self.cx, r).filter(|t| self.bound_types.contains_key(t))?
        };
        self.cx.handle_blocker(&t).is_none().then_some(t)
    }

    /// Whether `r` is a type without parameters whose values cross by value.
    fn is_plain(&self, r: &TypeDeclRef) -> bool {
        self.plain.contains(&r.id)
            && self.cx.k.type_decls.get(r.id).is_some_and(|d| {
                d.generics.regions.is_empty()
                    && d.generics.types.is_empty()
                    && d.generics.const_generics.is_empty()
            })
    }

    /// The accessor that formats a value in place of a mention of `f`, the
    /// `fmt` of a `Display` or `Debug` impl for it, at the use `inst`.
    fn fmt_access(&self, f: FunDeclId, inst: Option<&FnInst>) -> Option<(TypeInst, Access)> {
        let (self_ty, debug) = self.traits.fmt.get(&f)?;
        let self_ty = match inst {
            Some(i) if !i.is_whole() => inst::instantiate(self_ty.clone(), &i.args),
            _ => self_ty.clone(),
        };
        let TyKind::Adt(r) = self_ty.kind() else {
            return None;
        };
        let t = match self.handle_of(r) {
            Some(t) => t,
            None if self.is_plain(r) => Inst::whole(r.id),
            None => return None,
        };
        Some((t, Access::Fmt { debug: *debug }))
    }

    /// Whether a value of `t` crosses into BAML by value, holding no handle.
    fn by_value(&self, t: &Ty) -> bool {
        let mut handle = false;
        t.visit_once(|r: &TypeDeclRef| handle |= is_handle(self.cx, self.bound_types, r));
        !handle && self.moves_out(t)
    }

    /// Whether an owned value of `t` crosses into BAML, its handles bound.
    fn moves_out(&self, t: &Ty) -> bool {
        let mut sig = Sig {
            cx: self.cx,
            bound_types: self.bound_types,
            plain: self.plain,
            needs: BTreeSet::new(),
            asks: None,
            in_result: false,
        };
        sig.crosses(t, Position::Nested).is_ok() && sig.needs.is_empty()
    }
}

/// Whether the parameters and the result of the outline `o` cross, with
/// no type bound that is not yet.
fn outline_crosses(
    cx: &Cx,
    o: &Outline,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    plain: &BTreeSet<TypeDeclId>,
) -> Result<(), String> {
    let mut sig = Sig {
        cx,
        bound_types,
        plain,
        needs: BTreeSet::new(),
        asks: None,
        in_result: false,
    };
    for p in &o.params {
        let handle = |(id, _): &(TypeDeclId, FieldId)| any_use(bound_types, *id);
        if p.fields.iter().any(handle) {
            return Err(format!("parameter `{}` is in a handle", p.name));
        }
        sig.crosses(&p.param_ty(), Position::Param)
            .map_err(|why| format!("parameter `{}`: {why}", p.name))?;
    }
    sig.in_result = true;
    if let Some(e) = &o.throws {
        sig.thrown(e)
            .map_err(|why| format!("the function's error: {why}"))?;
    }
    for r in &o.results {
        if matches!(o.exit, Exit::ReturnsUnit) && cx.needs_some(&r.ty) {
            return Err(format!("`{}`, which it sets, is nullable", r.name));
        }
        sig.crosses(&r.ty, Position::Nested)
            .map_err(|why| format!("`{}`, which it sets: {why}", r.name))?;
    }
    if let Exit::Returns(r) | Exit::Always(r) = &o.exit {
        if matches!(o.exit, Exit::Returns(_)) && cx.needs_some(r) {
            return Err("the function's result is nullable".into());
        }
        sig.crosses(r, Position::Nested)
            .map_err(|why| format!("the function's result: {why}"))?;
    }
    if sig.needs.is_empty() {
        Ok(())
    } else {
        Err("it needs types bound".into())
    }
}

/// The type of the field `f` (of variant `v`) of `r`, at its arguments.
pub(crate) fn field_of(cx: &Cx, r: &TypeDeclRef, v: Option<VariantId>, f: FieldId) -> Option<Ty> {
    let t = inst::instantiate(decl_field(cx, r.id, v, f)?.ty.clone(), &r.generics);
    Some(t)
}

pub(crate) fn decl_field<'c>(
    cx: &'c Cx,
    id: TypeDeclId,
    v: Option<VariantId>,
    f: FieldId,
) -> Option<&'c charon_lib::ast::Field> {
    match (&cx.k.type_decls.get(id)?.kind, v) {
        (TypeDeclKind::Struct(fs), None) => fs.get(f),
        (TypeDeclKind::Enum(vs), Some(v)) => vs.get(v)?.fields.get(f),
        _ => None,
    }
}

/// The type of the field `f` (of variant `v`) of the handle `t`, at its
/// arguments, or of the one the path `rest` leads to from it.
/// The fields of a `t`, or of its variant `v`, by name.
pub(crate) fn made_fields(
    cx: &Cx,
    t: &TypeInst,
    v: Option<VariantId>,
) -> Option<Vec<(String, Ty)>> {
    let fields = match (&cx.k.type_decls.get(t.id)?.kind, v) {
        (TypeDeclKind::Struct(fields), None) => fields,
        (TypeDeclKind::Enum(variants), Some(v)) => &variants.get(v)?.fields,
        _ => return None,
    };
    let field = |f: FieldId| {
        let ty = accessor_field(cx, t, v, f, &[])?;
        Some((cx.field_name(t.id, v, f), ty))
    };
    fields
        .iter()
        .enumerate()
        .map(|(i, _)| field(FieldId::new(i)))
        .collect()
}

pub(crate) fn accessor_field(
    cx: &Cx,
    t: &TypeInst,
    v: Option<VariantId>,
    f: FieldId,
    rest: &[FieldId],
) -> Option<Ty> {
    let ty = decl_field(cx, t.id, v, f)?.ty.clone();
    let ty = if t.is_whole() {
        ty
    } else {
        inst::instantiate(ty, &t.args)
    };
    rest.iter().try_fold(ty, |ty, f| {
        let (_, r) = cx.adt_of(&ty)?;
        field_of(cx, &r, None, *f)
    })
}

/// The `rust function` name of an accessor of the `rust class` `class`:
/// `Type__get_field`.
pub(crate) fn accessor_name(cx: &Cx, class: &str, t: &TypeInst, a: &Access) -> String {
    let name = class;
    let field = |v: &Option<VariantId>, f: &FieldId| match v {
        Some(v) => format!(
            "{}_{}",
            cx.variant_name(t.id, *v),
            cx.field_name(t.id, Some(*v), *f)
        ),
        None => cx.field_name(t.id, None, *f),
    };
    match a {
        Access::Tag => format!("{name}__tag"),
        Access::Read(v, f, rest) => {
            let mut ty = accessor_field(cx, t, *v, *f, &[]);
            let mut name = format!("{name}__get_{}", field(v, f));
            for f in rest {
                let Some((_, r)) = ty.as_ref().and_then(|t| cx.adt_of(t)) else {
                    break;
                };
                name = format!("{name}__{}", cx.field_name(r.id, None, *f));
                ty = field_of(cx, &r, None, *f);
            }
            name
        }
        Access::Take(v, f) => format!("{name}__take_{}", field(v, f)),
        Access::Make(None) => format!("{name}__make"),
        Access::Make(Some(v)) => format!("{name}__make_{}", cx.variant_name(t.id, *v)),
        Access::Fmt { debug: false } => format!("{name}__display"),
        Access::Fmt { debug: true } => format!("{name}__debug"),
    }
}

/// The mentions of each `clone` that the port calls where Rust copies a
/// value that is a handle or holds one (see `copies`): those in `uses`, and
/// these calls.
fn clones(
    uses: &BTreeMap<FunDeclId, BTreeSet<Use>>,
    copied: &[Copied],
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
) -> BTreeMap<FunDeclId, BTreeSet<Use>> {
    let mut out: BTreeMap<FunDeclId, BTreeSet<Use>> = BTreeMap::new();
    let bound: BTreeSet<TypeDeclId> = bound_types.keys().map(|t| t.id).collect();
    for c in copied.iter().filter(|c| !c.holds.is_disjoint(&bound)) {
        let callers = c.by.iter().filter(|f| **f != c.clone);
        let known = || uses.get(&c.clone).cloned().unwrap_or_default();
        let of = out.entry(c.clone).or_insert_with(known);
        of.extend(callers.map(|caller| Use {
            caller: *caller,
            inst: Some(Inst::whole(c.clone)),
            passed_to: None,
        }));
    }
    out
}

/// Each function that drops something, with each `Drop::drop` it runs.
fn ran_drops(
    cx: &Cx,
    dropped: &Dropped,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
) -> BTreeSet<(FunDeclId, FunDeclId)> {
    let handle = |r: &TypeDeclRef| is_handle(cx, bound_types, r);
    let ran = dropped.iter().flat_map(|(t, by)| {
        let ran = cx.run_by_drop(t, &handle);
        by.iter()
            .flat_map(move |f| ran.clone().into_iter().map(move |d| (*f, d)))
    });
    ran.collect()
}

/// Whether `f` initializes a foreign global that is neither in the std table
/// nor has a body to port: Rust computes it, behind the boundary.
pub(crate) fn foreign_initializer(cx: &Cx, f: FunDeclId) -> bool {
    let Some(d) = cx.k.fun_decls.get(f) else {
        return false;
    };
    let FunSource::GlobalInitializer(g) = &d.src else {
        return false;
    };
    !d.item_meta.is_local
        && !matches!(d.body, Body::Structured(_))
        && cx
            .k
            .global_decls
            .get(g.id)
            .is_some_and(|g| crate::lower::std_global(&cx.key(&g.item_meta.name)).is_none())
}

/// Whether BAML can call the use `f` through a generated `rust function`:
/// the shim, generated into a patched copy of the function's crate, must be
/// able to name it, and each parameter and the result must have a BEP-092
/// representation once the use's type arguments are substituted.
pub(crate) fn crossable(
    cx: &Cx,
    f: &FnInst,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    plain: &BTreeSet<TypeDeclId>,
) -> Crossable {
    let d = &cx.k.fun_decls[f.id];
    if !cx.nameable(d.def_id) {
        return Crossable::No("declared inside a function body".into());
    }
    if f.is_whole() && is_generic(cx, f.id) {
        return Crossable::No("generic".into());
    }
    if d.signature.is_unsafe {
        return Crossable::No("unsafe fn".into());
    }
    let signature = signature(cx, d, f);
    let mut unnamed = false;
    for t in signature.inputs.iter().chain([&signature.output]) {
        t.dyn_visit(|id: &TypeDeclId| {
            let closure = matches!(cx.k.type_decls[*id].src, TypeSource::Closure { .. });
            unnamed |= !closure && !cx.nameable(*id);
        });
    }
    if unnamed {
        return Crossable::No("a type declared inside a function body".into());
    }
    let mut sig = Sig {
        cx,
        bound_types,
        plain,
        needs: BTreeSet::new(),
        asks: None,
        in_result: false,
    };
    for (i, t) in signature.inputs.iter().enumerate() {
        if let Err(why) = sig.crosses(t, Position::Param) {
            return sig.refused(format!("parameter {i}: {why}"));
        }
    }
    sig.in_result = true;
    if let Err(why) = sig.crosses(&signature.output, Position::Result) {
        return sig.refused(format!("result: {why}"));
    }
    // The new contents follow the error and the value, each `null` when
    // there is the other.
    if !in_out_params(cx, &signature, &|r| plain.contains(&r.id)).is_empty()
        && (cx.transposed(&signature.output).is_some()
            || cx
                .result_args(&signature.output)
                .is_some_and(|(ok, error)| {
                    (!cx.is_unit(ok) && cx.needs_some(ok)) || cx.needs_some(error)
                }))
    {
        return Crossable::No("mutable reference and a nullable `Result`".into());
    }
    if sig.needs.is_empty() {
        Crossable::Yes
    } else {
        Crossable::NeedsTypes(sig.needs)
    }
}

/// The element type of a `&mut` parameter's target that is a list that crosses by copy:
/// a slice, array or `Vec` of numbers, `bool`s or strings. The `rust function` takes
/// its contents and returns them changed, and BAML writes them back.
pub(crate) fn in_out_elem<'t>(cx: &Cx, inner: &'t Ty) -> Option<&'t Ty> {
    let e = match inner.kind() {
        TyKind::Slice(e, _) | TyKind::Array(e, ..) => e,
        TyKind::Adt(r) if cx.adt(r) == Adt::Vec => &r.generics.types[TypeVarId::new(0)],
        _ => return None,
    };
    match e.kind() {
        TyKind::Scalar(ScalarTy::Bool | ScalarTy::Float(_) | ScalarTy::Integer(_)) => Some(e),
        TyKind::Adt(r) if cx.adt(r) == Adt::String => Some(e),
        _ => None,
    }
}

/// The parameters of `sig` that cross by copy and come back changed: each
/// `&mut` to a list ([`in_out_elem`]) or to a struct `by_value` holds for.
pub(crate) fn in_out_params(
    cx: &Cx,
    sig: &FunSig,
    by_value: &dyn Fn(&TypeDeclRef) -> bool,
) -> Vec<usize> {
    sig.inputs
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            matches!(t.kind(), TyKind::Ref(_, inner, RefKind::Mut)
                if in_out_elem(cx, inner).is_some()
                    || matches!(inner.kind(), TyKind::Adt(r)
                        if matches!(cx.adt(r), Adt::Struct(_)) && by_value(r)))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The signature of the use `f` of `d`, as the `rust function` has it: one
/// that returns a `&mut` it was given returns nothing (see
/// [`returned_param`]).
pub(crate) fn signature(cx: &Cx, d: &FunDecl, f: &FnInst) -> FunSig {
    let mut sig = rust_signature(cx, d, f);
    if returned_param(cx, d, f).is_some() {
        let output = match sig.output.kind() {
            TyKind::Adt(r) => {
                let mut r = r.clone();
                r.generics.types[TypeVarId::new(0)] = Ty::mk_unit();
                TyKind::Adt(r).into_ty()
            }
            _ => Ty::mk_unit(),
        };
        sig.output = output;
    }
    sig
}

fn rust_signature(cx: &Cx, d: &FunDecl, f: &FnInst) -> FunSig {
    let sig = (*d.signature).clone();
    if f.is_whole() {
        sig
    } else {
        inst::instantiate(sig, &inst::lasting(cx.k, &d.generics, &f.args))
    }
}

/// The `&mut` parameter that a function which returns a `&mut` (or a
/// `Result` of one) hands back, as a builder's methods do: the only one of
/// the returned type. BAML has the value already, so the `rust function`
/// returns nothing, after the shim checks that it is the one given.
pub(crate) fn returned_param(cx: &Cx, d: &FunDecl, f: &FnInst) -> Option<usize> {
    let sig = rust_signature(cx, d, f);
    let output = match sig.output.kind() {
        TyKind::Adt(r) if cx.adt(r) == Adt::Result => &r.generics.types[TypeVarId::new(0)],
        _ => &sig.output,
    };
    let target = |t: &Ty| match t.kind() {
        TyKind::Ref(_, inner, RefKind::Mut) => match inner.kind() {
            TyKind::Adt(r) if matches!(cx.adt(r), Adt::Struct(_) | Adt::DataEnum(_)) => {
                Some(inner.clone())
            }
            _ => None,
        },
        _ => None,
    };
    let out = target(output)?;
    let mut given =
        (0..sig.inputs.len()).filter(|i| target(&sig.inputs[*i]).as_ref() == Some(&out));
    let only = given.next()?;
    given.next().is_none().then_some(only)
}

#[derive(Clone, Copy, PartialEq)]
enum Position {
    Param,
    Result,
    Nested,
}

struct Sig<'c, 'a> {
    cx: &'c Cx<'a>,
    bound_types: &'c BTreeMap<TypeInst, Vec<Blocker>>,
    plain: &'c BTreeSet<TypeDeclId>,
    /// Local types the signature crosses with once they are bound.
    needs: BTreeSet<TypeInst>,
    /// What would let the type in the way cross.
    asks: Option<Convention>,
    /// Checking the result, where a borrowed string can cross as a copy.
    in_result: bool,
}

impl Sig<'_, '_> {
    fn refused(self, why: String) -> Crossable {
        match self.asks {
            Some(how) => Crossable::Asks(how, why),
            None => Crossable::No(why),
        }
    }

    fn crosses(&mut self, t: &Ty, pos: Position) -> Result<(), String> {
        match t.kind() {
            TyKind::Scalar(
                ScalarTy::Bool | ScalarTy::Char | ScalarTy::Float(_) | ScalarTy::Integer(_),
            ) => Ok(()),
            TyKind::Ref(region, ..) if self.cx.static_ref(t).is_some() => {
                if self.in_result && *region != Region::Static {
                    return Err(format!("type {}", self.cx.ty_str(t)));
                }
                Ok(())
            }
            TyKind::Adt(r) if self.cx.conventions.static_refs.contains(&r.id) => {
                Err(format!("{} by value", self.cx.item_key(r.id)))
            }
            TyKind::Ref(_, inner, RefKind::Shared) if pos == Position::Param => {
                match inner.kind() {
                    TyKind::Slice(e, _) | TyKind::Array(e, ..) => self.crosses(e, Position::Nested),
                    _ => self.crosses(inner, Position::Param),
                }
            }
            // A shared string or path the result borrows crosses as a copy.
            TyKind::Ref(_, inner, RefKind::Shared)
                if self.in_result
                    && matches!(inner.kind(), TyKind::Adt(r)
                    if self.cx.adt(r) == Adt::Str || self.cx.os_text(r).is_some()) =>
            {
                Ok(())
            }
            // So does anything it borrows that can be copied, when nothing
            // can change the original through a shared reference; a handle
            // is then one of a clone.
            TyKind::Ref(_, inner, RefKind::Shared) if self.in_result && frozen(self.cx, inner) => {
                let copied = match inner.kind() {
                    TyKind::Slice(e, _) | TyKind::Array(e, ..) => e,
                    _ => inner,
                };
                if !can_copy(self.cx, copied, self.plain) {
                    if let TyKind::Adt(r) = inner.kind()
                        && is_only_static(self.cx, r.id)
                    {
                        self.asks = Some(Convention::StaticRef(r.id));
                    }
                    return Err(format!("type {}", self.cx.ty_str(t)));
                }
                self.crosses(copied, Position::Nested)
            }
            TyKind::Ref(_, inner, RefKind::Mut) if pos == Position::Param => match inner.kind() {
                TyKind::Adt(r) if self.handle(r)? => Ok(()),
                TyKind::Adt(r)
                    if matches!(self.cx.adt(r), Adt::Struct(_)) && self.plain.contains(&r.id) =>
                {
                    Ok(())
                }
                _ if in_out_elem(self.cx, inner).is_some() => Ok(()),
                _ => Err(format!("mutable reference {}", self.cx.ty_str(t))),
            },
            TyKind::Ref(..) if !self.in_result && plain_field(self.cx, t, self.plain) => Ok(()),
            TyKind::Adt(r) if pos == Position::Result && self.cx.adt(r) == Adt::Result => {
                let arg = |i: usize| &r.generics.types[TypeVarId::new(i)];
                self.crosses(arg(0), Position::Result)?;
                self.thrown(arg(1))
            }
            TyKind::Adt(r) if self.handle(r)? => Ok(()),
            // Formatted before the call, which gets the text.
            TyKind::Adt(r) if pos == Position::Param && self.cx.is_arguments(r) => Ok(()),
            _ if pos == Position::Result
                && let Some((ok, error)) = self.cx.transposed(t) =>
            {
                self.crosses(ok, Position::Nested)?;
                self.thrown(error)
            }
            TyKind::Adt(r) => self.adt_crosses(r),
            TyKind::Never if pos == Position::Result => Ok(()),
            _ => Err(format!("type {}", self.cx.ty_str(t))),
        }
    }

    /// Whether a `Result`'s error crosses as what the `rust function`
    /// throws: a handle, or a string or number BEP-092 owns.
    fn thrown(&mut self, t: &Ty) -> Result<(), String> {
        match t.kind() {
            TyKind::Scalar(ScalarTy::Bool | ScalarTy::Float(_) | ScalarTy::Integer(_)) => Ok(()),
            TyKind::Adt(r) if matches!(self.cx.adt(r), Adt::String | Adt::Unit) => Ok(()),
            TyKind::Adt(r) if self.handle(r)? => Ok(()),
            TyKind::Adt(r) if self.plain.contains(&r.id) || self.cx.std_error(r).is_some() => {
                Ok(())
            }
            _ => Err(format!("thrown type {}", self.cx.ty_str(t))),
        }
    }

    /// Whether `r` crosses as a `rust class` handle: it is bound, or is a
    /// local type that can be. A handle can't carry lifetime parameters, as
    /// the runtime owns it for an unknown time; a use of a generic type is a
    /// handle of its own.
    fn handle(&mut self, r: &TypeDeclRef) -> Result<bool, String> {
        let k = self.cx.k;
        let Some(decl) = k.type_decls.get(r.id) else {
            return Ok(false);
        };
        let bound = is_handle(self.cx, self.bound_types, r);
        if !bound && self.plain.contains(&r.id) {
            return Ok(false);
        }
        let bindable = decl.item_meta.is_local
            && matches!(decl.kind, TypeDeclKind::Struct(_) | TypeDeclKind::Enum(_))
            && !matches!(decl.src, TypeSource::Closure { .. })
            && r.builtin.is_none()
            && matches!(
                self.cx.adt(r),
                Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_)
            );
        if !bound && !bindable {
            return Ok(false);
        }
        if !decl.generics.regions.is_empty() || r.generics.types.iter().any(borrows) {
            if self.in_result
                && r.generics.types.is_empty()
                && r.generics.const_generics.is_empty()
                && self.cx.iterator_impl(r.id).is_some()
            {
                self.asks = Some(Convention::List(r.id));
            }
            return Err(format!("type with lifetimes {}", self.cx.item_key(r.id)));
        }
        let Some(t) = inst::type_use(self.cx, r) else {
            return Err(format!("parameterized type {}", self.cx.item_key(r.id)));
        };
        // A BEP-092 handle is `Send` and sized: the runtime may run a task
        // anywhere.
        if let Some(why) = self.cx.handle_blocker(&t) {
            return Err(format!(
                "{} can't be a handle: {why}",
                self.cx.item_key(r.id)
            ));
        }
        // Of a generic type, only a use can be held, bound as a whole or not.
        if !self.bound_types.contains_key(&t) {
            self.needs.insert(t);
        }
        Ok(true)
    }

    fn adt_crosses(&mut self, r: &TypeDeclRef) -> Result<(), String> {
        let adt = self.cx.adt(r);
        if adt == Adt::Option && self.cx.needs_some(&r.generics.types[TypeVarId::new(0)]) {
            return Err("Option of a nullable type".into());
        }
        match adt {
            Adt::Unit | Adt::Tuple | Adt::Str | Adt::String | Adt::Vec | Adt::Box | Adt::Option => {
                r.generics
                    .types
                    .iter()
                    .try_for_each(|t| self.crosses(t, Position::Nested))
            }
            Adt::Foreign(k) if k == "std::process::ExitCode" => Ok(()),
            Adt::Foreign(_) if self.in_result && self.cx.conventions.lists.contains(&r.id) => {
                let item = self.cx.leaf_item(r).ok_or("an iterator's item")?;
                self.crosses(&item, Position::Nested)
            }
            _ if self.cx.os_text(r).is_some() || self.cx.cow_text(r).is_some() => Ok(()),
            Adt::Shared if plain_field(self.cx, &TyKind::Adt(r.clone()).into_ty(), self.plain) => {
                Ok(())
            }
            _ if self.plain.contains(&r.id)
                || self.cx.std_error(r).is_some()
                || self.cx.time(r).is_some() =>
            {
                Ok(())
            }
            other => Err(format!("type {other:?}")),
        }
    }
}

/// Whether `t` holds a reference, or a type with a lifetime.
pub(crate) fn borrows(t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(..) => true,
        TyKind::Adt(r) => !r.generics.regions.is_empty() || r.generics.types.iter().any(borrows),
        TyKind::Array(t, ..) | TyKind::Slice(t, _) => borrows(t),
        _ => false,
    }
}

/// The local types that cross by value, given the types bound so far: data
/// built only from numbers, strings, containers of them and other such
/// types. Each crosses as the class, enum or union its declaration ports to,
/// and the shim converts it field by field: what it borrows crosses as a
/// copy. The type must have no type parameters and no `Drop` (the shim moves
/// its fields out), and be `open`. Nothing may point to one, as `ptr::eq`
/// does, for a copy is somewhere else: `pointed_to` has those.
fn plain_types(
    cx: &Cx,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    pointed_to: &BTreeSet<TypeDeclId>,
    open: &dyn Fn(TypeDeclId) -> bool,
) -> BTreeSet<TypeDeclId> {
    let k = cx.k;
    let bound: BTreeSet<TypeDeclId> = bound_types.keys().map(|t| t.id).collect();
    let mut set: BTreeSet<TypeDeclId> = k
        .type_decls
        .iter()
        .filter(|d| {
            d.item_meta.is_local
                && !matches!(d.src, TypeSource::Closure { .. })
                && !cx.scalars.contains(&d.def_id)
                && matches!(d.kind, TypeDeclKind::Struct(_) | TypeDeclKind::Enum(_))
                && d.generics.types.is_empty()
                && d.generics.const_generics.is_empty()
                && d.generics.trait_clauses.is_empty()
                && !cx.written_drops().contains_key(&d.def_id)
                && !bound.contains(&d.def_id)
                && !pointed_to.contains(&d.def_id)
                && open(d.def_id)
                && type_blockers(cx, d.def_id).is_empty()
        })
        .map(|d| d.def_id)
        .collect();
    // The greatest set whose fields stay inside it.
    loop {
        let keep: BTreeSet<TypeDeclId> = set
            .iter()
            .copied()
            .filter(|&id| field_types(cx, id).iter().all(|t| plain_field(cx, t, &set)))
            .collect();
        if keep.len() == set.len() {
            return keep;
        }
        set = keep;
    }
}

pub(crate) fn field_types(cx: &Cx, id: TypeDeclId) -> Vec<Ty> {
    let mut out = vec![];
    cx.k.type_decls[id]
        .kind
        .visit_once(|f: &charon_lib::ast::Field| out.push(f.ty.clone()));
    out
}

/// Whether a field of type `t` crosses by value when the types in `set` do.
fn plain_field(cx: &Cx, t: &Ty, set: &BTreeSet<TypeDeclId>) -> bool {
    match t.kind() {
        TyKind::Scalar(_) => true,
        TyKind::Ref(Region::Static, ..) if cx.static_ref(t).is_some() => true,
        // The shim keeps the copy Rust borrows until the call ends.
        TyKind::Ref(_, inner, RefKind::Shared) => match inner.kind() {
            TyKind::Slice(e, _) => !borrows(e) && plain_field(cx, e, set),
            TyKind::Adt(r) if cx.adt(r) == Adt::Str => true,
            _ => !borrows(inner) && plain_field(cx, inner, set),
        },
        TyKind::Adt(r) => {
            let args = || r.generics.types.iter().all(|a| plain_field(cx, a, set));
            match cx.adt(r) {
                Adt::Unit | Adt::String | Adt::Tuple | Adt::Vec => args(),
                Adt::Box => match r.generics.types[TypeVarId::new(0)].kind() {
                    TyKind::Adt(s) if cx.adt(s) == Adt::Str => true,
                    _ => args(),
                },
                Adt::Option => !cx.needs_some(&r.generics.types[TypeVarId::new(0)]) && args(),
                // Nothing can change what it shares, so a copy will do.
                Adt::Shared => {
                    let inner = &r.generics.types[TypeVarId::new(0)];
                    match inner.kind() {
                        TyKind::Adt(s) if cx.adt(s) == Adt::Str => true,
                        TyKind::Slice(e, _) => can_clone(cx, e) && plain_field(cx, e, set),
                        _ => can_clone(cx, inner) && args(),
                    }
                }
                Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_) => {
                    r.generics.types.is_empty() && set.contains(&r.id)
                }
                _ => {
                    cx.os_text(r).is_some()
                        || cx.cow_text(r).is_some()
                        || cx.time(r).is_some()
                        || cx.std_error(r).is_some()
                }
            }
        }
        _ => false,
    }
}

fn inst_key(id: String, key: &str) -> String {
    if key.is_empty() {
        id
    } else {
        format!("{id}<{key}>")
    }
}

/// What keeps a function in Rust, for a report.
fn fmt_blockers(cx: &Cx, bs: &[Blocker]) -> String {
    bs.iter()
        .map(|bl| match bl {
            Blocker::Ffi(f) => format!("ffi {}", cx.item_key(*f)),
            Blocker::Intrinsic(f) => format!("intrinsic {}", cx.item_key(*f)),
            Blocker::SimdTy(t) => format!("simd {}", cx.item_key(*t)),
            Blocker::Union(t) => format!("union {}", cx.item_key(*t)),
            Blocker::Opaque(t) => format!("fields of {}", cx.item_key(*t)),
            Blocker::Calls(f) => format!("calls {}", cx.item_key(*f)),
            Blocker::Handle(f) => format!("handle in {}", cx.item_key(*f)),
            Blocker::Holds(t) => format!("holds {}", cx.item_key(*t)),
            Blocker::Static(g) => format!("static {}", cx.item_key(*g)),
            other => format!("{other:?}"),
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The function that first made each type a handle, and the calls from it to
/// what kept it in Rust.
pub(crate) fn first_bound(cx: &Cx, b: &Boundary) -> Vec<String> {
    let lines = b.bound_for.iter().map(|first| {
        let name = inst_key(cx.item_key(first.class.id), first.class.key());
        let calls: Vec<String> = first.calls.iter().map(|f| cx.item_key(*f)).collect();
        let why = fmt_blockers(cx, &first.why);
        format!("{name} <- {} := {why}", calls.join(" <- "))
    });
    lines.collect()
}

pub(crate) fn report(cx: &Cx, b: &Boundary) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let mut section = |title: &str, lines: Vec<String>| {
        let _ = writeln!(out, "# {title} ({})", lines.len());
        for l in lines {
            let _ = writeln!(out, "{l}");
        }
        out.push('\n');
    };
    section(
        "bound types: rust class",
        b.bound_types
            .iter()
            .map(|(t, bs)| {
                let name = inst_key(cx.item_key(t.id), t.key());
                format!("{name} := {}", fmt_blockers(cx, bs))
            })
            .collect(),
    );
    section("why each type was first bound", first_bound(cx, b));
    section(
        "bound functions: rust function",
        b.bound_fns
            .iter()
            .map(|(f, bs)| {
                let name = inst_key(cx.item_key(f.id), f.key());
                format!("{name} := {}", fmt_blockers(cx, bs))
            })
            .collect(),
    );
    section(
        "types that cross by value",
        b.by_value.iter().map(|id| cx.item_key(*id)).collect(),
    );
    section(
        "handle accessors",
        cx.accessors
            .borrow()
            .iter()
            .map(|((t, a), name)| format!("{name} := {} {a:?}", cx.item_key(t.id)))
            .collect(),
    );
    section(
        "outlined: statements stay in Rust",
        b.outlines
            .iter()
            .flat_map(|(id, os)| os.iter().map(move |o| (id, o)))
            .map(|(id, o)| {
                let params: Vec<&str> = o.params.iter().map(|p| p.name.as_str()).collect();
                format!(
                    "{} ({}) := {}",
                    cx.item_key(*id),
                    params.join(", "),
                    o.source
                )
            })
            .collect(),
    );
    section(
        "not outlined",
        b.not_outlined
            .iter()
            .map(|(id, why)| format!("{} := {why}", cx.item_key(*id)))
            .collect(),
    );
    // By function, in the order they are in: looking each function up among
    // all of them takes the square of their number.
    let mut uncrossable_uses: BTreeMap<FunDeclId, Vec<String>> = BTreeMap::new();
    for (i, why) in b.uncrossable.iter().filter(|(i, _)| !i.is_whole()) {
        let of = uncrossable_uses.entry(i.id).or_default();
        of.push(format!("<{}>: {why}", i.key()));
    }
    section(
        "kept in Rust behind a bound function",
        b.unportable
            .iter()
            .filter(|(id, _)| !b.unbindable.contains_key(id) && !b.is_bound(**id))
            .map(|(id, bs)| {
                let why = crossable(cx, &Inst::whole(*id), &b.bound_types, &b.by_value);
                let uses = uncrossable_uses.remove(id).unwrap_or_default();
                let uses = if uses.is_empty() {
                    String::new()
                } else {
                    format!(" ;; uses {}", uses.join(" ;; "))
                };
                format!(
                    "{} := {} ;; {why}{uses}",
                    cx.item_key(*id),
                    fmt_blockers(cx, bs)
                )
            })
            .collect(),
    );
    section(
        "statements BAML has nothing for",
        b.overrides
            .holes
            .iter()
            .map(|(id, h)| format!("{} := {}", cx.item_key(*id), h.what))
            .collect(),
    );
    section(
        "not ported, or not callable from the shim",
        b.overrides
            .unported
            .iter()
            .map(|(id, why)| format!("{} := {why}", cx.item_key(*id)))
            .chain(
                b.overrides
                    .opaque
                    .iter()
                    .map(|(f, why)| format!("{} := {why}", inst_key(cx.item_key(f.id), f.key()))),
            )
            .collect(),
    );
    if let Some(r) = reach(cx, b) {
        let total = r.ported.len() + r.rust.len();
        section(
            &format!(
                "reachable from main: {} of {total} functions run as BAML",
                r.ported.len()
            ),
            r.ported
                .iter()
                .map(|id| format!("baml {}", cx.item_key(*id)))
                .chain(r.rust.iter().map(|id| format!("rust {}", cx.item_key(*id))))
                .collect(),
        );
    }
    section(
        "unbindable: no caller left to move the boundary to",
        b.unbindable
            .iter()
            .map(|(id, why)| format!("{} := {why}", cx.item_key(*id)))
            .collect(),
    );
    out
}

/// Drop glue and `Drop::drop`: the handle's own `Drop` runs them, so they
/// never put their callers behind the boundary.
pub(crate) fn is_drop(cx: &Cx, id: FunDeclId) -> bool {
    let FunSource::TraitImpl { trait_ref, .. } = &cx.k.fun_decls[id].src else {
        return false;
    };
    matches!(
        cx.item_key(trait_ref.id).as_str(),
        "core::marker::Destruct" | "core::ops::drop::Drop"
    )
}
