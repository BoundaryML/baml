//! Drops. MIR says where each value is dropped, once Rust's drop flags are
//! in it, and BAML has nothing to run there by itself: a value whose type
//! has a `Drop` of the crate's, or that holds a lock or the end of a
//! channel, gets what Rust's drop glue does written out.

use crate::boundary::Access;
use crate::cx::{Adt, Cx, Foreign, foreign_ty};
use crate::inst;
use crate::ir::{self, Arm, Block, Expr, Lit, Local, LocalId, Origin, Pattern, Stmt};
use crate::lower::Lower;
use crate::results::FnIr;
use crate::std_table::rstd;
use baml_codegen::Ty as B;
use charon_lib::ast::llbc_ast::{self as llbc, StatementKind};
use charon_lib::ast::{
    BodyVisitable, CastKind, ClosureKind, DropKind, DynPredicate, FieldId, FunDecl, FunDeclId,
    GenericParams, Operand, Place, Rvalue, ScalarTy, TraitImplId, Ty, TyKind, TypeDeclId,
    TypeDeclKind, TypeDeclRef, TypeSource, TypeVarId, UnOp, VariantId,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The drop function of each struct and enum of no type parameter, as rustc
/// has `drop_in_place::<T>`: written once rather than at each drop, so that
/// glue stays as large as the type, and able to drop a type that holds
/// itself.
#[derive(Default)]
pub(crate) struct DropFns {
    /// The full name of the function of each type, or none when what it
    /// would do has a hole.
    glue: HashMap<Ty, Option<String>>,
    /// The types by the full names of their functions.
    by_name: HashMap<String, Ty>,
    /// The declarations of the types whose functions are being written,
    /// one inside another.
    open: Vec<TypeDeclId>,
    /// The types written since the outermost of those began.
    since: Vec<Ty>,
    pub fns: Vec<FnIr>,
}

impl DropFns {
    /// Gives a hole to each function that calls one with a hole. Inside a
    /// cycle of types a call is written before the callee is known to have
    /// none.
    fn settle(&mut self) {
        loop {
            let holed: BTreeSet<&String> = (self.since.iter())
                .filter(|t| self.glue[*t].is_none())
                .flat_map(|t| self.by_name.iter().filter(move |(_, of)| *of == t))
                .map(|(name, _)| name)
                .collect();
            let calls_holed = |f: &FnIr| {
                let mut found = false;
                ir::block_visit(&f.body, &mut |e| {
                    found |= matches!(e, Expr::Call(p, _) if p.len() == 1 && holed.contains(&p[0]));
                });
                found
            };
            let newly: Vec<String> = self
                .fns
                .iter()
                .filter(|f| calls_holed(f))
                .map(|f| f.name.clone())
                .collect();
            if newly.is_empty() {
                break;
            }
            self.fns.retain(|f| !newly.contains(&f.name));
            for name in newly {
                self.glue.insert(self.by_name[&name].clone(), None);
            }
        }
        self.since.clear();
    }
}

/// Writes the drop function of `t`, a struct or enum `r`.
fn write_drop_fn(cx: &Cx, t: &Ty, r: &TypeDeclRef) -> Option<String> {
    let ns = cx.ns_of(r.id);
    let stem = format!("drop__{}", inst::mangle(&cx.ty_str(t)));
    let (decl, name) = {
        let mut fns = cx.drop_fns.borrow_mut();
        let (mut decl, mut n) = (stem.clone(), 1);
        while fns.by_name.contains_key(&Cx::qualify(&ns, &decl)) {
            n += 1;
            decl = format!("{stem}_{n}");
        }
        let name = Cx::qualify(&ns, &decl);
        fns.glue.insert(t.clone(), Some(name.clone()));
        fns.by_name.insert(name.clone(), t.clone());
        fns.open.push(r.id);
        (decl, name)
    };
    let g = GenericParams::empty();
    let locals = vec![
        Local::new(None, B::Void, Origin::Return),
        Local::new(Some("value".into()), cx.ty(t, &g), Origin::Param),
    ];
    let mut l = Lower::bare(cx, &g, locals, vec![Ty::mk_unit(), t.clone()], true);
    // A hole here is the caller's, which drops what has none.
    let (current, holes) = (cx.current.replace(decl.clone()), cx.holes.take());
    let body = l.adt_glue(&Expr::Local(1), r, &[r.id]);
    cx.current.replace(current);
    cx.holes.replace(holes);
    let mut fns = cx.drop_fns.borrow_mut();
    fns.open.pop();
    fns.since.push(t.clone());
    match body.filter(|b| !has_hole(b)) {
        Some(mut body) => {
            crate::passes::restructure(&mut l.locals, &mut body);
            fns.fns.push(FnIr {
                id: None,
                name,
                decl,
                ns,
                locals: l.locals,
                body,
                params: vec![1],
                result: B::Void,
                generics: vec![],
                is_test: false,
                should_panic: false,
                fixed_sig: false,
            });
        }
        None => {
            fns.glue.insert(t.clone(), None);
        }
    }
    if fns.open.is_empty() {
        fns.settle();
    }
    fns.glue[t].clone()
}

fn has_hole(b: &Block) -> bool {
    let mut found = false;
    ir::block_visit(b, &mut |e| found |= matches!(e, Expr::Hole(..)));
    found
}

/// `Drop` impls of the crate's types.
pub(crate) type DropImpls = BTreeMap<TypeDeclId, TraitImplId>;

/// Whether a value of the std type `key` does something when dropped: its
/// class has a method `close`.
fn closes(key: &str) -> bool {
    matches!(
        foreign_ty(key),
        Some(
            Foreign::Thread("Guard" | "Sender" | "Receiver")
                | Foreign::Process("Command" | "Child" | "Stdio" | "ReadPipe" | "WritePipe")
        )
    )
}

/// Whether `key` is `io::BufWriter`, which writes out what it holds when
/// dropped.
fn is_writer(key: &str) -> bool {
    key.ends_with("::bufwriter::BufWriter")
}

/// For each trait object type, by name, the types boxes of it are made from.
pub(crate) type Coercions = BTreeMap<String, Vec<Ty>>;

/// The types [`Cx::drops_in`] has looked into.
#[derive(Default)]
struct Seen {
    /// Whether an open file counts. One that is not closed here is when it
    /// is garbage collected.
    files: bool,
    /// Whether what is looked at has more than one owner, so that no drop
    /// of an owner is known to drop it.
    shared: bool,
    types: BTreeSet<TypeDeclId>,
    objects: BTreeSet<String>,
}

/// Whether the std function `key` drops items of the collection it is
/// called on.
pub(crate) fn drops_items(key: &str) -> bool {
    let method = key.rsplit("::").next().unwrap_or(key);
    matches!(
        method,
        "clear"
            | "truncate"
            | "resize"
            | "retain"
            | "retain_mut"
            | "dedup"
            | "dedup_by"
            | "dedup_by_key"
            | "splice"
    )
}

/// Whether the std function `key` runs or keeps a closure it is given, and
/// its mapping sees to what the closure owns.
pub(crate) fn takes_closure(key: &str) -> bool {
    matches!(
        key,
        "std::thread::functions::spawn"
            | "std::thread::scoped::{std::thread::scoped::Scope<'scope, 'env>}::spawn"
            | "core::mem::drop"
    ) || key.starts_with("alloc::boxed::") && key.ends_with("::new")
}

impl Cx<'_> {
    /// The name of a trait object type, without lifetimes.
    fn object_name(&self, p: &DynPredicate) -> Option<String> {
        let clause = &p.binder.params.trait_clauses.iter().next()?.trait_;
        let of = &clause.skip_binder;
        let args = of.generics.types.iter().skip(1).map(|t| self.ty_str(t));
        let name = format!(
            "{}<{}>",
            self.item_key(of.id),
            args.collect::<Vec<_>>().join(", ")
        );
        let mut out = String::new();
        let mut lifetime = false;
        for c in name.chars() {
            lifetime = c == '\'' || lifetime && (c.is_alphanumeric() || c == '_');
            if !lifetime {
                out.push(c);
            }
        }
        Some(out)
    }

    fn coercions(&self) -> &Coercions {
        self.coercions.get_or_init(|| {
            let boxed = |t: &Ty| match t.kind() {
                TyKind::Adt(r) if self.adt(r) == Adt::Box => {
                    r.generics.types.iter().next().cloned()
                }
                _ => None,
            };
            let made = |d: &FunDecl| {
                let mut out = vec![];
                if !d.item_meta.is_local {
                    return out;
                }
                d.body.dyn_visit_in_body(|s: &StatementKind| {
                    if let StatementKind::Assign(dest, value) = s
                        && let Rvalue::UnaryOp(UnOp::Cast(CastKind::Unsize(..)), from) = &**value
                        && let (Some(to), Some(from)) = (boxed(&dest.ty), boxed(from.ty()))
                        && matches!(to.kind(), TyKind::DynTrait(_))
                    {
                        out.push((to, from));
                    }
                });
                out
            };
            self.facts.coercions.of(self.k, made, |fns| {
                let mut out = Coercions::new();
                for (to, from) in fns.flat_map(|(_, made)| made) {
                    if let TyKind::DynTrait(p) = to.kind()
                        && let Some(name) = self.object_name(p)
                    {
                        let made = out.entry(name).or_default();
                        if !made.contains(from) {
                            made.push(from.clone());
                        }
                    }
                }
                out
            })
        })
    }

    /// Whether `t` is a `Box<dyn Trait>` that is an `rstd.Owner`.
    pub(crate) fn owns(&self, t: &Ty) -> bool {
        matches!(t.kind(), TyKind::Adt(r) if self.adt(r) == Adt::Box
        && r.generics.types.iter().next().is_some_and(|t| {
            matches!(t.kind(), TyKind::DynTrait(p)
                if self.dyn_item(p, &GenericParams::empty()).is_none())
                && self.drops_by_hand(t)
        }))
    }

    /// Whether `t` is a closure that still has to drop what it owns after a
    /// call of it, as one that can be called again does.
    pub(crate) fn outlives_call(&self, t: &Ty) -> bool {
        let TyKind::Adt(r) = t.kind() else {
            return false;
        };
        self.k.type_decls.get(r.id).is_some_and(
            |d| matches!(&d.src, TypeSource::Closure { info } if info.kind != ClosureKind::FnOnce),
        ) && self.drops_by_hand(t)
    }

    /// The crate's `Drop` impls, also those that only free memory.
    pub(crate) fn written_drops(&self) -> &DropImpls {
        self.written_drops.get_or_init(|| {
            let imps = self.k.trait_impls.iter_enumerated().filter(|(_, imp)| {
                imp.item_meta.is_local
                    && self.item_key(imp.impl_trait.id) == "core::ops::drop::Drop"
            });
            let of = |(id, imp): (TraitImplId, &charon_lib::ast::TraitImpl)| match imp
                .impl_trait
                .generics
                .types
                .iter()
                .next()?
                .kind()
            {
                TyKind::Adt(r) => Some((r.id, id)),
                _ => None,
            };
            imps.filter_map(of).collect()
        })
    }

    /// The `Drop` impls that do something a program can see.
    fn drop_impls(&self) -> &DropImpls {
        self.drop_impls.get_or_init(|| {
            let all = self.written_drops().iter();
            let seen = all.filter(|(_, id)| !self.only_frees(**id));
            seen.map(|(t, id)| (*t, *id)).collect()
        })
    }

    /// The method `drop` of the type `id`.
    fn drop_method(&self, id: TypeDeclId) -> Option<FunDeclId> {
        let imp = self.k.trait_impls.get(*self.drop_impls().get(&id)?)?;
        Some(imp.methods.iter().next()?.skip_binder.id)
    }

    /// Whether dropping a `t` does something that is not a handle's own.
    pub(crate) fn drops_by_hand(&self, t: &Ty) -> bool {
        self.drops_in(
            t,
            &mut Seen::default(),
            &|r| self.rust_type_ref(r).is_some(),
            &mut |_| {},
        )
    }

    /// [`Cx::drops_by_hand`], or closes a file.
    pub(crate) fn drops(&self, t: &Ty) -> bool {
        let mut seen = Seen {
            files: true,
            ..Seen::default()
        };
        self.drops_in(
            t,
            &mut seen,
            &|r| self.rust_type_ref(r).is_some(),
            &mut |_| {},
        )
    }

    /// Whether dropping a `t` does something a program can see, whatever of
    /// it is a handle.
    pub(crate) fn drop_shows(&self, t: &Ty) -> bool {
        if let Some(shows) = self.drop_shows.borrow().get(t) {
            return *shows;
        }
        let mut seen = Seen {
            files: true,
            ..Seen::default()
        };
        let shows = self.drops_in(t, &mut seen, &|_| false, &mut |_| {});
        self.drop_shows.borrow_mut().insert(t.clone(), shows);
        shows
    }

    /// Whether `r` is a std type with a lifetime that owns none of what it
    /// gives access to, as `Ref` and `slice::Iter` are.
    fn only_borrows(&self, r: &TypeDeclRef) -> bool {
        let std = ["core::", "alloc::", "std::"];
        let key = self.item_key(r.id);
        !r.generics.regions.is_empty()
            && std.iter().any(|s| key.starts_with(s))
            && !key.ends_with("::Cow")
            && !key.ends_with("::Drain")
    }

    /// Reads every function for what [`Self::run_by_drop`] asks of them
    /// all, so that the contexts of other threads, which share it, do not
    /// each read them at once.
    pub(crate) fn read_for_drops(&self) {
        self.coercions();
    }

    /// The `Drop::drop`s of the crate that dropping a `t` runs, but for those
    /// of what `is_handle` holds: the handle drops it in Rust.
    pub(crate) fn run_by_drop(
        &self,
        t: &Ty,
        is_handle: &dyn Fn(&TypeDeclRef) -> bool,
    ) -> BTreeSet<FunDeclId> {
        let mut out = BTreeSet::new();
        self.drops_in(t, &mut Seen::default(), is_handle, &mut |id| {
            out.extend(self.drop_method(id));
        });
        out
    }

    /// [`Cx::drops_by_hand`], with `has_drop` called for each type inside
    /// that has a `Drop`.
    fn drops_in(
        &self,
        t: &Ty,
        seen: &mut Seen,
        is_handle: &dyn Fn(&TypeDeclRef) -> bool,
        has_drop: &mut dyn FnMut(TypeDeclId),
    ) -> bool {
        match t.kind() {
            TyKind::Array(t, ..) | TyKind::Slice(t, _) => {
                self.drops_in(t, seen, is_handle, has_drop)
            }
            TyKind::Adt(r) if is_handle(r) => {
                seen.files && crate::os::handle(self, r.id).is_some()
                    || !seen.shared && self.accessor(r, &Access::Drop).is_some()
            }
            TyKind::Adt(r) => {
                let mut drops = false;
                if self.drop_impls().contains_key(&r.id) {
                    has_drop(r.id);
                    drops = true;
                }
                if !self.only_borrows(r) {
                    let shared = seen.shared;
                    seen.shared |= self.adt(r) == Adt::Shared;
                    for t in &r.generics.types {
                        drops |= self.drops_in(t, seen, is_handle, has_drop);
                    }
                    seen.shared = shared;
                }
                match self.adt(r) {
                    Adt::Struct(_) | Adt::DataEnum(_) | Adt::Closure if seen.types.insert(r.id) => {
                        for t in self.field_tys(r.id) {
                            drops |= self.drops_in(t, seen, is_handle, has_drop);
                        }
                    }
                    // What dropping a type no translation has the contents
                    // of does, only its crate knows.
                    Adt::Foreign(key) => {
                        drops |= closes(&key) || is_writer(&key) || self.is_hidden(r.id);
                    }
                    _ => {}
                }
                drops
            }
            TyKind::DynTrait(p) => {
                let Some(name) = self.object_name(p) else {
                    return false;
                };
                let from = self.coercions().get(&name);
                let Some(from) = from.filter(|_| seen.objects.insert(name)) else {
                    return false;
                };
                let mut drops = false;
                for t in from {
                    drops |= self.drops_in(t, seen, is_handle, has_drop);
                }
                drops
            }
            _ => false,
        }
    }
}

