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
use crate::outline::{Exit, Outline};
use crate::scans::Scans;
use crate::visit::VisitOnce;
use charon_lib::ast::llbc_ast::StatementKind;
use charon_lib::ast::{
    AggregateKind, Body, BodyVisitable, BorrowKind, CastKind, FieldId, FnPtr, FnPtrKind, FunDecl,
    FunDeclId, FunSig, FunSource, GenericArgs, GlobalDeclId, ItemId, Operand, Place, PlaceKind,
    ProjectionElem, RefKind, Region, Rvalue, ScalarTy, SpanData, SwitchScrutinee, TraitImpl,
    TraitImplId, TraitRef, TraitRefKind, TranslatedCrate, Ty, TyKind, TypeDeclId, TypeDeclKind,
    TypeDeclRef, TypeSource, TypeVarId, UnOp, UnsizingMetadata, VariantId,
};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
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

/// A local function's mention of another: the use it makes, when it names
/// one with concrete type arguments.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Use {
    caller: FunDeclId,
    inst: Option<FnInst>,
    /// The callees the caller passes it to, as a method of an impl, when
    /// that is its only mention: a callee kept in Rust calls it there.
    passed_to: Option<BTreeSet<FunDeclId>>,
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

/// `open` says which local types the bindings can build and take apart
/// (see [`plain_types`]); `outline` finds the statements of a function
/// that hold every call of it to the given callees.
pub(crate) fn compute(
    cx: &Cx,
    ov: &Overrides,
    open: &dyn Fn(TypeDeclId) -> bool,
    outline: FindOutlines,
    memo: &Scans<Scan>,
) -> Boundary {
    let k = cx.k;
    let local_fns: Vec<&FunDecl> = k
        .fun_decls
        .iter()
        .filter(|d| d.item_meta.is_local)
        .collect();
    let (mentions, dropped, copied) = uses(cx, &local_fns);
    let drops: BTreeSet<FunDeclId> = mentions
        .keys()
        .copied()
        .filter(|f| is_drop(cx, *f))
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
    // Binding a type blocks the functions that read its fields, which may
    // need more types bound, so this runs until no new type is needed.
    let traits = TraitImpls::new(cx);
    let statics = crate::statics::readers(cx, &local_fns);
    let reached = crate::emit::binary_main(cx).map(|main| {
        let mut callees: BTreeMap<FunDeclId, Vec<FunDeclId>> = BTreeMap::new();
        for (callee, us) in &mentions {
            for u in us {
                callees.entry(u.caller).or_default().push(*callee);
            }
        }
        for c in &copied {
            for f in &c.by {
                callees.entry(*f).or_default().push(c.clone);
            }
        }
        closure(main, |f| callees.get(&f).into_iter().flatten().copied())
    });
    let mut freed = BTreeSet::new();
    let mut bound_for = vec![];
    loop {
        let uses = with_clones(&mentions, &copied, &bound_types);
        let program = Program {
            uses: &uses,
            drops: &drops,
            ran_drops: ran_drops(cx, &dropped, &bound_types),
            statics: &statics,
            reached: reached.as_ref(),
        };
        // What crosses is the same until a type is bound.
        let mut tried: BTreeMap<(FunDeclId, BTreeSet<FunDeclId>), Result<Vec<Outline>, String>> =
            BTreeMap::new();
        let plain = plain_types(cx, &bound_types, open);
        let access = AccessCx {
            cx,
            bound_types: &bound_types,
            plain: &plain,
            open,
            traits: &traits,
        };
        let types = memo.types(bound_types.keys(), plain.iter());
        let scans: Vec<_> = local_fns
            .iter()
            .map(|d| {
                (
                    d.def_id,
                    memo.of(
                        cx,
                        d,
                        &types,
                        || fixed_blockers(cx, d),
                        |fixed| with_handles(cx, d, fixed, &access),
                    ),
                )
            })
            .collect();
        // Outlining a function ports it, which can leave its callers kept
        // only for calls to it, so this runs until no new outline is found.
        let mut outlines: BTreeMap<FunDeclId, Vec<Outline>> = BTreeMap::new();
        let mut not_outlined = BTreeMap::new();
        let climb = loop {
            let climb = climb(cx, ov, &scans, &program, &access, &outlines, &freed);
            if !climb.asked.is_empty() {
                break climb;
            }
            if !climb.freed.is_empty() {
                freed.extend(climb.freed);
                continue;
            }
            let mut found_now: BTreeMap<FunDeclId, Vec<Outline>> = BTreeMap::new();
            for (id, blockers) in &climb.unportable {
                if outlines.contains_key(id) {
                    continue;
                }
                let mut callees = BTreeSet::new();
                let outlines_could_hold = blockers.iter().all(|b| {
                    if let Blocker::Calls(f) = b {
                        callees.insert(*f);
                    }
                    matches!(b, Blocker::Calls(_) | Blocker::Holed | Blocker::Opaque(_))
                });
                let holes = match ov.holes.get(id) {
                    Some(h) => h.sites.clone(),
                    None => Some(vec![]),
                };
                let Some(mut sites) = holes.filter(|_| outlines_could_hold) else {
                    continue;
                };
                sites.extend(climb.opaque.get(id).into_iter().flatten());
                let found = tried
                    .entry((*id, callees.clone()))
                    .or_insert_with(|| {
                        outline(&k.fun_decls[*id], &callees, &sites, &|o| {
                            if let Some(why) = ov.outlines.get(&(*id, o.source.clone())) {
                                return Err(format!("its outline is rejected: {why}"));
                            }
                            outline_crosses(cx, o, &bound_types, &plain)
                        })
                    })
                    .clone();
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
            return Boundary {
                conventions: asked,
                ..Boundary::default()
            };
        }
        let mut needed: BTreeMap<TypeInst, Vec<Blocker>> = BTreeMap::new();
        for (f, c) in &climb.crosses {
            if let Crossable::NeedsTypes(ts) = c {
                for t in ts {
                    needed
                        .entry(t.clone())
                        .or_default()
                        .push(Blocker::Handle(f.id));
                }
            }
        }
        for (t, held) in holders(cx, &local_fns, &bound_types) {
            needed.entry(t).or_default().push(Blocker::Holds(held));
        }
        if needed.is_empty() {
            let mut b = finish(climb, &uses, bound_types);
            b.by_value = plain;
            outlines.retain(|id, _| !b.unportable.contains_key(id));
            b.outlines = outlines;
            b.not_outlined = not_outlined;
            b.bound_for = bound_for;
            b.overrides = ov.clone();
            return b;
        }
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
            bound_types.insert(t, bs);
        }
    }
}

