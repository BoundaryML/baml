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
use crate::outline::{Exit, Outline, Pass};
use crate::scans::{Key, Scans, Types};
use crate::visit::VisitOnce;
use charon_lib::ast::llbc_ast::{Statement, StatementKind};
use charon_lib::ast::{
    AggregateKind, AstVisitable, Body, BodyVisitable, BorrowKind, CastKind, FieldId, FunDecl,
    FunDeclId, FunSig, FunSource, GlobalDeclId, ItemId, Operand, Place, PlaceKind, ProjectionElem,
    RefKind, Region, Rvalue, ScalarTy, SpanData, SwitchScrutinee, Ty, TyKind, TypeDeclId,
    TypeDeclKind, TypeDeclRef, TypeSource, TypeVarId, UnOp, VariantId,
};
use fixedbitset::FixedBitSet;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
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
    /// Nothing that runs as BAML mentions it, so the port has no use for it.
    Unused,
}

/// What lowering found wanting (see `settle.rs`).
#[derive(Default, Clone)]
pub(crate) struct Overrides {
    /// The crates and paths whose functions all stay in Rust.
    pub leaves: BTreeSet<String>,
    /// Functions with more holes than outlines hold.
    pub unported: BTreeMap<FunDeclId, String>,
    /// What each function has no BAML for, of every one that was lowered.
    pub holes: BTreeMap<FunDeclId, Holes>,
    /// Those of them that `main` or a test would run as BAML, which stay in
    /// Rust where no outline holds what they lack.
    pub applied: BTreeSet<FunDeclId>,
}

impl Overrides {
    /// Notes that lowering `f` found `holes`, and says whether that is
    /// news. `held` says that outlines held the holes known before: the
    /// function then stays in Rust whole unless these are elsewhere.
    pub(crate) fn add_holes(&mut self, f: FunDeclId, holes: Holes, held: bool) -> bool {
        let known = match self.holes.entry(f) {
            Entry::Vacant(e) => {
                e.insert(holes);
                return true;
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
            (Some(_), Some(_)) | (None, _) if !held => return false,
            // One of them is nowhere in particular, so no outline holds it.
            (sites @ Some(_), None) if !held => *sites = None,
            _ => {
                let why = format!("not ported: {}", holes.what);
                return self.unported.insert(f, why).is_none();
            }
        }
        true
    }

    /// Forgets what was found in the body `f` had.
    pub(crate) fn forget(&mut self, f: FunDeclId) {
        self.holes.remove(&f);
        self.applied.remove(&f);
        self.unported.remove(&f);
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
    /// The handle's value dropped, where the Rust code drops it and its drop
    /// does something a program can see. The runtime drops what a handle
    /// still holds when nothing refers to the handle, which can be sooner,
    /// while the function that owns the value still runs, or later.
    Drop,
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
    /// What the functions mention.
    mentioned: Mentioned,
    /// What held for the types that are bound.
    stage: Option<Rc<Stage>>,
    /// Local types that cross by value, as their ported BAML class, enum or
    /// union (see [`plain_types`]).
    pub(crate) by_value: BTreeSet<TypeDeclId>,
    /// Those of them that hold no handle.
    plain: BTreeSet<TypeDeclId>,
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
    /// The uses the shim can't call, with why.
    opaque: BTreeMap<FnInst, String>,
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

    /// Whether `id` has no BAML body only because nothing that runs as BAML
    /// mentions it.
    pub(crate) fn is_unused(&self, id: FunDeclId) -> bool {
        self.unportable
            .get(&id)
            .is_some_and(|why| *why == [Blocker::Unused])
    }

    /// Whether the non-generic function `id` is bound.
    pub(crate) fn is_bound(&self, id: FunDeclId) -> bool {
        self.bound_fns.contains_key(&Inst::whole(id))
    }

    /// Whether every use of the type `id` is a handle.
    pub(crate) fn is_bound_type(&self, id: TypeDeclId) -> bool {
        self.bound_types.contains_key(&Inst::whole(id))
    }

    /// The mentions of `f`, with the calls of it as a `clone` (see [`clones`]).
    fn uses(&self, f: FunDeclId) -> Option<&BTreeSet<Use>> {
        let clones = self.stage.as_ref().and_then(|s| s.clones.get(&f));
        clones.or_else(|| self.mentioned.uses.get(&f))
    }

    /// Every local function that the local function `f` mentions. One may
    /// come twice.
    pub(crate) fn callees(&self, f: FunDeclId) -> impl Iterator<Item = FunDeclId> + '_ {
        let callees = self.mentioned.callees.get(&f);
        let cloned = self.stage.as_ref().and_then(|s| s.cloners.get(&f));
        callees.into_iter().chain(cloned).flatten().copied()
    }

    /// The callees that `f` passes `g` to, when that is its only mention
    /// of it.
    fn passed_to(&self, f: FunDeclId, g: FunDeclId) -> Option<&BTreeSet<FunDeclId>> {
        passed_to(self.uses(g)?, f)
    }
}

/// The callees that `f` passes a function with these `uses` to, when that
/// is its only mention of it.
fn passed_to(uses: &BTreeSet<Use>, f: FunDeclId) -> Option<&BTreeSet<FunDeclId>> {
    let from = Use {
        caller: f,
        inst: None,
        passed_to: None,
    };
    let mut uses = uses.range(from..).take_while(|u| u.caller == f);
    uses.find_map(|u| u.passed_to.as_ref())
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

/// Says why the shim can't call a use, or make an outline of a function,
/// while some types are the handles and others cross by value.
pub(crate) struct Shim<'f> {
    pub uncallable: &'f CantCall<'f>,
    pub unoutlinable: &'f CantOutline<'f>,
}

type Handles = BTreeMap<TypeInst, Vec<Blocker>>;
type CantCall<'f> = dyn Fn(&Handles, &BTreeSet<TypeDeclId>, &FnInst) -> Option<String> + 'f;
type CantOutline<'f> =
    dyn Fn(&Handles, &BTreeSet<TypeDeclId>, FunDeclId, &Outline) -> Option<String> + 'f;

/// Finds the statements of a function that hold its calls to some callees.
pub(crate) type FindOutlines<'f> = &'f dyn Fn(
    &FunDecl,
    &BTreeSet<FunDeclId>,
    &[SpanData],
    crate::outline::Accept,
) -> Result<Vec<Outline>, String>;

/// The types that the bindings can build and take apart (see
/// [`plain_types`]), found once for each type there is.
#[derive(Default)]
pub(crate) struct Opened {
    /// How many types there were.
    read: usize,
    open: FxHashSet<TypeDeclId>,
}

impl Opened {
    /// Asks `is_open` about the types of `cx` that are new.
    pub(crate) fn read(&mut self, cx: &Cx, is_open: &dyn Fn(TypeDeclId) -> bool) {
        let types = cx.k.type_decls.iter().map(|d| d.def_id);
        let new = types.filter(|t| t.index() >= self.read);
        self.open.extend(new.filter(|t| is_open(*t)));
        self.read = cx.k.type_decls.slot_count();
    }

    fn has(&self, t: TypeDeclId) -> bool {
        self.open.contains(&t)
    }
}

/// What one boundary found that the next finds again. Each thing found is
/// kept with the [`Key`] of what the types it can see were, so it is found
/// again whenever they are the same, in whichever boundary that is.
#[derive(Default)]
pub(crate) struct Memo {
    /// What holds while the same types are handles, by those.
    stages: RefCell<BTreeMap<Vec<TypeInst>, Rc<Stage>>>,
    /// How many boundaries there were.
    boundaries: Cell<usize>,
    /// The uses that code which runs as BAML would call and no binding
    /// can, with why: none crosses, and no type becomes a handle for one.
    opaque: RefCell<BTreeMap<FnInst, String>>,
    /// Whether each use asked about crosses.
    crossed: RefCell<FxHashMap<FnInst, Crossed>>,
    outlined: RefCell<Outlined>,
    /// The `Drop::drop`s that dropping each type runs.
    ran: RefCell<Ran>,
}

/// The `Drop::drop`s dropping each type runs, by what the type sees.
type Ran = FxHashMap<Ty, Vec<(Key, Rc<BTreeSet<FunDeclId>>)>>;

/// What each function's outlines were sought for last, and what was found.
type Sought = FxHashMap<FunDeclId, (Vec<Blocker>, Result<Vec<Outline>, String>)>;

/// What a function's statements that hold its calls to some callees and some
/// more places are.
type Outlined = FxHashMap<(FunDeclId, BTreeSet<FunDeclId>, Vec<SpanData>), Vec<FoundOutlines>>;

type FoundOutlines = (Key, Result<Vec<Outline>, String>, Option<Rc<Noted>>);

/// The types a use's signature names, and what was found for each state
/// of them.
struct Crossed {
    types: Vec<TypeDeclId>,
    found: Vec<Found>,
}

/// What was found of a use for one state of the types its signature names.
struct Found {
    seen: Key,
    crosses: Rc<Crossable>,
    /// What finding whether it crosses noted.
    noted: Option<Rc<Noted>>,
    /// Why no binding could call it, once asked.
    uncallable: OnceCell<Option<String>>,
}

/// What holds while the same types are handles and no body changes.
struct Stage {
    /// The last boundary with these handles.
    used: Cell<usize>,
    /// The [`Mentioned::version`] it is for.
    version: usize,
    plain: BTreeSet<TypeDeclId>,
    /// `plain`, and the types that cross by value with the handles they
    /// hold (see [`plain_types`]).
    carried: BTreeSet<TypeDeclId>,
    /// Why each other local type does not cross by value.
    not_plain: BTreeMap<TypeDeclId, NotPlain>,
    types: Types,
    /// What [`with_handles`] gives for each local function asked about.
    scans: RefCell<FxHashMap<FunDeclId, Option<Rc<Scan>>>>,
    /// Whether [`At::warm`] ran.
    warmed: Cell<bool>,
    /// The uses of functions that were asked about.
    insts: RefCell<Insts>,
    /// The mentions of each function asked about.
    uses: RefCell<FxHashMap<FunDeclId, Rc<UsesOf>>>,
    /// See [`ran_drops`].
    ran_drops: FxHashSet<(FunDeclId, FunDeclId)>,
    /// See [`clones`].
    clones: BTreeMap<FunDeclId, BTreeSet<Use>>,
    /// The functions that call each `clone` for these.
    cloners: BTreeMap<FunDeclId, Vec<FunDeclId>>,
    callees: Callees,
    /// See [`holders`].
    held: BTreeMap<TypeInst, TypeDeclId>,
    /// What finding all but `scans` noted.
    noted: Option<Box<Noted>>,
}

/// The functions each function mentions, with each `clone` it calls, by
/// the number of the function.
struct Callees {
    /// Where in `all` those of each function start, and where the last end.
    starts: Vec<usize>,
    all: Vec<FunDeclId>,
}

impl Callees {
    /// For the `slots` functions there can be: those each of `mentioned`
    /// has, then those each of `cloners` has.
    fn new(
        slots: usize,
        mentioned: &BTreeMap<FunDeclId, Vec<FunDeclId>>,
        cloners: &BTreeMap<FunDeclId, Vec<FunDeclId>>,
    ) -> Self {
        let (mut starts, mut all) = (Vec::with_capacity(slots + 1), vec![]);
        let mut lists = [mentioned.iter().peekable(), cloners.iter().peekable()];
        for i in 0..slots {
            starts.push(all.len());
            for list in &mut lists {
                if let Some((_, callees)) = list.next_if(|(f, _)| f.index() == i) {
                    all.extend(callees);
                }
            }
        }
        starts.push(all.len());
        Callees { starts, all }
    }