/// A place some path through the function moves out of, and another drops.
pub(crate) struct Owned {
    place: Place,
    /// Whether it holds a value; `None` when only a part of the value
    /// can be moved out.
    pub flag: Option<LocalId>,
}

/// Whether `p` is `of`, or a part of it.
fn within(p: &Place, of: &Place) -> bool {
    p == of || p.as_projection().is_some_and(|(base, _)| within(base, of))
}

/// Finds, right after a `for` loop that only ends when its iterator does, the
/// drop of that iterator.
fn after_loops(body: &llbc::ExprBody, b: &llbc::Block, emptied: &mut BTreeSet<llbc::StatementId>) {
    for (i, s) in b.statements.iter().enumerate() {
        let StatementKind::Loop(inner) = &s.kind else {
            continue;
        };
        let mut exits = 0;
        count_exits(inner, 0, &mut exits);
        if exits != 1 {
            continue;
        }
        let mut advanced = BTreeSet::new();
        inner.dyn_visit_in_body(|p: &Place| advanced.extend(p.local_id()));
        for s in &b.statements[i + 1..] {
            if let StatementKind::Drop { place, .. } = &s.kind
                && let Some(l) = place.as_local()
                && advanced.contains(&l)
                && body.locals.locals[l].name.as_deref() == Some("iter")
            {
                emptied.insert(s.id);
            }
        }
    }
}