/// The uses of generic types that hold a use of another that is bound, with
/// that other. The class of such a type has a field for any use of the other,
/// which can't hold the handle.
fn holders(
    cx: &Cx,
    local_fns: &[&FunDecl],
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
    let mut check = |r: &TypeDeclRef| {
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
    };
    for d in local_fns {
        d.visit_once(&mut check);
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

/// What is the same for every set of bound types.
struct Program<'a> {
    uses: &'a BTreeMap<FunDeclId, BTreeSet<Use>>,
    /// Those of them that are a `Drop::drop`.
    drops: &'a BTreeSet<FunDeclId>,
    /// See [`ran_drops`].
    ran_drops: BTreeSet<(FunDeclId, FunDeclId)>,
    /// The local functions that name each changing static.
    statics: &'a BTreeMap<GlobalDeclId, BTreeSet<FunDeclId>>,
    /// What the binary's `main` reaches.
    reached: Option<&'a BTreeSet<FunDeclId>>,
}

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

struct Climb {
    unportable: BTreeMap<FunDeclId, Vec<Blocker>>,
    /// Whether the uses of those that ported code may make can cross.
    crosses: BTreeMap<FnInst, Crossable>,
    /// The accessors each function's body needs.
    accesses: BTreeMap<FunDeclId, BTreeSet<(TypeInst, Access)>>,
    /// The statements that use a handle's fields in a way no accessor serves.
    opaque: BTreeMap<FunDeclId, Vec<SpanData>>,
    /// The functions of leaves that can't cross and that ported code calls.
    /// They are ported too, where nothing else keeps them in Rust.
    freed: BTreeSet<FunDeclId>,
    asked: BTreeSet<Convention>,
}

/// The unportable functions given `bound_types`: those with a blocker, then
/// the callers of each one through a use whose signature can't cross. `scans`
/// has what [`with_handles`] gives for each function.
fn climb(
    cx: &Cx,
    ov: &Overrides,
    scans: &[(FunDeclId, Rc<Scan>)],
    program: &Program,
    access: &AccessCx,
    outlines: &BTreeMap<FunDeclId, Vec<Outline>>,
    freed: &BTreeSet<FunDeclId>,
) -> Climb {
    let (uses, reached) = (program.uses, program.reached);
    let (bound_types, plain) = (access.bound_types, access.plain);
    let mut unportable: BTreeMap<FunDeclId, Vec<Blocker>> = BTreeMap::new();
    let mut accesses = BTreeMap::new();
    let mut opaque = BTreeMap::new();
    let mut portable_leaves = BTreeSet::new();
    let mut newly_freed = BTreeSet::new();
    for (id, scan) in scans {
        let (blockers, needs, sites) = &**scan;
        let outlined = outlines.contains_key(id);
        let mut blockers = blockers.clone();
        if outlined {
            blockers.retain(|b| !matches!(b, Blocker::Opaque(_)));
        }
        if !sites.is_empty() {
            opaque.insert(*id, sites.clone());
        }
        if !needs.is_empty() {
            accesses.insert(*id, needs.clone());
        }
        if ov.unported.contains_key(id) {
            blockers.push(Blocker::Unported);
        }
        if ov.holes.contains_key(id) && !outlined {
            blockers.push(Blocker::Holed);
        }
        if in_leaf(cx, ov, *id) && !freed.contains(id) {
            if blockers.is_empty() {
                portable_leaves.insert(*id);
            }
            blockers = vec![Blocker::Leaf];
        }
        if !blockers.is_empty() {
            unportable.insert(*id, blockers);
        }
    }
    for &f in uses.keys() {
        if foreign_initializer(cx, f) {
            unportable.insert(f, vec![Blocker::NoBody]);
        }
    }
    let in_rust: BTreeSet<FunDeclId> = unportable.keys().copied().collect();
    let mut work: Vec<FunDeclId> = unportable.keys().rev().copied().collect();
    let mut crosses: BTreeMap<FnInst, Crossable> = BTreeMap::new();
    // Types become handles for what `main` reaches, not for the rest, such
    // as tests.
    let matters = |f: FunDeclId| reached.is_none_or(|r| r.contains(&f));
    let mut asked = BTreeSet::new();
    let mut cross = |i: &FnInst, caller: FunDeclId| -> bool {
        let c = crosses
            .entry(i.clone())
            .or_insert_with(|| match ov.opaque.get(i) {
                Some(why) => Crossable::No(why.clone()),
                None => crossable(cx, i, bound_types, plain),
            });
        match c {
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
    // The calls that ported code leaves to run in Rust.
    let runs_in_rust = |u: &Use, id: FunDeclId| {
        let outlined = |os: &Vec<Outline>| os.iter().any(|o| o.callees.contains(&id));
        let by_handle = program.drops.contains(&id) && !program.ran_drops.contains(&(u.caller, id));
        by_handle
            || outlines.get(&u.caller).is_some_and(outlined)
            || u.passed_to
                .as_ref()
                .is_some_and(|to| to.is_subset(&in_rust))
    };
    while let Some(id) = work.pop().or_else(|| {
        share_statics(cx, program, outlines, &mut unportable, &mut work);
        work.pop()
    }) {
        if !is_generic(cx, id) {
            cross(&Inst::whole(id), id);
        }
        for u in uses.get(&id).into_iter().flatten() {
            if runs_in_rust(u, id) {
                continue;
            }
            if u.inst.as_ref().is_some_and(|i| cross(i, u.caller)) {
                continue;
            }
            if let Some(a) = access.fmt_access(id, u.inst.as_ref()) {
                accesses.entry(u.caller).or_default().insert(a);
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
            if !blockers.contains(&Blocker::Calls(id)) {
                blockers.push(Blocker::Calls(id));
            }
        }
    }
    // Nothing needs a binding of what only Rust calls.
    let mut called: BTreeSet<&FnInst> = BTreeSet::new();
    for id in unportable.keys() {
        for u in uses.get(id).into_iter().flatten() {
            if !unportable.contains_key(&u.caller) && !runs_in_rust(u, *id) {
                called.extend(&u.inst);
            }
        }
    }
    let entry = |i: &FnInst, c: &Crossable| {
        !uses.contains_key(&i.id) && (reached.is_none() || *c == Crossable::Yes)
    };
    crosses.retain(|i, c| {
        called.contains(i) || entry(i, c) || matches!(c, Crossable::No(_) | Crossable::Asks(..))
    });
    Climb {
        unportable,
        crosses,
        accesses,
        opaque,
        freed: newly_freed,
        asked,
    }
}

/// Moves every function that names a changing static to Rust, and into `work`,
/// once Rust reaches that static.
fn share_statics(
    cx: &Cx,
    program: &Program,
    outlines: &BTreeMap<FunDeclId, Vec<Outline>>,
    unportable: &mut BTreeMap<FunDeclId, Vec<Blocker>>,
    work: &mut Vec<FunDeclId>,
) {
    let (uses, statics) = (program.uses, program.statics);
    if statics.is_empty() {
        return;
    }
    let mut callees: BTreeMap<FunDeclId, Vec<FunDeclId>> = BTreeMap::new();
    let mut reached: BTreeSet<FunDeclId> = unportable.keys().copied().collect();
    for (callee, us) in uses {
        for u in us {
            callees.entry(u.caller).or_default().push(*callee);
            let called_in_rust = |to: &BTreeSet<FunDeclId>| {
                !to.is_empty() && to.iter().all(|f| unportable.contains_key(f))
            };
            if u.passed_to.as_ref().is_some_and(called_in_rust) {
                reached.insert(*callee);
            }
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
        for g in callees.get(&f).into_iter().flatten() {
            if reached.insert(*g) {
                next.push(*g);
            }
        }
    }
    for (g, readers) in statics {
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

fn finish(
    climb: Climb,
    uses: &BTreeMap<FunDeclId, BTreeSet<Use>>,
    bound_types: BTreeMap<TypeInst, Vec<Blocker>>,
) -> Boundary {
    let mut out = Boundary {
        bound_types,
        ..Boundary::default()
    };
    for (f, needs) in &climb.accesses {
        if !climb.unportable.contains_key(f) {
            out.accessors.extend(needs.iter().cloned());
        }
    }
    for (id, mut blockers) in climb.unportable {
        blockers.sort();
        out.unportable.insert(id, blockers);
    }
    for (i, c) in climb.crosses {
        match c {
            Crossable::No(why) | Crossable::Asks(_, why) => {
                if !uses.contains_key(&i.id) {
                    out.unbindable.insert(i.id, why.clone());
                }
                out.uncrossable.insert(i, why);
            }
            Crossable::Yes | Crossable::NeedsTypes(_) => {
                let blockers = out.unportable[&i.id].clone();
                out.bound_fns.insert(i, blockers);
            }
        }
    }
    for (callee, us) in uses {
        for u in us {
            out.callees.entry(u.caller).or_default().insert(*callee);
            if let Some(to) = &u.passed_to {
                out.passed.insert((u.caller, *callee), to.clone());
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

/// For each local function, the local functions that mention it: by calling
/// it, through a closure or trait impl it builds, or through a global it
/// reads. A call names the use it makes; any other mention of a generic
/// function could be any use.
fn uses(cx: &Cx, fns: &[&FunDecl]) -> (BTreeMap<FunDeclId, BTreeSet<Use>>, Dropped, Vec<Copied>) {
    let k = cx.k;
    let global_fns = |g: GlobalDeclId| -> Vec<FunDeclId> {
        let mut out = vec![];
        if let Some(g) = k.global_decls.get(g) {
            g.visit_once(|f: &FunDeclId| out.push(*f));
        }
        out
    };
    let mut dispatch = crate::dispatch::Dispatch::new(cx);
    let mut out: BTreeMap<FunDeclId, BTreeSet<Use>> = BTreeMap::new();
    let mut dropped_by = Dropped::new();
    let mut run_by_drop: HashMap<Ty, BTreeSet<FunDeclId>> = HashMap::new();
    let mut copied_by: BTreeMap<TypeDeclId, BTreeSet<FunDeclId>> = BTreeMap::new();
    for d in fns {
        let mut calls: BTreeMap<FunDeclId, BTreeSet<Option<FnInst>>> = BTreeMap::new();
        d.body.visit_once(|f: &FnPtr| {
            let implied = crate::specialize::called_for(cx, f);
            let implied = implied.into_iter().map(|m| cx.to_copy(m));
            let conversions = [
                Some(f.clone()),
                cx.residual_conversion(f),
                cx.conversion_in_into(f),
                cx.collector(f),
            ];
            for f in conversions.into_iter().flatten().chain(implied) {
                if let Some((id, _)) = inst::callee(cx, &f) {
                    calls.entry(id).or_default().insert(inst::fn_call(cx, &f));
                }
            }
        });
        let mut refs = BTreeSet::new();
        d.body.visit_once(|f: &FunDeclId| {
            refs.insert(*f);
        });
        d.visit_once(|t: &TypeDeclId| {
            if let Some(TypeSource::Closure { info }) = k.type_decls.get(*t).map(|t| &t.src) {
                refs.insert(info.closure_body.id);
            }
        });
        d.body.dyn_visit_in_body(|o: &Operand| {
            if let Operand::Copy(p, ..) = o {
                p.ty.visit_once(|t: &TypeDeclId| {
                    copied_by.entry(*t).or_default().insert(d.def_id);
                });
            }
        });
        // An impl passed to a generic function may have any of its methods
        // called. Arguments are told apart by address: the visitors hand out
        // the body's own nodes.
        let mut args_of: BTreeMap<usize, Option<FunDeclId>> = BTreeMap::new();
        d.body.visit_once(|f: &FnPtr| {
            let id = inst::callee(cx, f).map(|(id, _)| id);
            f.visit_once(|g: &GenericArgs| {
                args_of.insert(std::ptr::from_ref(g) as usize, id);
            });
        });
        let mut passed: BTreeMap<FunDeclId, BTreeSet<FunDeclId>> = BTreeMap::new();
        d.body.visit_once(|g: &GenericArgs| {
            // An impl that only a type names has nothing called.
            let Some(to) = args_of.get(&(std::ptr::from_ref(g) as usize)) else {
                return;
            };
            for tref in &g.trait_refs {
                let mut impls = BTreeSet::new();
                with_supertraits(k, &tref.0.skip_binder, &mut impls);
                for imp in impls.into_iter().map(|id| &k.trait_impls[id]) {
                    for (i, m) in imp.methods.iter_enumerated() {
                        let m = copy_of(cx, &tref.0.skip_binder, imp, m.skip_binder.id);
                        match to {
                            Some(to) => {
                                if dispatch.can_call(*to, imp.impl_trait.id, i) {
                                    passed.entry(m).or_default().insert(*to);
                                }
                            }
                            None => {
                                refs.insert(m);
                            }
                        }
                    }
                }
            }
        });
        d.body
            .visit_once(|g: &GlobalDeclId| refs.extend(global_fns(*g)));
        // Any method of an impl may be called on a trait object made with it.
        d.body.visit_once(|m: &UnsizingMetadata| {
            if let UnsizingMetadata::VTable(proof, _) = m {
                impl_methods(k, &proof.0.skip_binder, &mut refs);
            }
        });
        passed.retain(|m, _| !refs.contains(m) && !calls.contains_key(m));
        refs.extend(passed.keys());
        for r in refs {
            if !calls.contains_key(&r) {
                let whole = k.fun_decls.get(r).is_some() && !is_generic(cx, r);
                calls
                    .entry(r)
                    .or_default()
                    .insert(whole.then(|| Inst::whole(r)));
            }
        }
        let mut dropped: HashSet<Ty> = HashSet::new();
        d.body.dyn_visit_in_body(|s: &StatementKind| match s {
            StatementKind::Drop { place, .. } => {
                dropped.insert(place.ty.clone());
            }
            StatementKind::Call { call, .. } => {
                if let charon_lib::ast::FnOperand::Regular(f) = &call.func
                    && cx.callee_key(f) == "core::mem::drop"
                {
                    dropped.extend(f.generics.types.iter().cloned());
                }
            }
            _ => {}
        });
        let types = dropped;
        let mut dropped: BTreeSet<FunDeclId> = BTreeSet::new();
        for t in &types {
            let run = || cx.run_by_drop(t, &|_| false);
            dropped.extend(run_by_drop.entry(t.clone()).or_insert_with(run).iter());
        }
        for t in types {
            dropped_by.entry(t).or_default().push(d.def_id);
        }
        for r in &dropped {
            calls.entry(*r).or_default().insert(Some(Inst::whole(*r)));
        }
        // A call of one that returns its caller is a literal in BAML.
        calls.retain(|f, _| !crate::location::returns_caller(cx, *f));
        for (r, insts) in calls {
            let local = k.fun_decls.get(r).is_some_and(|f| f.item_meta.is_local)
                || foreign_initializer(cx, r);
            if r != d.def_id && local && (!is_drop(cx, r) || dropped.contains(&r)) {
                out.entry(r)
                    .or_default()
                    .extend(insts.into_iter().map(|inst| Use {
                        caller: d.def_id,
                        inst,
                        passed_to: passed.get(&r).cloned(),
                    }));
            }
        }
    }
    let copies = copied_by.into_iter().filter_map(|(id, by)| {
        let mut holds = BTreeSet::from([id]);
        let mut work = vec![id];
        while let Some(t) = work.pop() {
            for t in cx.field_tys(t) {
                t.visit_once(|t: &TypeDeclId| {
                    if holds.insert(*t) {
                        work.push(*t);
                    }
                });
            }
        }
        let clone = cx.clone_method(id)?;
        Some(Copied { holds, clone, by })
    });
    (out, dropped_by, copies.collect())
}

/// A type with a `clone` of the crate's own, which Rust code copies.
struct Copied {
    /// The type, and those of what it holds.
    holds: BTreeSet<TypeDeclId>,
    clone: FunDeclId,
    /// The functions that copy one.
    by: BTreeSet<FunDeclId>,
}

/// `uses` with the calls of `clone` that the port makes where Rust copies a
/// value that is a handle or holds one (see `copies`).
fn with_clones(
    uses: &BTreeMap<FunDeclId, BTreeSet<Use>>,
    copied: &[Copied],
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
) -> BTreeMap<FunDeclId, BTreeSet<Use>> {
    let mut uses = uses.clone();
    let bound: BTreeSet<TypeDeclId> = bound_types.keys().map(|t| t.id).collect();
    for c in copied.iter().filter(|c| !c.holds.is_disjoint(&bound)) {
        let callers = c.by.iter().filter(|f| **f != c.clone);
        uses.entry(c.clone)
            .or_default()
            .extend(callers.map(|caller| Use {
                caller: *caller,
                inst: Some(Inst::whole(c.clone)),
                passed_to: None,
            }));
    }
    uses
}

/// The types that code drops, and the functions that drop each.
type Dropped = HashMap<Ty, Vec<FunDeclId>>;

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

/// The copy made of the method `m` of `imp` for the types `proof` uses it at,
/// or `m`.
fn copy_of(cx: &Cx, proof: &TraitRef, imp: &TraitImpl, m: FunDeclId) -> FunDeclId {
    match &proof.kind {
        TraitRefKind::TraitImpl(r) if r.id == imp.def_id => {
            let f = cx.to_copy(FnPtr::new(FnPtrKind::Fun(m), *r.generics.clone()));
            inst::callee(cx, &f).map_or(m, |(id, _)| id)
        }
        _ => m,
    }
}

/// The impl `proof` names and the impls of its supertraits.
fn with_supertraits(k: &TranslatedCrate, proof: &TraitRef, out: &mut BTreeSet<TraitImplId>) {
    if let TraitRefKind::TraitImpl(r) = &proof.kind
        && let Some(imp) = k.trait_impls.get(r.id)
        && out.insert(r.id)
    {
        for parent in &imp.implied_trait_refs {
            with_supertraits(k, &parent.0.skip_binder, out);
        }
    }
}

/// The methods of the impl `proof` names and of the impls of its supertraits.
fn impl_methods(k: &TranslatedCrate, proof: &TraitRef, out: &mut BTreeSet<FunDeclId>) {
    let mut impls = BTreeSet::new();
    with_supertraits(k, proof, &mut impls);
    for imp in impls.into_iter().map(|id| &k.trait_impls[id]) {
        if imp.item_meta.is_local {
            out.extend(imp.methods.iter().map(|m| m.skip_binder.id));
        }
    }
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
/// does, for a copy is somewhere else.
pub(crate) fn plain_types(
    cx: &Cx,
    bound_types: &BTreeMap<TypeInst, Vec<Blocker>>,
    open: &dyn Fn(TypeDeclId) -> bool,
) -> BTreeSet<TypeDeclId> {
    let k = cx.k;
    let bound: BTreeSet<TypeDeclId> = bound_types.keys().map(|t| t.id).collect();
    let mut pointed_to = cx.pointed_to.borrow_mut();
    let pointed_to = pointed_to.get_or_insert_with(|| pointed_to_types(k));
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

/// The types functions have raw pointers to.
fn pointed_to_types(k: &TranslatedCrate) -> BTreeSet<TypeDeclId> {
    let mut out = BTreeSet::new();
    for d in &k.fun_decls {
        d.visit_once(|t: &Ty| {
            if let TyKind::RawPtr(inner, _) = t.kind()
                && let TyKind::Adt(r) = inner.kind()
            {
                out.insert(r.id);
            }
        });
    }
    out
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
    section(
        "kept in Rust behind a bound function",
        b.unportable
            .iter()
            .filter(|(id, _)| !b.unbindable.contains_key(id) && !b.is_bound(**id))
            .map(|(id, bs)| {
                let why = crossable(cx, &Inst::whole(*id), &b.bound_types, &b.by_value);
                let uses: Vec<String> = b
                    .uncrossable
                    .iter()
                    .filter(|(i, _)| i.id == *id && !i.is_whole())
                    .map(|(i, why)| format!("<{}>: {why}", i.key()))
                    .collect();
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
fn is_drop(cx: &Cx, id: FunDeclId) -> bool {
    let FunSource::TraitImpl { trait_ref, .. } = &cx.k.fun_decls[id].src else {
        return false;
    };
    matches!(
        cx.item_key(trait_ref.id).as_str(),
        "core::marker::Destruct" | "core::ops::drop::Drop"
    )
}