    fn of(&self, f: FunDeclId) -> &[FunDeclId] {
        let i = f.index();
        match self.starts.get(i + 1) {
            Some(end) => &self.all[self.starts[i]..*end],
            None => &[],
        }
    }
}

/// Uses of functions, each with whether it crosses once that is asked.
#[derive(Default)]
struct Insts {
    index: FxHashMap<FnInst, usize>,
    all: Vec<(FnInst, OnceCell<Rc<Crossable>>)>,
}

/// The mentions of one function, as a climb reads them.
struct UsesOf {
    /// Which of [`Stage::insts`] the function is, when it is not generic.
    whole: Option<usize>,
    by: Vec<UseOf>,
}

/// A [`Use`] of a function, with what a stage knows of it.
struct UseOf {
    caller: FunDeclId,
    /// Whether the function is a `Drop::drop` that a handle runs for the
    /// caller.
    by_handle: bool,
    /// Which of [`Stage::insts`] it is a use of.
    inst: Option<usize>,
    passed_to: Option<Rc<BTreeSet<FunDeclId>>>,
    /// The accessor that formats a value in place of the mention.
    fmt: Option<Box<(TypeInst, Access)>>,
}

impl Memo {
    /// Forgets what was found in the functions `changed`, whose bodies did.
    pub(crate) fn forget(&mut self, changed: &BTreeSet<FunDeclId>) {
        let outlined = self.outlined.get_mut();
        outlined.retain(|(f, ..), _| !changed.contains(f));
    }

    /// Forgets what held while no body changed: every body is read again.
    pub(crate) fn forget_stages(&mut self) {
        self.stages.get_mut().clear();
    }

    /// Starts a boundary.
    fn start(&self) {
        self.boundaries.set(self.boundaries.get() + 1);
    }