/// Whether nothing reaches what follows `s` in its block: it leaves the
/// block, or calls what never returns, as `process::exit` is. Charon keeps
/// what rustc has after such a call.
fn ends(s: &llbc::Statement) -> bool {
    match &s.kind {
        StatementKind::Call { dest, .. } => matches!(dest.ty.kind(), TyKind::Never),
        StatementKind::Return
        | StatementKind::Break(_)
        | StatementKind::Continue(_)
        | StatementKind::Panic { .. }
        | StatementKind::UndefinedBehavior
        | StatementKind::UnwindTerminate(..) => true,
        StatementKind::Switch { branches, .. } => {
            branches.iter().all(|b| b.statements.iter().any(ends))
        }
        StatementKind::Loop(inner) => !breaks_to(inner, 0),
        _ => false,
    }
}

/// Whether a `break` that can be reached leaves the loop `depth` levels
/// around `b`.
fn breaks_to(b: &llbc::Block, depth: usize) -> bool {
    for s in &b.statements {
        let found = match &s.kind {
            StatementKind::Break(n) => *n == depth,
            StatementKind::Loop(inner) => breaks_to(inner, depth + 1),
            StatementKind::Switch { branches, .. } => branches.iter().any(|b| breaks_to(b, depth)),
            _ => false,
        };
        if found || ends(s) {
            return found;
        }
    }
    false
}

/// Finds the drops that nothing reaches.
fn unreached(b: &llbc::Block, drops: &mut BTreeSet<llbc::StatementId>) {
    let Some(at) = b.statements.iter().position(ends) else {
        return;
    };
    for s in &b.statements[at + 1..] {
        s.dyn_visit_in_body(|s: &llbc::Statement| {
            if matches!(s.kind, StatementKind::Drop { .. }) {
                drops.insert(s.id);
            }
        });
    }
}

/// Counts the ways out of the loop `depth` levels around `b` that can be
/// taken.
fn count_exits(b: &llbc::Block, depth: usize, exits: &mut usize) {
    for s in &b.statements {
        match &s.kind {
            StatementKind::Break(n) | StatementKind::Continue(n) if *n > depth => *exits += 1,
            StatementKind::Break(n) if *n == depth => *exits += 1,
            StatementKind::Loop(inner) => count_exits(inner, depth + 1, exits),
            StatementKind::Switch { branches, .. } => {
                for b in branches {
                    count_exits(b, depth, exits);
                }
            }
            _ => {}
        }
        if ends(s) {
            break;
        }
    }
}

impl Lower<'_, '_> {
    /// Makes a flag for each place of `body` whose drop depends on the path
    /// taken there, as rustc does, whose own flags Charon removes.
    pub(crate) fn flag_owned(&mut self, body: &llbc::ExprBody, out: &mut Block) {
        body.body.dyn_visit_in_body(|b: &llbc::Block| {
            after_loops(body, b, &mut self.emptied);
            unreached(b, &mut self.emptied);
        });
        let mut places: Vec<Place> = vec![];
        body.body.dyn_visit_in_body(|s: &StatementKind| {
            if let StatementKind::Drop {
                place,
                kind: DropKind::Conditional,
                ..
            } = s
                && !places.contains(&**place)
                && self.cx.drops(&place.ty)
            {
                places.push((**place).clone());
            }
        });
        for place in places {
            let mut whole = true;
            body.body.dyn_visit_in_body(|o: &Operand| {
                if let Operand::Move(p) = o {
                    whole &= *p == place || !within(p, &place);
                }
            });
            let flag = whole.then(|| {
                let bool_ty = TyKind::Scalar(ScalarTy::Bool).into_ty();
                let flag = self.fresh(Some("owned".into()), bool_ty, Origin::Temp);
                let root = place
                    .local_id()
                    .is_some_and(|l| (1..=body.locals.arg_count).contains(&l.index()));
                out.push(Stmt::Set(flag, Expr::Lit(Lit::Bool(root))));
                flag
            });
            self.owned.push(Owned { place, flag });
        }
    }