    /// Forgets the handles the boundary did not have: the next is not
    /// likely to.
    fn end(&self) {
        let now = self.boundaries.get();
        let mut stages = self.stages.borrow_mut();
        stages.retain(|_, s| s.used.get() == now);
    }
}

/// What a boundary is found in.
struct Program<'a, 'c> {
    cx: &'a Cx<'c>,
    ov: &'a Overrides,
    open: &'a Opened,
    contexts: &'a crate::par::Contexts<'a, Cx<'c>>,
    shim: &'a Shim<'a>,
    local_fns: &'a [&'c FunDecl],
    mentioned: &'a Mentioned,
    traits: &'a TraitImpls,
    scans: &'a Scans<Scan>,
    memo: &'a Memo,
    /// The functions the port has whatever mentions them.
    roots: Vec<FunDeclId>,
    /// The local functions that name each changing static.
    statics: BTreeMap<GlobalDeclId, BTreeSet<FunDeclId>>,
    /// The binary's `main` and the tests, when the port is for them.
    entries: Option<Vec<FunDeclId>>,
    /// The functions whose holes count (see [`Overrides::applied`]).
    applied: RefCell<BTreeSet<FunDeclId>>,
    /// The functions that a caller only passes to others, with those.
    passed: OnceCell<Vec<(FunDeclId, &'a BTreeSet<FunDeclId>)>>,
    /// Each caller that only passes a function to others, with the function.
    passers: OnceCell<FxHashSet<(FunDeclId, FunDeclId)>>,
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

    /// Whether `f` only passes `g` to others. Few functions do, and this
    /// is asked of every function looked at and each one it mentions.
    fn passes(&self, f: FunDeclId, g: FunDeclId) -> bool {
        let passers = self.passers.get_or_init(|| {
            let uses = self.mentioned.uses.iter();
            let passers = uses.flat_map(|(callee, us)| {
                let passing = us.iter().filter(|u| u.passed_to.is_some());
                passing.map(|u| (u.caller, *callee))
            });
            passers.collect()
        });
        passers.contains(&(f, g))
    }

    /// What holds while `bound_types` are the handles.
    fn stage(&self, bound_types: &BTreeMap<TypeInst, Vec<Blocker>>) -> Rc<Stage> {
        let (cx, mentioned, memo) = (self.cx, self.mentioned, self.memo);
        let handles: Vec<TypeInst> = bound_types.keys().cloned().collect();
        let old = memo.stages.borrow().get(&handles).cloned();
        if let Some(old) = old
            && old.version == mentioned.version
        {
            if let Some(noted) = &old.noted {
                noted.again(cx);
            }
            old.used.set(memo.boundaries.get());
            return old;
        }
        let ((by_value, not_plain, types, clones, ran_drops, held), noted) = Noted::of(cx, || {
            let (plain, carried, not_plain) =
                plain_types(cx, bound_types, &mentioned.pointed_to, self.open);
            let lists = cx.conventions.lists.iter();
            let other = lists.chain(&cx.conventions.static_refs);
            // One that holds a handle is told from one that holds none.
            let other = other.chain(carried.difference(&plain)).copied();
            let types = (self.scans).types(cx.k, bound_types.keys(), carried.iter(), other);
            let dropped = &mentioned.dropped;
            let ran_drops = ran_drops(cx, self.contexts, dropped, bound_types, &types, memo);
            let clones = clones(&mentioned.uses, &mentioned.copied, bound_types);
            let held = holders(cx, &mentioned.type_uses, bound_types);
            ((plain, carried), not_plain, types, clones, ran_drops, held)
        });
        let (plain, carried) = by_value;
        let mut cloners: BTreeMap<FunDeclId, Vec<FunDeclId>> = BTreeMap::new();
        for (clone, us) in &clones {
            for u in us {
                cloners.entry(u.caller).or_default().push(*clone);
            }
        }
        let callees = Callees::new(cx.k.fun_decls.slot_count(), &mentioned.callees, &cloners);
        let stage = Rc::new(Stage {
            callees,
            used: Cell::new(memo.boundaries.get()),
            version: mentioned.version,
            scans: RefCell::default(),
            warmed: Cell::new(false),
            insts: RefCell::default(),
            uses: RefCell::default(),
            ran_drops,
            held,
            noted,
            plain,
            carried,
            not_plain,
            types,
            clones,
            cloners,
        });
        memo.stages.borrow_mut().insert(handles, Rc::clone(&stage));
        stage
    }
}

/// `open` says which local types the bindings can build and take apart
/// (see [`plain_types`]); `is_root` says which functions the port has
/// whatever mentions them; `outline` finds the statements of a function
/// that hold every call of it to the given callees; `shim` says what the
/// shim can't call or make, so that nothing it can't is bound or outlined.
/// So this is the boundary that the port is built of as it is: nothing is
/// found about it later but what lowering finds (see `settle.rs`).
pub(crate) fn compute<'k>(
    cx: &Cx<'k>,
    ov: &Overrides,
    (open, is_root): (&Opened, &dyn Fn(FunDeclId) -> bool),
    contexts: &crate::par::Contexts<Cx<'k>>,
    (outline, shim): (FindOutlines, &Shim),
    (scans, memo): (&Scans<Scan>, &Memo),
    mentioned: &Mentioned,
) -> Boundary {
    let k = cx.k;
    memo.start();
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
        } else if cx.is_hidden(d.def_id)
            && d.generics.types.is_empty()
            && d.generics.const_generics.is_empty()
        {
            // BAML has no other form for a type it can't see inside. A use
            // of one with parameters is bound when a signature needs it.
            bound_types.insert(Inst::whole(d.def_id), vec![Blocker::Leaf]);
        }
    }
    for t in &cx.conventions.static_refs {
        bound_types.insert(Inst::whole(*t), vec![Blocker::Leaf]);
    }
    // The handles that no function is the reason for.
    let fixed_types = bound_types.clone();
    let traits = TraitImpls::new(cx);
    let roots = local_fns.iter().map(|d| d.def_id);
    let program = Program {
        cx,
        ov,
        open,
        contexts,
        shim,
        local_fns: &local_fns,
        mentioned,
        traits: &traits,
        scans,
        memo,
        roots: roots.filter(|f| is_root(*f)).collect(),
        statics: crate::statics::readers(cx, &local_fns, &mentioned.globals),
        entries: crate::emit::roots(cx),
        applied: RefCell::new(ov.applied.clone()),
        passed: OnceCell::new(),
        passers: OnceCell::new(),
    };
    let mut freed = BTreeSet::new();
    let mut bound_for = vec![];
    // Binding a type blocks the functions that read its fields, which may
    // need more types bound, so this runs until no new type is needed.
    loop {
        let stage = program.stage(&bound_types);
        let at = At {
            program: &program,
            bound_types: &bound_types,
            stage: &stage,
        };
        // Outlining a function ports it, which can leave its callers kept
        // only for calls to it, so this runs until no new outline is found.
        let mut outlines = Outlines::default();
        let mut not_outlined = BTreeMap::new();
        let mut sought: Sought = FxHashMap::default();
        let mut ground = Ground::new(&at, &freed);
        let climb = loop {
            let climb = climb(&at, &ground, &outlines, &freed);
            if !climb.asked.is_empty() {
                break climb;
            }
            if !climb.freed.is_empty() {
                freed.extend(climb.freed);
                ground = Ground::new(&at, &freed);
                continue;
            }
            let mut found_now: BTreeMap<FunDeclId, Vec<Outline>> = BTreeMap::new();
            for (id, blockers) in &climb.unportable {
                let outlines_could_hold = blockers
                    .iter()
                    .all(|b| matches!(b, Blocker::Calls(_) | Blocker::Holed | Blocker::Opaque(_)));
                if !outlines_could_hold || outlines.of.contains_key(id) {
                    continue;
                }
                let found = match sought.get(id) {
                    Some((for_blockers, found)) if for_blockers == blockers => found.clone(),
                    _ => {
                        let found = at.outlines(*id, blockers, outline);
                        if let Some(found) = &found {
                            sought.insert(*id, (blockers.clone(), found.clone()));
                        }
                        let Some(found) = found else {
                            continue;
                        };
                        found
                    }
                };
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
                outlines.insert(cx, id, o);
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
        let crosses: BTreeMap<&FnInst, &Rc<Crossable>> = climb.crosses.iter().collect();
        for (f, c) in &crosses {
            if let Crossable::NeedsTypes(ts) = &***c {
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
            drop(crosses);
            let mut b = finish(climb, &at);
            b.mentioned = mentioned.clone();
            b.stage = Some(Rc::clone(&stage));
            // No binding is made for a use the shim can't call, and no type
            // is a handle for one: what calls it stays in Rust with it. The
            // handles so far may be for it, so they are sought again.
            let uncallable = uncallable(&at, &b);
            let mut outlines = outlines.of;
            outlines.retain(|id, _| !b.unportable.contains_key(id));
            b.outlines = outlines;
            // Nor does a function run as BAML that has a hole: it would
            // panic. Which do is only known from the boundary, so they are
            // kept, they or their statements, until none of them runs.
            let holed = wanting(cx, &b, ov, &program.applied.borrow());
            if !uncallable.is_empty() || !holed.is_empty() {
                memo.opaque.borrow_mut().extend(uncallable);
                program.applied.borrow_mut().extend(holed);
                bound_types.clone_from(&fixed_types);
                freed.clear();
                bound_for.clear();
                continue;
            }
            b.not_outlined = not_outlined;
            b.bound_for = bound_for;
            b.overrides = ov.clone();
            b.overrides.applied = program.applied.take();
            b.opaque.clone_from(&memo.opaque.borrow());
            b.by_value.clone_from(&stage.carried);
            b.plain.clone_from(&stage.plain);
            b.bound_types = bound_types;
            memo.end();
            return b;
        }
        let mut new = vec![];
        for (t, bs) in needed {
            if let Some(Blocker::Handle(f)) = bs.first() {
                let calls = calls_to_cause(*f, &climb.unportable, &outlines.of);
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

/// The uses that `b` binds for what the port is for, `main` and the tests or
/// every function, and that the shim can't call, with why. A binding that
/// nothing of those calls is not written, and calls nothing.
fn uncallable(at: &At, b: &Boundary) -> Vec<(FnInst, String)> {
    let cx = at.program.cx;
    let uses: BTreeSet<&FnInst> = match reach(cx, b) {
        Some(reached) => {
            let roots = crate::emit::roots(cx).unwrap_or_default();
            let roots = roots.iter().map(|f| Inst::whole(*f));
            let ported = reached.ported.iter().filter_map(|f| b.callers.get(f));
            let called: BTreeSet<&FnInst> = ported.flatten().collect();
            let bound = b.bound_fns.keys();
            bound
                .filter(|u| called.contains(u) || roots.clone().any(|r| r == **u))
                .collect()
        }
        None => b.bound_fns.keys().collect(),
    };
    let why = |u: &FnInst| Some(format!("the shim can't call it: {}", at.uncallable(u)?));
    uses.into_iter()
        .filter_map(|u| Some((u.clone(), why(u)?)))
        .collect()
}

/// The functions `main` or a test runs as BAML in `b` whose holes are to
/// count besides those of `applied`. What a function has no BAML for can be
/// in statements that stay in Rust once a callee does, for a type that one
/// makes a handle, so a function that calls another of them waits for it,
/// unless they all wait for each other.
pub(crate) fn wanting(
    cx: &Cx,
    b: &Boundary,
    ov: &Overrides,
    applied: &BTreeSet<FunDeclId>,
) -> Vec<FunDeclId> {
    let ran = reach(cx, b).map(|r| r.ported).unwrap_or_default();
    let lacks = |f: &FunDeclId| ov.holes.get(f).is_some_and(|h| !outlined(cx, b, *f, h));
    let wanting = ran.into_iter().filter(|f| !applied.contains(f));
    let wanting: BTreeSet<FunDeclId> = wanting.filter(lacks).collect();
    let waits = |f: &FunDeclId| b.callees(*f).any(|g| g != *f && wanting.contains(&g));
    let first: Vec<FunDeclId> = wanting.iter().copied().filter(|f| !waits(f)).collect();
    if first.is_empty() {
        wanting.into_iter().collect()
    } else {
        first
    }
}

/// Whether the statements of `f` that `b` keeps in Rust have all of
/// `holes`, which BAML then has no need of.
fn outlined(cx: &Cx, b: &Boundary, f: FunDeclId, holes: &Holes) -> bool {
    let (Some(outlines), Some(sites)) = (b.outlines.get(&f), &holes.sites) else {
        return false;
    };
    let mut kept = vec![];
    cx.k.fun_decls[f].body.dyn_visit(|s: &Statement| {
        if outlines.iter().any(|o| o.stmts.contains(&s.id)) {
            kept.push(s.span.data());
        }
    });
    let within = |site: &SpanData, s: &SpanData| {
        s.file_id == site.file_id && s.beg <= site.beg && site.end <= s.end
    };
    sites
        .iter()
        .all(|site| kept.iter().any(|s| within(site, s)))
}

/// The outlines found so far for one set of handles.
#[derive(Default)]
struct Outlines {
    of: BTreeMap<FunDeclId, Vec<Outline>>,
    /// The functions and the globals that each function's outlines name.
    named: BTreeMap<FunDeclId, (BTreeSet<FunDeclId>, BTreeSet<GlobalDeclId>)>,
}

impl Outlines {
    fn insert(&mut self, cx: &Cx, id: FunDeclId, outlines: Vec<Outline>) {
        let named = crate::statics::outlined(cx, &cx.k.fun_decls[id], &outlines);
        self.named.insert(id, named);
        self.of.insert(id, outlines);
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
    stage: &'a Stage,
}

impl<'a> At<'a, '_, '_> {
    /// The mentions of `f`, with the calls of it as a `clone` (see [`clones`]).
    fn uses(&self, f: FunDeclId) -> Option<&'a BTreeSet<Use>> {
        let clones = self.stage.clones.get(&f);
        clones.or_else(|| self.program.mentioned.uses.get(&f))
    }

    /// The functions `f` mentions, with each `clone` it calls.
    fn callees(&self, f: FunDeclId) -> impl Iterator<Item = FunDeclId> + use<'a> {
        self.stage.callees.of(f).iter().copied()
    }

    /// What [`with_handles`] gives for the local function `f`.
    fn scan(&self, f: FunDeclId) -> Option<Rc<Scan>> {
        if let Some(known) = self.stage.scans.borrow().get(&f) {
            return known.clone();
        }
        let cx = self.program.cx;
        let d = cx.k.fun_decls.get(f).filter(|d| d.item_meta.is_local);
        let scan = d.map(|d| {
            let fixed = || fixed_blockers(cx, d);
            let types = &self.stage.types;
            (self.program.scans).of(cx, d, types, fixed, |fixed| {
                with_handles(cx, d, fixed, &self.access())
            })
        });
        self.stage.scans.borrow_mut().insert(f, scan.clone());
        scan
    }

    /// Scans the local functions on many threads, so that [`Self::scan`]
    /// has what it asks for. Which of them a boundary looks at is only
    /// known from the scans of others.
    fn warm(&self) {
        let (program, stage) = (self.program, self.stage);
        if stage.warmed.replace(true) {
            return;
        }
        let cx = program.cx;
        let ds = program.local_fns;
        let (bound_types, plain, carried) = (self.bound_types, &stage.plain, &stage.carried);
        let (open, traits) = (program.open, program.traits);
        let scan = |cx: &Cx, d: &FunDecl, fixed: &Scan| {
            let access = AccessCx {
                cx,
                bound_types,
                plain,
                carried,
                open,
                traits,
            };
            with_handles(cx, d, fixed, &access)
        };
        let fixed = |cx: &Cx, d: &FunDecl| fixed_blockers(cx, d);
        (program.scans).warm(cx, program.contexts, ds, &stage.types, &fixed, &scan);
    }

    /// What keeps `f` in Rust by itself, given the `outlines` it has and
    /// the functions of leaves that are `freed`, and whether it is a
    /// function of a leaf that nothing else keeps there.
    fn own(&self, f: FunDeclId, outlines: &Outlines, freed: &BTreeSet<FunDeclId>) -> Own {
        let (cx, ov) = (self.program.cx, self.program.ov);
        let Some(scan) = self.scan(f) else {
            let blockers = if foreign_initializer(cx, f) {
                vec![Blocker::NoBody]
            } else {
                vec![]
            };
            return Own {
                blockers,
                portable_leaf: false,
            };
        };
        let outlined = outlines.of.contains_key(&f);
        let mut blockers = scan.0.clone();
        if outlined {
            blockers.retain(|b| !matches!(b, Blocker::Opaque(_)));
        }
        if ov.unported.contains_key(&f) {
            blockers.push(Blocker::Unported);
        }
        if !outlined && self.program.applied.borrow().contains(&f) {
            blockers.push(Blocker::Holed);
        }
        let leaf = self.program.mentioned.leaves.contains(&f) && !freed.contains(&f);
        let portable_leaf = leaf && blockers.is_empty();
        if leaf {
            blockers = vec![Blocker::Leaf];
        }
        Own {
            blockers,
            portable_leaf,
        }
    }

    /// Which of the stage's uses `i` is.
    fn inst(&self, i: &FnInst) -> usize {
        let insts = &mut *self.stage.insts.borrow_mut();
        if let Some(known) = insts.index.get(i) {
            return *known;
        }
        insts.all.push((i.clone(), OnceCell::new()));
        insts.index.insert(i.clone(), insts.all.len() - 1);
        insts.all.len() - 1
    }

    /// Whether the use `i` of the stage's crosses.
    fn crossed(&self, i: usize) -> Rc<Crossable> {
        let insts = self.stage.insts.borrow();
        let (i, crossed) = &insts.all[i];
        Rc::clone(crossed.get_or_init(|| self.crossable(i)))
    }

    /// The mentions of `id`, as a climb reads them.
    fn uses_of(&self, id: FunDeclId) -> Rc<UsesOf> {
        if let Some(known) = self.stage.uses.borrow().get(&id) {
            return Rc::clone(known);
        }
        let (program, stage) = (self.program, self.stage);
        let drop = program.mentioned.drops.contains(&id);
        let access = self.access();
        let by = self.uses(id).into_iter().flatten().map(|u| UseOf {
            caller: u.caller,
            by_handle: drop && !stage.ran_drops.contains(&(u.caller, id)),
            inst: u.inst.as_ref().map(|i| self.inst(i)),
            passed_to: u.passed_to.clone().map(Rc::new),
            fmt: access.fmt_access(id, u.inst.as_ref()).map(Box::new),
        });
        let of = Rc::new(UsesOf {
            whole: (!is_generic(program.cx, id)).then(|| self.inst(&Inst::whole(id))),
            by: by.collect(),
        });
        stage.uses.borrow_mut().insert(id, Rc::clone(&of));
        of
    }

    fn crossable(&self, i: &FnInst) -> Rc<Crossable> {
        let cx = self.program.cx;
        let mut crossed = self.program.memo.crossed.borrow_mut();
        let known = crossed.entry(i.clone()).or_insert_with(|| {
            let mut types = crate::scans::types_in(cx.k, &cx.k.fun_decls[i.id].signature);
            types.extend(crate::scans::types_in(cx.k, &i.args));
            types.sort_unstable();
            types.dedup();
            let found = vec![];
            Crossed { types, found }
        });
        let seen = self.stage.types.state(known.types.iter().copied());
        if let Some(known) = known.found.iter().find(|f| f.seen == seen) {
            if let Some(noted) = &known.noted {
                noted.again(cx);
            }
            return Rc::clone(&known.crosses);
        }
        let (bound_types, stage) = (self.bound_types, self.stage);
        let by_value = (&stage.plain, &stage.carried);
        let (c, noted) = Noted::of(cx, || crossable(cx, i, bound_types, by_value));
        let c = Rc::new(c);
        let found = Found {
            seen,
            crosses: Rc::clone(&c),
            noted: noted.map(Rc::from),
            uncallable: OnceCell::new(),
        };
        known.found.push(found);
        c
    }

    /// Why no binding can call the use `i`, which crosses, when none can.
    fn uncallable(&self, i: &FnInst) -> Option<String> {
        let crossed = self.program.memo.crossed.borrow();
        let known = &crossed[i];
        let seen = self.stage.types.state(known.types.iter().copied());
        let found = known.found.iter().find(|f| f.seen == seen);
        let found = found.expect("a use that crosses was asked about");
        let (bound_types, carried) = (self.bound_types, &self.stage.carried);
        let shim = self.program.shim;
        let why = found
            .uncallable
            .get_or_init(|| (shim.uncallable)(bound_types, carried, i));
        why.clone()
    }

    /// The statements of `id`, kept in Rust for `blockers` that outlines
    /// could hold, that do hold them; `None` when it has holes nowhere in
    /// particular.
    fn outlines(
        &self,
        id: FunDeclId,
        blockers: &[Blocker],
        outline: FindOutlines,
    ) -> Option<Result<Vec<Outline>, String>> {
        let (cx, ov, memo) = (self.program.cx, self.program.ov, self.program.memo);
        let (bound_types, stage) = (self.bound_types, self.stage);
        let by_value = (&stage.plain, &stage.carried);
        let calls = blockers.iter().filter_map(|b| match b {
            Blocker::Calls(f) => Some(*f),
            _ => None,
        });
        let applied = self.program.applied.borrow().contains(&id);
        let mut sites = match ov.holes.get(&id).filter(|_| applied) {
            Some(h) => h.sites.clone()?,
            None => vec![],
        };
        let scan = self.scan(id);
        sites.extend(scan.iter().flat_map(|s| &s.2));
        let key = (id, calls.collect(), sites);
        let seen = self.program.scans.seen(id, &self.stage.types);
        let seen = seen.expect("a function with blockers was scanned");
        if let Some(known) = memo.outlined.borrow().get(&key)
            && let Some((_, found, noted)) = known.iter().find(|(key, ..)| *key == seen)
        {
            if let Some(noted) = noted {
                noted.again(cx);
            }
            return Some(found.clone());
        }
        let (_, callees, sites) = &key;
        let accept = |o: &Outline| {
            outline_crosses(cx, o, bound_types, by_value)?;
            match (self.program.shim.unoutlinable)(bound_types, by_value.1, id, o) {
                Some(why) => Err(format!("no function can be made of it: {why}")),
                None => Ok(()),
            }
        };
        let d = &cx.k.fun_decls[id];
        let (found, noted) = Noted::of(cx, || outline(d, callees, sites, &accept));
        let mut outlined = memo.outlined.borrow_mut();
        let known = outlined.entry(key).or_default();
        known.push((seen, found.clone(), noted.map(Rc::from)));
        Some(found)
    }

    /// Whether `f` only passes `g` to callees that are `kept` in Rust, which
    /// call it there: no BAML runs it for `f`.
    fn only_passed(&self, f: FunDeclId, g: FunDeclId, kept: impl Fn(FunDeclId) -> bool) -> bool {
        let to = (self.program.passes(f, g))
            .then(|| self.uses(g).and_then(|uses| passed_to(uses, f)))
            .flatten();
        to.is_some_and(|to| to.iter().all(|c| kept(*c)))
    }

    fn access(&self) -> AccessCx<'a, '_> {
        AccessCx {
            cx: self.program.cx,
            bound_types: self.bound_types,
            plain: &self.stage.plain,
            carried: &self.stage.carried,
            open: self.program.open,
            traits: self.program.traits,
        }
    }
}

/// What keeps a function in Rust by itself.
struct Own {
    blockers: Vec<Blocker>,
    /// Whether it is a function of a leaf that nothing else keeps there.
    portable_leaf: bool,
}

/// The functions looked at for one set of handles and of leaves that are
/// freed: those the port has whatever mentions them, and what each mentions
/// that may run as BAML. What a function kept in Rust for more than an
/// outline could hold mentions runs in Rust with it, so it is not looked at,
/// and nothing is found about it; nor is what a function only passes to
/// such callees. Outlines change none of this.
struct Ground {
    /// By the numbers of the functions.
    examined: FixedBitSet,
    /// What keeps each in Rust by itself, with no outlines.
    own: BTreeMap<FunDeclId, Vec<Blocker>>,
    /// The functions of leaves that nothing else keeps in Rust.
    portable_leaves: FxHashSet<FunDeclId>,
    /// Which of [`Stage::insts`] the shim can't call, with why.
    opaque: FxHashMap<usize, Rc<Crossable>>,
    /// Those that the binary's `main` and the tests reach in the same way,
    /// when the port is for them.
    reached: Option<FixedBitSet>,
}

impl Ground {
    fn new(at: &At, freed: &BTreeSet<FunDeclId>) -> Self {
        let outlines = Outlines::default();
        let mut ground = Ground {
            examined: FixedBitSet::with_capacity(at.program.cx.k.fun_decls.slot_count()),
            own: BTreeMap::new(),
            portable_leaves: FxHashSet::default(),
            opaque: FxHashMap::default(),
            reached: None,
        };
        at.warm();
        let may_port = |b: &Blocker| matches!(b, Blocker::Opaque(_) | Blocker::Holed);
        // No outline ports a callee kept for more than this.
        let kept = |c| !at.own(c, &outlines, freed).blockers.iter().all(may_port);
        let runs = |f: FunDeclId, g: &FunDeclId| !at.only_passed(f, *g, kept);
        let mut next: Vec<FunDeclId> = at.program.roots.iter().rev().copied().collect();
        while let Some(f) = next.pop() {
            if ground.examined.put(f.index()) {
                continue;
            }
            let own = at.own(f, &outlines, freed);
            if own.portable_leaf {
                ground.portable_leaves.insert(f);
            }
            if own.blockers.iter().all(may_port) {
                let callees = at.callees(f);
                next.extend(callees.filter(|g| !ground.examined.contains(g.index()) && runs(f, g)));
            }
            if !own.blockers.is_empty() {
                ground.own.insert(f, own.blockers);
            }
        }
        if let Some(entries) = &at.program.entries {
            let mut reached = FixedBitSet::with_capacity(ground.examined.len());
            let mut next = entries.clone();
            while let Some(f) = next.pop() {
                if !ground.examined.contains(f.index()) || reached.put(f.index()) {
                    continue;
                }
                let own = ground.own.get(&f);
                if own.is_none_or(|own| own.iter().all(may_port)) {
                    let callees = at.callees(f);
                    next.extend(callees.filter(|g| !reached.contains(g.index()) && runs(f, g)));
                }
            }
            ground.reached = Some(reached);
        }
        for (i, why) in &*at.program.memo.opaque.borrow() {
            let why = Rc::new(Crossable::No(why.clone()));
            ground.opaque.insert(at.inst(i), why);
        }
        ground
    }
}

/// The functions a climb keeps in Rust.
struct Kept {
    /// Why each is kept, by its number; nothing for one that is not.
    why: Vec<Vec<Blocker>>,
}

impl Kept {
    fn new(slots: usize) -> Self {
        Kept {
            why: vec![vec![]; slots],
        }
    }

    fn has(&self, f: FunDeclId) -> bool {
        self.why.get(f.index()).is_some_and(|why| !why.is_empty())
    }

    /// Those kept, in the order of their numbers.
    fn all(&self) -> impl Iterator<Item = FunDeclId> + '_ {
        let kept = self
            .why
            .iter()
            .enumerate()
            .filter(|(_, why)| !why.is_empty());
        kept.map(|(i, _)| FunDeclId::new(i))
    }

    fn into_map(self) -> BTreeMap<FunDeclId, Vec<Blocker>> {
        let kept = self.why.into_iter().enumerate();
        let kept = kept.filter(|(_, why)| !why.is_empty());
        kept.map(|(i, why)| (FunDeclId::new(i), why)).collect()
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

/// A use that a climb asked about.
const ASKED: u8 = 1;
/// A use that ported code makes.
const CALLED: u8 = 2;

/// The unportable functions of `ground`: those with a blocker, then the
/// callers of each one through a use whose signature can't cross.
fn climb(at: &At, ground: &Ground, outlines: &Outlines, freed: &BTreeSet<FunDeclId>) -> Climb {
    let (program, stage) = (at.program, at.stage);
    // Whether `main` or a test runs `f` as BAML, when the port is for them.
    let matters = |f: FunDeclId| {
        ground
            .reached
            .as_ref()
            .is_none_or(|r| r.contains(f.index()))
    };
    let mut unportable = Kept::new(program.cx.k.fun_decls.slot_count());
    for (f, why) in &ground.own {
        unportable.why[f.index()].clone_from(why);
    }
    for f in outlines.of.keys() {
        unportable.why[f.index()] = at.own(*f, outlines, freed).blockers;
    }
    let in_rust = |f: &FunDeclId| {
        if ground.examined.contains(f.index()) && !outlines.of.contains_key(f) {
            ground.own.contains_key(f)
        } else {
            !at.own(*f, outlines, freed).blockers.is_empty()
        }
    };
    let mut work: Vec<FunDeclId> = unportable.all().collect();
    work.reverse();
    // What was asked of each of the stage's uses.
    let mut flags: Vec<u8> = vec![];
    let flag = |flags: &mut Vec<u8>, i: usize, flag: u8| {
        if flags.len() <= i {
            flags.resize(i + 1, 0);
        }
        flags[i] |= flag;
    };
    let crossed = |i: usize| match ground.opaque.get(&i) {
        Some(no) => Rc::clone(no),
        None => at.crossed(i),
    };
    let mut asked = BTreeSet::new();
    // Types become handles for what `main` and the tests reach, not for the
    // rest: `matters` says whether they reach the caller.
    let mut cross = |i: usize, matters: bool| -> bool {
        flag(&mut flags, i, ASKED);
        match &*crossed(i) {
            Crossable::Yes => true,
            Crossable::NeedsTypes(_) => matters,
            Crossable::Asks(how, _) => {
                if matters {
                    asked.insert(*how);
                }
                false
            }
            Crossable::No(_) => false,
        }
    };
    // The calls of `id` that ported code leaves to run in Rust.
    let runs_in_rust = |u: &UseOf, id: FunDeclId| {
        let outlined = |os: &Vec<Outline>| os.iter().any(|o| o.callees.contains(&id));
        // The binding of an `async fn` runs its future for all that await it.
        let awaited = program.cx.async_fn_of(id).is_some_and(|f| f != u.caller);
        u.by_handle
            || awaited
            || outlines.of.get(&u.caller).is_some_and(outlined)
            || u.passed_to
                .as_ref()
                .is_some_and(|to| to.iter().all(in_rust))
    };
    let mut formats: BTreeMap<FunDeclId, BTreeSet<(TypeInst, Access)>> = BTreeMap::new();
    let mut newly_freed = BTreeSet::new();
    while let Some(id) = work.pop().or_else(|| {
        share_statics(at, ground, outlines, &mut unportable, &mut work);
        work.pop()
    }) {
        let of = at.uses_of(id);
        if let Some(whole) = of.whole {
            cross(whole, matters(id));
        }
        for u in of
            .by
            .iter()
            .filter(|u| ground.examined.contains(u.caller.index()))
        {
            if runs_in_rust(u, id) {
                continue;
            }
            let matters = matters(u.caller);
            if u.inst.is_some_and(|i| cross(i, matters)) {
                continue;
            }
            if let Some(a) = &u.fmt {
                formats.entry(u.caller).or_default().insert((**a).clone());
                continue;
            }
            if !unportable.has(u.caller) && matters && ground.portable_leaves.contains(&id) {
                newly_freed.insert(id);
                continue;
            }
            let blockers = &mut unportable.why[u.caller.index()];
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
    for id in unportable.all() {
        let of = at.uses_of(id);
        for u in of
            .by
            .iter()
            .filter(|u| ground.examined.contains(u.caller.index()))
        {
            if let Some(i) = u.inst
                && !unportable.has(u.caller)
                && !runs_in_rust(u, id)
            {
                flag(&mut flags, i, CALLED);
            }
        }
    }
    let mut crosses: FxHashMap<FnInst, Rc<Crossable>> = FxHashMap::default();
    let insts = stage.insts.borrow();
    for (i, flags) in flags.iter().enumerate().filter(|(_, f)| **f & ASKED != 0) {
        let (inst, c) = (&insts.all[i].0, crossed(i));
        let entry =
            || at.uses(inst.id).is_none() && (ground.reached.is_none() || *c == Crossable::Yes);
        let refused = matches!(*c, Crossable::No(_) | Crossable::Asks(..));
        if flags & CALLED != 0 || refused || entry() {
            crosses.insert(inst.clone(), c);
        }
    }
    Climb {
        unportable: unportable.into_map(),
        crosses,
        formats,
        freed: newly_freed,
        asked,
    }
}

/// Moves every function looked at that names a changing static to Rust, and
/// into `work`, once Rust reaches that static.
fn share_statics(
    at: &At,
    ground: &Ground,
    outlines: &Outlines,
    unportable: &mut Kept,
    work: &mut Vec<FunDeclId>,
) {
    let program = at.program;
    let cx = program.cx;
    // Only a static that a function still to port names can move one.
    let moves = |f: &FunDeclId| ground.examined.contains(f.index()) && !unportable.has(*f);
    let statics = program.statics.iter();
    let statics: Vec<_> = statics.filter(|(_, by)| by.iter().any(moves)).collect();
    if statics.is_empty() {
        return;
    }
    // The functions Rust reaches, by their numbers.
    let mut reached = FixedBitSet::with_capacity(unportable.why.len());
    let mut next: Vec<FunDeclId> = vec![];
    let mut reach = |f: FunDeclId, next: &mut Vec<FunDeclId>| {
        if !reached.put(f.index()) {
            next.push(f);
        }
    };
    for f in unportable.all() {
        reach(f, &mut next);
    }
    for (callee, to) in program.passed() {
        if !to.is_empty() && to.iter().all(|f| unportable.has(*f)) {
            reach(*callee, &mut next);
        }
    }
    let mut named: BTreeSet<GlobalDeclId> = BTreeSet::new();
    for (fns, globals) in outlines.named.values() {
        for f in fns {
            reach(*f, &mut next);
        }
        named.extend(globals);
    }
    while let Some(f) = next.pop() {
        for g in at.callees(f) {
            reach(g, &mut next);
        }
    }
    for (g, readers) in statics {
        let foreign = !cx.k.global_decls[*g].item_meta.is_local;
        let reaches = |f: &FunDeclId| reached.contains(f.index());
        if !foreign && !named.contains(g) && !readers.iter().any(reaches) {
            continue;
        }
        let examined = |f: &&FunDeclId| ground.examined.contains(f.index());
        for f in readers.iter().filter(examined) {
            if !unportable.has(*f) {
                unportable.why[f.index()] = vec![Blocker::Static(*g)];
                work.push(*f);
            }
        }
    }
}

pub(crate) fn is_generic(cx: &Cx, id: FunDeclId) -> bool {
    let g = &cx.k.fun_decls[id].generics;
    !g.types.is_empty() || !g.const_generics.is_empty()
}

/// The boundary for what `climb` found.
fn finish(climb: Climb, at: &At) -> Boundary {
    let mut out = Boundary::default();
    // What only functions kept in Rust mention runs there with them.
    let mut used: FxHashSet<FunDeclId> = FxHashSet::default();
    let mut next = at.program.roots.clone();
    let kept = |c| climb.unportable.contains_key(&c);
    while let Some(f) = next.pop() {
        if used.insert(f) && !kept(f) {
            let callees = at.callees(f);
            next.extend(callees.filter(|g| !used.contains(g) && !at.only_passed(f, *g, kept)));
        }
    }
    for f in used.iter().filter(|f| !climb.unportable.contains_key(f)) {
        let scan = at.scan(*f);
        out.accessors
            .extend(scan.iter().flat_map(|s| s.1.iter().cloned()));
        let formats = climb.formats.get(f);
        out.accessors.extend(formats.into_iter().flatten().cloned());
    }
    // The entry point shows the error that `main` fails with.
    let cx = at.program.cx;
    if let Some(main) = crate::emit::binary_main(cx)
        && let output = &cx.k.fun_decls[main].signature.output
        && let Some(error) = crate::emit::fallible_unit(cx, output)
        && let TyKind::Adt(r) = error.kind()
        && let Some(t) = at.access().handle_of(r)
    {
        out.accessors.insert((t, Access::Fmt { debug: true }));
    }
    for (id, mut blockers) in climb.unportable {
        blockers.sort();
        out.unportable.insert(id, blockers);
    }
    let crosses: BTreeMap<FnInst, Rc<Crossable>> = climb.crosses.into_iter().collect();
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
    let mut bound: BTreeSet<FunDeclId> = BTreeSet::new();
    bound.extend(out.bound_fns.keys().map(|i| i.id));
    for callee in bound {
        for u in at.uses(callee).into_iter().flatten() {
            if let Some(i) = &u.inst
                && out.bound_fns.contains_key(i)
                && used.contains(&u.caller)
                && !out.in_rust(u.caller)
            {
                out.callers.entry(u.caller).or_default().insert(i.clone());
            }
        }
    }
    let local = at.program.local_fns.iter().map(|d| d.def_id);
    for f in local.filter(|f| !used.contains(f)) {
        out.unportable
            .entry(f)
            .or_insert_with(|| vec![Blocker::Unused]);
    }
    out
}

/// What the roots reach through the call graph: the functions that run as
/// BAML, and those that stay in Rust.
pub(crate) struct Reach {
    pub ported: BTreeSet<FunDeclId>,
    pub rust: BTreeSet<FunDeclId>,
}

/// The functions `main` and the tests reach. A function kept in Rust counts
/// once and is not followed: what it calls runs in Rust too.
pub(crate) fn reach(cx: &Cx, b: &Boundary) -> Option<Reach> {
    Some(reach_from(b, crate::emit::roots(cx)?))
}

fn reach_from(b: &Boundary, roots: Vec<FunDeclId>) -> Reach {
    let all = closure(roots.clone(), |f| b.callees(f));
    let mut ported = BTreeSet::new();
    let mut work = roots;
    while let Some(f) = work.pop() {
        if b.in_rust(f) || !ported.insert(f) {
            continue;
        }
        // What `f` only passes to Rust runs there.
        let runs = |g: &FunDeclId| {
            let to = b.passed_to(f, *g);
            !to.is_some_and(|to| to.iter().all(|c| b.in_rust(*c)))
        };
        work.extend(b.callees(f).filter(runs));
    }
    let rust = all.into_iter().filter(|f| !ported.contains(f)).collect();
    Reach { ported, rust }
}

/// `roots` and all that `callees` leads to from them.
fn closure<I: Iterator<Item = FunDeclId>>(
    roots: Vec<FunDeclId>,
    callees: impl Fn(FunDeclId) -> I,
) -> FxHashSet<FunDeclId> {
    let mut all: FxHashSet<FunDeclId> = roots.iter().copied().collect();
    let mut work = roots;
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
    carried: &'c BTreeSet<TypeDeclId>,
    open: &'c Opened,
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
            // A box of text or of a slice, which have no size, clones too.
            let unsized_clones = |t: &Ty| match t.kind() {
                TyKind::Adt(of) => cx.adt(of) == Adt::Str || cx.os_text(of).is_some(),
                TyKind::Slice(of, _) => can_clone(cx, of),
                _ => false,
            };
            match cx.adt(r) {
                Adt::Box if r.generics.types.iter().all(unsized_clones) => true,
                Adt::Unit | Adt::Tuple | Adt::String | Adt::Vec | Adt::Option | Adt::Box => args(),
                Adt::Foreign(k) if k == "std::process::ExitCode" => true,
                _ if let Some((key, value)) = cx.std_entries(r) => {
                    can_clone(cx, key) && value.is_none_or(|v| can_clone(cx, v))
                }
                _ => cx.time(r).is_some() || cx.is_std_data(r) || cx.has_clone(r.id) && args(),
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
        let mut dropped = vec![];
        body.body.dyn_visit_in_body(|s: &StatementKind| {
            if let StatementKind::Drop { place, .. } = s {
                self.dropped_handles(&place.ty, &mut BTreeSet::new(), &mut dropped);
            }
        });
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
                    self.open.has(r.id)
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
        needs.extend(dropped.into_iter().map(|t| (t, Access::Drop)));
        needs
    }

    /// The handles that dropping a `t` drops, each the one owner of its
    /// value, whose drop does something a program can see: what the drop
    /// glue BAML has for `t` calls [`Access::Drop`] of.
    fn dropped_handles(&self, t: &Ty, seen: &mut BTreeSet<TypeDeclId>, out: &mut Vec<TypeInst>) {
        match t.kind() {
            TyKind::Array(e, ..) | TyKind::Slice(e, _) => self.dropped_handles(e, seen, out),
            TyKind::Adt(r) if is_handle(self.cx, self.bound_types, r) => {
                let own = !self.cx.conventions.static_refs.contains(&r.id);
                if own && self.cx.drop_shows(t) {
                    out.extend(self.handle_of(r));
                }
            }
            TyKind::Adt(r) if self.cx.adt(r) != Adt::Shared => {
                for t in &r.generics.types {
                    self.dropped_handles(t, seen, out);
                }
                let local = matches!(
                    self.cx.adt(r),
                    Adt::Struct(_) | Adt::DataEnum(_) | Adt::Closure
                );
                if local && seen.insert(r.id) {
                    for t in field_types(self.cx, r.id) {
                        self.dropped_handles(&t, seen, out);
                    }
                }
            }
            _ => {}
        }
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
        // The fields as declared, whose lifetimes a use erases.
        let declared = made_fields(self.cx, &made.0, v)?;
        let crosses = fields.iter().all(|f| self.moves_out(f.ty()))
            && !declared.iter().any(|(_, t)| lasting_borrow(self.cx, t));
        crosses.then_some(made)
    }

    /// The handle a use of a bound type is, when the shim can reach inside
    /// it: a non-generic handle, or a use with concrete arguments, of a
    /// type the patch opened.
    fn handle_inst(&self, r: &TypeDeclRef) -> Option<TypeInst> {
        if !self.open.has(r.id) {
            return None;
        }
        self.handle_of(r)
    }

    /// The handle a use of a bound type is, when the shim can lock it: a
    /// non-generic handle, or a use with concrete arguments.
    fn handle_of(&self, r: &TypeDeclRef) -> Option<TypeInst> {
        handle_of(self.cx, self.bound_types, r)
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
        t.visit_once(|r: &TypeDeclRef| {
            let holds_one = self.carried.contains(&r.id) && !self.plain.contains(&r.id);
            handle |= holds_one || is_handle(self.cx, self.bound_types, r);
        });
        !handle && self.moves_out(t)
    }

    /// Whether an owned value of `t` crosses into BAML, its handles bound.
    fn moves_out(&self, t: &Ty) -> bool {
        let mut sig = Sig {
            cx: self.cx,
            bound_types: self.bound_types,
            plain: self.plain,
            carried: self.carried,
            needs: BTreeSet::new(),
            asks: None,
            in_result: false,
            lent: false,
        };
        sig.crosses(t, Position::Nested).is_ok() && sig.needs.is_empty()
    }
}

/// The handle a use of a bound type is, when the shim can lock it: a
/// non-generic handle, or a use with concrete arguments.
fn handle_of(
    cx: &Cx,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    r: &TypeDeclRef,
) -> Option<TypeInst> {
    let decl = cx.k.type_decls.get(r.id)?;
    if !decl.generics.regions.is_empty() {
        return None;
    }
    let whole = Inst::whole(r.id);
    let t = if bound_types.contains_key(&whole) {
        (decl.generics.types.is_empty() && decl.generics.const_generics.is_empty())
            .then_some(whole)?
    } else {
        inst::type_use(cx, r).filter(|t| bound_types.contains_key(t))?
    };
    cx.handle_blocker(&t).is_none().then_some(t)
}

/// Whether the parameters and the result of the outline `o` cross, with
/// no type bound that is not yet.
fn outline_crosses(
    cx: &Cx,
    o: &Outline,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    (plain, carried): (&BTreeSet<TypeDeclId>, &BTreeSet<TypeDeclId>),
) -> Result<(), String> {
    let mut sig = Sig {
        cx,
        bound_types,
        plain,
        carried,
        needs: BTreeSet::new(),
        asks: None,
        in_result: false,
        lent: false,
    };
    let mut gives_news = false;
    for p in &o.params {
        let handle = |(id, _): &(TypeDeclId, FieldId)| any_use(bound_types, *id);
        if p.fields.iter().any(handle) {
            return Err(format!("parameter `{}` is in a handle", p.name));
        }
        let ty = p.param_ty();
        let refused = |why| format!("parameter `{}`: {why}", p.name);
        let TyKind::Ref(_, inner, kind) = ty.kind() else {
            sig.crosses(&ty, Position::Param).map_err(refused)?;
            continue;
        };
        if matches!(inner.kind(), TyKind::Adt(r) if is_handle(cx, bound_types, r)) {
            sig.crosses(&ty, Position::Param).map_err(refused)?;
            continue;
        }
        gives_news |= *kind == RefKind::Mut;
        // What the statements write to a local of theirs that crosses by
        // copy comes back as a new value of it, whatever its type.
        let own = p.pass == Pass::Borrow(RefKind::Mut);
        if own && plain_field(cx, inner, plain) {
            sig.crosses(inner, Position::Nested).map_err(refused)?;
            continue;
        }
        let needed = sig.needs.clone();
        let crossed = sig.crosses(&ty, Position::Param);
        if crossed.is_ok() && sig.needs.len() == needed.len() {
            continue;
        }
        // What holds handles and is none is lent: it crosses as it does
        // where it is moved, and comes back when the statements end.
        let mut lent = Sig {
            cx,
            bound_types,
            plain,
            carried,
            needs: BTreeSet::new(),
            asks: None,
            in_result: false,
            lent: false,
        };
        let written = match kind {
            RefKind::Shared => true,
            RefKind::Mut => own || matches!(cx.pointee(inner), crate::writes::Pointee::Struct(_)),
        };
        if !written || lent.crosses(inner, Position::Nested).is_err() || !lent.needs.is_empty() {
            crossed.map_err(refused)?;
            continue;
        }
        if !p.whole {
            return Err(refused("the function moves a part of it out".into()));
        }
        if *kind == RefKind::Shared && !p.apart {
            return Err(refused("another parameter may reach it".into()));
        }
        sig.needs = needed;
    }
    sig.in_result = true;
    if let Some(e) = &o.throws {
        sig.thrown(e)
            .map_err(|why| format!("the function's error: {why}"))?;
        // The error comes apart from the new values, `null` without one.
        if gives_news && cx.needs_some(e) {
            return Err("it gives new values, and its error is nullable".into());
        }
    }
    for r in &o.results {
        if matches!(o.exit, Exit::ReturnsUnit) && cx.needs_some(&r.ty) {
            return Err(format!("`{}`, which it sets, is nullable", r.name));
        }
        let sets = |why| format!("`{}`, which it sets: {why}", r.name);
        // See `SetLocal::crossing_ty`.
        if let Some((ok, error)) = cx.result_args(&r.ty) {
            let alone = cx.is_unit(ok) && matches!(o.exit, Exit::ReturnsUnit);
            if alone || cx.needs_some(error) || (!cx.is_unit(ok) && cx.needs_some(ok)) {
                return Err(sets("a nullable `Result`".into()));
            }
            sig.crosses(ok, Position::Nested).map_err(sets)?;
            sig.crosses(error, Position::Nested).map_err(sets)?;
            continue;
        }
        sig.crosses(&r.ty, Position::Nested).map_err(sets)?;
    }
    if let Exit::Returns(r) | Exit::Always(r) = &o.exit {
        if matches!(o.exit, Exit::Returns(_)) && cx.needs_some(r) {
            return Err("the function's result is nullable".into());
        }
        sig.crosses(r, Position::Nested)
            .map_err(|why| format!("the function's result: {why}"))?;
    }
    // A std handle of `rstd` is one whatever is bound.
    sig.needs.retain(|t| crate::os::handle(cx, t.id).is_none());
    if sig.needs.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = sig.needs.iter().map(|t| cx.item_key(t.id)).collect();
    Err(format!("it needs types bound: {}", names.join(", ")))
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
        Access::Drop => format!("{name}__drop"),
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
/// `types` are those bound, and `memo` has what dropping each type ran
/// before; what it has not is found on many threads, each with one of
/// `contexts`.
fn ran_drops<'k>(
    cx: &Cx<'k>,
    contexts: &crate::par::Contexts<Cx<'k>>,
    dropped: &Dropped,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    types: &Types,
    memo: &Memo,
) -> FxHashSet<(FunDeclId, FunDeclId)> {
    let mut known = memo.ran.borrow_mut();
    let seen = |t: &Ty| {
        let mut named = vec![];
        t.visit_once(|id: &TypeDeclId| named.push(*id));
        types.seen(named.iter().copied())
    };
    let dropped: Vec<(&Ty, Key, &BTreeSet<FunDeclId>)> =
        dropped.iter().map(|(t, by)| (t, seen(t), by)).collect();
    let is_new = |t: &Ty, seen: Key| {
        let known = known.get(t);
        !known.is_some_and(|known| known.iter().any(|(key, _)| *key == seen))
    };
    let new = dropped.iter().map(|(t, seen, _)| (*t, *seen));
    let new: Vec<(&Ty, Key)> = new.filter(|(t, seen)| is_new(t, *seen)).collect();
    cx.read_for_drops();
    let ran = crate::par::map(&new, cx, contexts, &|cx, (t, _)| {
        Noted::of(cx, || cx.run_by_drop(t, &|r| is_handle(cx, bound_types, r)))
    });
    for ((t, seen), (ran, noted)) in new.into_iter().zip(ran) {
        if let Some(noted) = noted {
            noted.again(cx);
        }
        let known = known.entry(t.clone()).or_default();
        known.push((seen, Rc::new(ran)));
    }
    let mut out = FxHashSet::default();
    for (t, seen, by) in dropped {
        let (_, ran) = known[t]
            .iter()
            .find(|(key, _)| *key == seen)
            .expect("what dropping each type runs was found");
        for f in by {
            out.extend(ran.iter().map(|d| (*f, *d)));
        }
    }
    out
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
/// representation once the use's type arguments are substituted. `plain`
/// and `carried` are the types that cross by value (see [`plain_types`]).
fn crossable(
    cx: &Cx,
    f: &FnInst,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    (plain, carried): (&BTreeSet<TypeDeclId>, &BTreeSet<TypeDeclId>),
) -> Crossable {
    let d = &cx.k.fun_decls[f.id];
    if !cx.nameable(d.def_id) && !cx.reached_through_type(d) {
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
        carried,
        needs: BTreeSet::new(),
        asks: None,
        in_result: false,
        lent: false,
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
    // The binding of an `async fn` gives what awaiting its future does.
    if let Some(output) = cx.awaited(d, &sig) {
        sig.output = output;
    }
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

/// The signature of the use `f` of `d`, as Rust has it.
pub(crate) fn rust_signature(cx: &Cx, d: &FunDecl, f: &FnInst) -> FunSig {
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
    carried: &'c BTreeSet<TypeDeclId>,
    /// Local types the signature crosses with once they are bound.
    needs: BTreeSet<TypeInst>,
    /// What would let the type in the way cross.
    asks: Option<Convention>,
    /// Checking the result, where a borrowed string can cross as a copy.
    in_result: bool,
    /// Checking what a reference lends, which crosses as a copy: no handle
    /// is moved with it.
    lent: bool,
}

impl Sig<'_, '_> {
    fn refused(self, why: String) -> Crossable {
        match self.asks {
            Some(how) => Crossable::Asks(how, why),
            None => Crossable::No(why),
        }
    }

    fn crosses(&mut self, t: &Ty, pos: Position) -> Result<(), String> {
        if !self.lent && matches!(t.kind(), TyKind::Ref(..)) {
            self.lent = true;
            let crosses = self.crosses(t, pos);
            self.lent = false;
            return crosses;
        }
        match t.kind() {
            TyKind::Scalar(
                ScalarTy::Bool | ScalarTy::Char | ScalarTy::Float(_) | ScalarTy::Integer(_),
            ) => Ok(()),
            TyKind::Ref(region, ..) if let Some(r) = self.cx.static_ref(t) => {
                if self.in_result && *region != Region::Static {
                    return Err(format!("type {}", self.cx.ty_str(t)));
                }
                // Its handle then only names it (see `shim`).
                if let Some(why) = self.cx.handle_blocker(&Inst::whole(r.id)) {
                    let name = self.cx.item_key(r.id);
                    return Err(format!("{name} can't be a handle: {why}"));
                }
                Ok(())
            }
            TyKind::Adt(r) if self.cx.conventions.static_refs.contains(&r.id) => {
                Err(format!("{} by value", self.cx.item_key(r.id)))
            }
            TyKind::Adt(r) if self.cx.holds_arguments(r.id) => {
                if pos == Position::Param && !self.in_result && self.plain.contains(&r.id) {
                    Ok(())
                } else {
                    Err(format!("{} holds `fmt::Arguments`", self.cx.item_key(r.id)))
                }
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
                    if matches!(self.cx.adt(r), Adt::Struct(_))
                        && self.plain.contains(&r.id)
                        && !self.cx.holds_arguments(r.id) =>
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
            // An owned value takes the handles it holds with it.
            TyKind::Adt(r)
                if !self.lent
                    && self.carried.contains(&r.id)
                    && !is_handle(self.cx, self.bound_types, r) =>
            {
                Ok(())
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
    /// local type that can be, one of a crate kept in Rust whose contents
    /// no translation has included. A handle can't carry lifetime parameters, as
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
        let shown = matches!(decl.kind, TypeDeclKind::Struct(_) | TypeDeclKind::Enum(_))
            && !matches!(decl.src, TypeSource::Closure { .. })
            && matches!(
                self.cx.adt(r),
                Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_)
            );
        let bindable =
            decl.item_meta.is_local && r.builtin.is_none() && (shown || self.cx.is_hidden(r.id));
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
            _ if let Some((key, value)) = self.cx.std_entries(r) => {
                self.crosses(key, Position::Nested)?;
                value.map_or(Ok(()), |v| self.crosses(v, Position::Nested))
            }
            _ if self.plain.contains(&r.id)
                || self.cx.std_error(r).is_some()
                || self.cx.time(r).is_some()
                || self.cx.is_std_data(r) =>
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
/// copy, and a `fmt::Arguments` a struct has for a field as its text (see
/// [`Cx::holds_arguments`]). The type must have no type parameters and no `Drop` (the shim moves
/// its fields out), and be `open`. Nothing may point to one, as `ptr::eq`
/// does, for a copy is somewhere else: `pointed_to` has those.
///
/// The second set has those and the types that are such data but for the
/// handles they hold. A value of one crosses where it is moved, and each
/// handle in it moves with it; a borrow of one does not cross, as a copy of
/// it would take what the handles hold.
fn plain_types(
    cx: &Cx,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    pointed_to: &BTreeSet<TypeDeclId>,
    open: &Opened,
) -> (
    BTreeSet<TypeDeclId>,
    BTreeSet<TypeDeclId>,
    BTreeMap<TypeDeclId, NotPlain>,
) {
    let k = cx.k;
    let bound: BTreeSet<TypeDeclId> = bound_types.keys().map(|t| t.id).collect();
    let mut refused = BTreeMap::new();
    let mut set = BTreeSet::new();
    let candidates = k.type_decls.iter().filter(|d| {
        d.item_meta.is_local
            && !matches!(d.src, TypeSource::Closure { .. })
            && !cx.scalars.contains(&d.def_id)
            && matches!(d.kind, TypeDeclKind::Struct(_) | TypeDeclKind::Enum(_))
    });
    for d in candidates {
        let g = &d.generics;
        let why = if !(g.types.is_empty() && g.const_generics.is_empty()) {
            Some(NotPlain::Parameters)
        } else if !g.trait_clauses.is_empty() {
            Some(NotPlain::Bounds)
        } else if cx.written_drops().contains_key(&d.def_id) {
            Some(NotPlain::Drops)
        } else if pointed_to.contains(&d.def_id) {
            Some(NotPlain::PointedTo)
        } else if !open.has(d.def_id) {
            Some(NotPlain::Closed)
        } else if bound.contains(&d.def_id) || !type_blockers(cx, d.def_id).is_empty() {
            Some(NotPlain::Bound)
        } else {
            None
        };
        match why {
            Some(why) => {
                refused.insert(d.def_id, why);
            }
            None => {
                set.insert(d.def_id);
            }
        }
    }
    let candidates = set.clone();
    // The greatest set whose fields stay inside it.
    loop {
        let mut keep = BTreeSet::new();
        for &id in &set {
            let lent = cx.holds_arguments(id);
            let text = |t: &Ty| matches!(t.kind(), TyKind::Adt(r) if cx.is_arguments(r));
            let plain = |t: &Ty| plain_field(cx, t, &set) || (lent && text(t));
            if field_types(cx, id).iter().all(plain) {
                keep.insert(id);
            }
        }
        if keep.len() == set.len() {
            break;
        }
        set = keep;
    }
    // The entry point borrows the error `main` fails with, to show it.
    let shown = crate::emit::binary_main(cx).and_then(|main| {
        let output = &k.fun_decls[main].signature.output;
        match crate::emit::fallible_unit(cx, output)?.kind() {
            TyKind::Adt(r) => Some(r.id),
            _ => None,
        }
    });
    // The same of those left, whose fields may be handles too. A copy of
    // one would be a second owner of what its handles hold.
    let may_carry = |id: &TypeDeclId| {
        !set.contains(id)
            && !cx.holds_arguments(*id)
            && !cx.is_copy(&crate::emit::plain_ty(cx, *id))
            && shown != Some(*id)
    };
    let mut carried: BTreeSet<TypeDeclId> = candidates.iter().copied().filter(may_carry).collect();
    let handle = |r: &TypeDeclRef| handle_of(cx, bound_types, r).is_some();
    loop {
        let mut keep = BTreeSet::new();
        for &id in &carried {
            let moves =
                |t: &Ty| plain_field(cx, t, &set) || moved_field(cx, t, &set, &carried, &handle);
            match field_types(cx, id).into_iter().find(|t| !moves(t)) {
                Some(field) => {
                    refused.insert(id, NotPlain::Field(field));
                }
                None => {
                    keep.insert(id);
                }
            }
        }
        if keep.len() == carried.len() {
            break;
        }
        carried = keep;
    }
    for id in candidates.difference(&carried) {
        let field = field_types(cx, *id)
            .into_iter()
            .find(|t| !plain_field(cx, t, &set));
        if let (false, Some(field)) = (set.contains(id), field) {
            refused.entry(*id).or_insert(NotPlain::Field(field));
        }
    }
    carried.extend(&set);
    // A handle says what it holds that made it one.
    for t in bound_types.keys() {
        let field = |f: &Ty| !plain_field(cx, f, &set);
        if let Some(NotPlain::Bound) = refused.get(&t.id)
            && let Some(f) = field_types(cx, t.id).into_iter().find(field)
        {
            refused.insert(t.id, NotPlain::Field(f));
        }
    }
    (set, carried, refused)
}

/// Whether a field of type `t` that holds a handle moves across with the
/// value it is in: it is a `handle`, a type that is `carried`, or a
/// container that owns such values. The `plain` types cross as copies.
fn moved_field(
    cx: &Cx,
    t: &Ty,
    plain: &BTreeSet<TypeDeclId>,
    carried: &BTreeSet<TypeDeclId>,
    handle: &dyn Fn(&TypeDeclRef) -> bool,
) -> bool {
    let TyKind::Adt(r) = t.kind() else {
        return false;
    };
    if handle(r) {
        return true;
    }
    let moves = |a: &Ty| plain_field(cx, a, plain) || moved_field(cx, a, plain, carried, handle);
    match cx.adt(r) {
        Adt::Tuple | Adt::Vec | Adt::Box => r.generics.types.iter().all(moves),
        Adt::Option => {
            let inner = &r.generics.types[TypeVarId::new(0)];
            !cx.needs_some(inner) && moves(inner)
        }
        Adt::Struct(_) | Adt::DataEnum(_) => r.generics.types.is_empty() && carried.contains(&r.id),
        _ => false,
    }
}

/// Why a local type does not cross by value (see [`plain_types`]).
pub(crate) enum NotPlain {
    Parameters,
    Bounds,
    Drops,
    PointedTo,
    Closed,
    /// It is a handle already, or holds what only Rust can.
    Bound,
    /// It has a field of this type, which does not.
    Field(Ty),
}

pub(crate) fn field_types(cx: &Cx, id: TypeDeclId) -> Vec<Ty> {
    let mut out = vec![];
    cx.k.type_decls[id]
        .kind
        .visit_once(|f: &charon_lib::ast::Field| out.push(f.ty.clone()));
    out
}

/// Whether a `t` has a borrow for the whole program that the shim has
/// nothing to lend for: no copy it makes lasts as long, but a string, which
/// it keeps one of for good.
fn lasting_borrow(cx: &Cx, t: &Ty) -> bool {
    let mut found = false;
    t.visit_once(|t: &Ty| {
        if let TyKind::Ref(Region::Static, inner, _) = t.kind() {
            let text = matches!(inner.kind(), TyKind::Adt(r) if cx.adt(r) == Adt::Str);
            found |= !text && cx.static_ref(t).is_none();
        }
    });
    found
}

/// Whether a field of type `t` crosses by value when the types in `set` do.
fn plain_field(cx: &Cx, t: &Ty, set: &BTreeSet<TypeDeclId>) -> bool {
    match t.kind() {
        TyKind::Scalar(_) => true,
        TyKind::Ref(Region::Static, ..) if cx.static_ref(t).is_some() => true,
        TyKind::Ref(Region::Static, ..) => !lasting_borrow(cx, t),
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
                    r.generics.types.is_empty() && set.contains(&r.id) && !cx.holds_arguments(r.id)
                }
                _ if let Some((key, value)) = cx.std_entries(r) => {
                    plain_field(cx, key, set) && value.is_none_or(|v| plain_field(cx, v, set))
                }
                _ => {
                    cx.os_text(r).is_some()
                        || cx.cow_text(r).is_some()
                        || cx.time(r).is_some()
                        || cx.is_std_data(r)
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

/// Why each handle does not cross by value, and each type that a field
/// in the way is of.
fn not_by_value(cx: &Cx, b: &Boundary) -> Vec<String> {
    let Some(stage) = &b.stage else {
        return vec![];
    };
    let mut lines = vec![];
    let mut seen: BTreeSet<TypeDeclId> = BTreeSet::new();
    let named = |t: &TypeInst| (t.id, t.key().to_owned());
    let mut next: Vec<(TypeDeclId, String)> = b.bound_types.keys().rev().map(named).collect();
    while let Some((id, key)) = next.pop() {
        let Some(why) = stage.not_plain.get(&id) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let why = match why {
            NotPlain::Parameters => "it has type parameters".to_owned(),
            NotPlain::Bounds => "it has bounds".to_owned(),
            NotPlain::Drops => "it has a `Drop`".to_owned(),
            NotPlain::PointedTo => "a raw pointer is taken to one".to_owned(),
            NotPlain::Closed => "the bindings can't build one".to_owned(),
            NotPlain::Bound => match b.bound_types.get(&Inst::whole(id)) {
                Some(bs) => fmt_blockers(cx, bs),
                None => "a use of it is a handle".to_owned(),
            },
            NotPlain::Field(f) => {
                f.visit_once(|t: &TypeDeclId| next.push((*t, String::new())));
                format!("field of type {}", cx.ty_str(f))
            }
        };
        lines.push(format!("{} := {why}", inst_key(cx.item_key(id), &key)));
    }
    lines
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
        "handles: why each does not cross by value",
        not_by_value(cx, b),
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
            .filter(|(id, _)| {
                !b.unbindable.contains_key(id) && !b.is_bound(**id) && !b.is_unused(**id)
            })
            .map(|(id, bs)| {
                let by_value = (&b.plain, &b.by_value);
                let why = crossable(cx, &Inst::whole(*id), &b.bound_types, by_value);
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
            .applied
            .iter()
            .map(|id| format!("{} := {}", cx.item_key(*id), b.overrides.holes[id].what))
            .collect(),
    );
    section(
        "not ported, or not callable from the shim",
        b.overrides
            .unported
            .iter()
            .map(|(id, why)| format!("{} := {why}", cx.item_key(*id)))
            .chain(
                b.opaque
                    .iter()
                    .map(|(f, why)| format!("{} := {why}", inst_key(cx.item_key(f.id), f.key()))),
            )
            .collect(),
    );
    if let Some(main) = crate::emit::binary_main(cx) {
        let r = reach_from(b, vec![main]);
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