    /// Keeps the flags of [`Lower::flag_owned`] after the statement `s`.
    pub(crate) fn moved(&self, s: &llbc::Statement, out: &mut Block) {
        for of in &self.owned {
            let Some(flag) = of.flag else {
                continue;
            };
            let mut now = None;
            s.kind.dyn_visit_in_body(|s: &StatementKind| {
                s.dyn_visit_in_body(|o: &Operand| {
                    if let Operand::Move(p) = o
                        && within(&of.place, p)
                    {
                        now = Some(false);
                    }
                });
                let dest = match s {
                    StatementKind::Assign(dest, _) => dest,
                    StatementKind::Call { dest, .. } => &**dest,
                    _ => return,
                };
                if within(&of.place, dest) {
                    now = Some(true);
                }
            });
            if let Some(now) = now {
                out.push(Stmt::Set(flag, Expr::Lit(Lit::Bool(now))));
            }
        }
    }

    pub(crate) fn drop_place(&mut self, p: &Place, kind: DropKind, out: &mut Block) {
        if !self.cx.drops(&p.ty) {
            return;
        }
        // What is left in a handle is dropped with it, in Rust.
        let is_handle = |r: &TypeDeclRef| self.cx.rust_type_ref(r).is_some();
        if crate::boundary::handle_path(self.cx, p, &is_handle).is_some() {
            return;
        }
        let dropped = self.place(p);
        let glue = self.dropped(&dropped, &p.ty);
        if kind == DropKind::Precise {
            out.extend(glue);
            return;
        }
        match self.owned.iter().find(|o| o.place == *p).map(|o| o.flag) {
            Some(Some(flag)) => out.push(Stmt::If(Expr::Local(flag), glue, vec![])),
            _ if !self.cx.drops_by_hand(&p.ty) => {}
            _ => {
                let hole = self.cx.hole("drop of what is left of a value");
                out.push(Stmt::Expr(hole));
            }
        }
    }

    /// What dropping the value `e` of type `t` does, or a hole for a value
    /// the glue is not written for.
    pub(crate) fn dropped(&mut self, e: &Expr, t: &Ty) -> Block {
        self.dropped_in(e, t, &[])
    }

    /// [`Lower::dropped`] for a part of a value of the types `outer`. One
    /// that holds its own type would take a function to drop.
    fn dropped_in(&mut self, e: &Expr, t: &Ty, outer: &[TypeDeclId]) -> Block {
        if !self.cx.drops(t) {
            return vec![];
        }
        self.glue(e, t, outer).unwrap_or_else(|| {
            if !self.cx.drops_by_hand(t) {
                return vec![];
            }
            let t = self.cx.ty_str(t);
            vec![Stmt::Expr(self.cx.hole(format!("drop of a {t}")))]
        })
    }

    fn glue(&mut self, e: &Expr, t: &Ty, outer: &[TypeDeclId]) -> Option<Block> {
        let within: Vec<TypeDeclId> = match t.kind() {
            TyKind::Adt(r) => outer.iter().copied().chain([r.id]).collect(),
            _ => outer.to_vec(),
        };
        let item = |r: &TypeDeclRef| r.generics.types.get(TypeVarId::new(0)).cloned();
        let each = |l: &mut Self, t: &Ty| {
            let x = l.fresh(None, t.clone(), Origin::Lambda);
            let body = l.dropped_in(&Expr::Local(x), t, &within);
            Some(vec![Stmt::For(x, e.clone(), body)])
        };
        match t.kind() {
            TyKind::Array(t, ..) | TyKind::Slice(t, _) => each(self, t),
            TyKind::Adt(r) if self.cx.rust_type_ref(r).is_some() => {
                let drop = self.cx.accessor(r, &Access::Drop)?;
                Some(vec![Stmt::Expr(Expr::Call(vec![drop], vec![e.clone()]))])
            }
            TyKind::Adt(r) if self.has_drop_fn(t, r) => {
                let (known, nested) = {
                    let fns = self.cx.drop_fns.borrow();
                    (fns.glue.get(t).cloned(), fns.open.contains(&r.id))
                };
                // A type that holds itself with other type arguments would
                // take a function for each of endlessly many types.
                let name = match known {
                    Some(name) => name,
                    None if nested => None,
                    None => write_drop_fn(self.cx, t, r),
                }?;
                Some(vec![Stmt::Expr(Expr::Call(vec![name], vec![e.clone()]))])
            }
            TyKind::Adt(r)
                if outer.contains(&r.id)
                    && self
                        .cx
                        .k
                        .type_decls
                        .get(r.id)
                        .is_some_and(|d| d.item_meta.is_local) =>
            {
                None
            }
            TyKind::Adt(r) if self.cx.owns(t) || crate::os::handle(self.cx, r.id).is_some() => {
                Some(vec![Stmt::Expr(e.clone().method("close", vec![]))])
            }
            TyKind::Adt(r) => match self.cx.adt(r) {
                Adt::Closure => self.close(e, r, &within),
                Adt::Box => Some(self.dropped_in(e, &item(r)?, &within)),
                Adt::Cell => Some(self.dropped_in(&e.clone().field("value"), &item(r)?, &within)),
                Adt::Vec => each(self, &item(r)?),
                Adt::Foreign(key) if key.ends_with("::Drain") => each(self, &item(r)?),
                Adt::Tuple => {
                    let held = r.generics.types.iter().enumerate();
                    Some(
                        held.flat_map(|(i, t)| {
                            self.dropped_in(&e.clone().field(i.to_string()), t, &within)
                        })
                        .collect(),
                    )
                }
                Adt::Option => {
                    let t = item(r)?;
                    let x = self.fresh(None, t.clone(), Origin::Lambda);
                    let (held, class) = if self.cx.needs_some(&t) {
                        let some = B::Apply("Some".into(), vec![self.ty(&t)]);
                        (Expr::Local(x).field("value"), some)
                    } else {
                        (Expr::Local(x), self.ty(&t))
                    };
                    let arm = |pat, body| Arm {
                        pat,
                        guard: None,
                        body,
                    };
                    let some = self.dropped_in(&held, &t, &within);
                    let arms = vec![
                        arm(Pattern::Lit(Lit::Null), vec![]),
                        arm(Pattern::Bind(x, Some(class)), some),
                    ];
                    Some(vec![Stmt::Match(e.clone(), arms)])
                }
                Adt::Result => {
                    let arm = |l: &mut Self, v: usize, name: &str| {
                        let t = r.generics.types.get(TypeVarId::new(v))?.clone();
                        Some(l.glue_arm(r, VariantId::new(v), &[(name.to_owned(), t)], &within))
                    };
                    let arms = vec![arm(self, 0, "value")?, arm(self, 1, "error")?];
                    Some(vec![Stmt::Match(e.clone(), arms)])
                }
                Adt::Struct(_) | Adt::DataEnum(_) => self.adt_glue(e, r, &within),
                Adt::Foreign(key) if closes(&key) => {
                    Some(vec![Stmt::Expr(e.clone().method("close", vec![]))])
                }
                Adt::Foreign(key)
                    if key.ends_with("::bufreader::BufReader")
                        || key.ends_with("::io::util::Take") =>
                {
                    Some(self.dropped_in(&e.clone().field("inner"), &item(r)?, &within))
                }
                Adt::Foreign(key) if is_writer(&key) => {
                    let w = item(r)?;
                    let w = match self.cx.io_class(&w) {
                        Some((class, _)) => B::Named(format!("root.rstd.{class}")),
                        None => self.ty(&w),
                    };
                    let written = rstd(self, "flush_buffer", vec![w], vec![e.clone()]);
                    let inner = self.dropped_in(&e.clone().field("inner"), &item(r)?, &within);
                    Some(std::iter::once(Stmt::Expr(written)).chain(inner).collect())
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether a value of `t`, a struct or enum `r`, is dropped by a call of
    /// its drop function.
    fn has_drop_fn(&self, t: &Ty, r: &TypeDeclRef) -> bool {
        matches!(self.cx.adt(r), Adt::Struct(_) | Adt::DataEnum(_))
            && !self.cx.owns(t)
            && crate::os::handle(self.cx, r.id).is_none()
            && crate::outline::is_closed(t)
    }

    /// What dropping `e`, a struct or enum `r`, does: its own `Drop`, then
    /// its fields'.
    fn adt_glue(&mut self, e: &Expr, r: &TypeDeclRef, within: &[TypeDeclId]) -> Option<Block> {
        let mut own = self.drop_call(e, r)?;
        let cx = self.cx;
        match &cx.k.type_decls.get(r.id)?.kind {
            TypeDeclKind::Struct(_) => {
                let fields = self.named_fields(r, None)?;
                let rest = fields
                    .into_iter()
                    .flat_map(|(name, t)| self.dropped_in(&e.clone().field(name), &t, within));
                own.extend(rest.collect::<Vec<_>>());
            }
            TypeDeclKind::Enum(variants) => {
                let ids: Vec<VariantId> = variants.indices().collect();
                let mut arms = vec![];
                for v in ids {
                    let fields = self.named_fields(r, Some(v))?;
                    arms.push(self.glue_arm(r, v, &fields, within));
                }
                own.push(Stmt::Match(e.clone(), arms));
            }
            _ => return None,
        }
        Some(own)
    }

    /// Drops what the closure `e` owns: one this function makes, or the one
    /// whose body this is, where `Lower::closure` replaces the fields.
    fn close(&mut self, e: &Expr, r: &TypeDeclRef, within: &[TypeDeclId]) -> Option<Block> {
        let made = self.captured_by.get(&r.id).cloned();
        let fields = self.cx.k.type_decls.get(r.id)?;
        let TypeDeclKind::Struct(fields) = &fields.kind else {
            return None;
        };
        let tys: Vec<Ty> = fields.iter().map(|f| f.ty.clone()).collect();
        let mut out = vec![];
        for (i, t) in tys.into_iter().enumerate() {
            let t = inst::try_instantiate(t, &r.generics)?;
            let capture = match &made {
                Some(captures) => captures.get(i)?.clone(),
                None if *e == Expr::Local(1) => e.clone().field(format!("_{i}")),
                None => return None,
            };
            out.extend(self.dropped_in(&capture, &t, within));
        }
        Some(out)
    }

    /// The box `e` of type `src` as the trait object box `to`.
    pub(crate) fn owner(&mut self, e: Expr, src: &Ty, to: &Ty) -> Expr {
        if self.cx.owns(src) {
            return e;
        }
        let boxed = |t: &Ty| match t.kind() {
            TyKind::Adt(r) => r.generics.types.iter().next().cloned(),
            _ => None,
        };
        let (Some(from), Some(object)) = (boxed(src), boxed(to)) else {
            return self.cx.hole("box of a trait object");
        };
        let params = [(); 2].map(|()| self.fresh(Some("x".into()), from.clone(), Origin::Lambda));
        let (object, from_ty) = (self.ty(&object), self.ty(&from));
        let cast = vec![Stmt::Tail(Expr::Local(params[0]))];
        let drop = self.dropped(&Expr::Local(params[1]), &from);
        let args = vec![
            e,
            Expr::Lambda(vec![params[0]], object.clone(), cast),
            Expr::Lambda(vec![params[1]], B::Void, drop),
        ];
        rstd(self, "owner", vec![object, from_ty], args)
    }

    /// The closure `f` of type `t`, dropping what it owns after the one call
    /// that is made of it.
    pub(crate) fn called_once(&mut self, f: Expr, t: &Ty) -> Expr {
        if !self.cx.outlives_call(t) {
            return f;
        }
        let call = Expr::Invoke(Box::new(f), vec![]);
        let drop = self.dropped(&Expr::null(), t);
        let output = match t.kind() {
            TyKind::Adt(r) => match &self.cx.k.type_decls[r.id].src {
                TypeSource::Closure { info } => info.signature.skip_binder.output.clone(),
                _ => return self.cx.hole("call of no closure"),
            },
            _ => return self.cx.hole("call of no closure"),
        };
        let result = self.cx.ret_ty(&output, self.g);
        if result == B::Void {
            let body = std::iter::once(Stmt::Expr(call)).chain(drop).collect();
            return Expr::Lambda(vec![], result, body);
        }
        let value = self.fresh(Some("value".into()), output, Origin::Lambda);
        let mut body = vec![Stmt::Let(value, None, call)];
        body.extend(drop);
        body.push(Stmt::Return(Some(Expr::Local(value))));
        Expr::Lambda(vec![], result, body)
    }

    /// The arm that drops the fields of the variant `v` of an `r`.
    fn glue_arm(
        &mut self,
        r: &TypeDeclRef,
        v: VariantId,
        fields: &[(String, Ty)],
        outer: &[TypeDeclId],
    ) -> Arm {
        let pat = self.variant_pattern(r, &self.cx.adt(r), v);
        let whole = TyKind::Adt(r.clone()).into_ty();
        let x: LocalId = self.fresh(None, whole, Origin::Lambda);
        let body: Block = fields
            .iter()
            .flat_map(|(name, t)| self.dropped_in(&Expr::Local(x).field(name.clone()), t, outer))
            .collect();
        let pat = match pat {
            Pattern::Type(t) if !body.is_empty() => Pattern::Bind(x, Some(t)),
            pat => pat,
        };
        Arm {
            pat,
            guard: None,
            body,
        }
    }

    /// The call of the `Drop::drop` of the type itself, if it has one.
    fn drop_call(&mut self, e: &Expr, r: &TypeDeclRef) -> Option<Block> {
        let Some(id) = self.cx.drop_method(r.id) else {
            return Some(vec![]);
        };
        // Its type arguments are those of the impl, not of the type.
        if !self.cx.k.fun_decls.get(id)?.generics.types.is_empty() {
            return None;
        }
        let name = match self.cx.rust_fn_ref(&inst::Inst::whole(id)) {
            Some(name) => name,
            None => self.cx.fn_ref(id),
        };
        Some(vec![Stmt::Expr(Expr::Call(vec![name], vec![e.clone()]))])
    }

    /// The names and types of the fields of an `r`, or of its variant `v`.
    pub(crate) fn named_fields(
        &self,
        r: &TypeDeclRef,
        v: Option<VariantId>,
    ) -> Option<Vec<(String, Ty)>> {
        let fields = match (&self.cx.k.type_decls.get(r.id)?.kind, v) {
            (TypeDeclKind::Struct(fields), None) => fields,
            (TypeDeclKind::Enum(variants), Some(v)) => &variants.get(v)?.fields,
            _ => return None,
        };
        fields
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let name = self.cx.field_name(r.id, v, FieldId::new(i));
                Some((name, inst::try_instantiate(f.ty.clone(), &r.generics)?))
            })
            .collect()
    }
}

/// Takes the arm of each `if` on `flag` whose outcome is known, and drops the
/// flag when none is left.
pub(crate) fn settle(b: &mut Block, flag: LocalId) {
    follow(b, flag, &mut None);
    let mut read = false;
    crate::ir::for_each_block(b, &mut |b| {
        for s in b.iter() {
            s.header_exprs(&mut |e| read |= e.mentions(flag));
        }
    });
    if !read {
        crate::ir::for_each_block(b, &mut |b| {
            b.retain(|s| !matches!(s, Stmt::Set(l, _) if *l == flag));
        });
    }
}

/// Whether control never goes past the end of `b`.
fn leaves(b: &Block) -> bool {
    match b.last() {
        Some(Stmt::Return(_) | Stmt::Break(_) | Stmt::Continue(_)) => true,
        Some(Stmt::If(_, yes, no)) => leaves(yes) && leaves(no),
        Some(Stmt::Match(_, arms)) => !arms.is_empty() && arms.iter().all(|a| leaves(&a.body)),
        _ => false,
    }
}

/// Follows `flag`, whose value is `now` if it is known, through `b`.
fn follow(b: &mut Block, flag: LocalId, now: &mut Option<bool>) {
    let mut i = 0;
    while i < b.len() {
        if let (Stmt::If(Expr::Local(l), yes, _), Some(known)) = (&mut b[i], *now)
            && *l == flag
        {
            let taken = if known { std::mem::take(yes) } else { vec![] };
            b.splice(i..=i, taken);
            continue;
        }
        match &mut b[i] {
            Stmt::Set(l, Expr::Lit(Lit::Bool(set))) if *l == flag => *now = Some(*set),
            Stmt::Loop(_) | Stmt::While(..) | Stmt::For(..) => {
                let mut sets = false;
                for inner in b[i].blocks_mut() {
                    crate::ir::for_each_block(inner, &mut |b| {
                        sets |= b.iter().any(|s| matches!(s, Stmt::Set(l, _) if *l == flag));
                    });
                }
                if sets {
                    *now = None;
                }
                for inner in b[i].blocks_mut() {
                    follow(inner, flag, &mut now.clone());
                }
            }
            s => {
                let before = *now;
                let mut after: Vec<Option<bool>> = vec![];
                for inner in s.blocks_mut() {
                    let mut now = before;
                    follow(inner, flag, &mut now);
                    if !leaves(inner) {
                        after.push(now);
                    }
                }
                *now = match after.split_first() {
                    Some((first, rest)) if rest.iter().all(|s| s == first) => *first,
                    Some(_) => None,
                    None => before,
                };
            }
        }
        i += 1;
    }
}
