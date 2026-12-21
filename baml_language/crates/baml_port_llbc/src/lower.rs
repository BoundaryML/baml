//! LLBC bodies to IR.
//!
//! Control flow is already structured in LLBC; this maps statements one to
//! one and leaves readability to `passes`. References become the place they
//! point to, storage and unwind statements disappear, and std calls go
//! through `std_table`.

use crate::boundary::{self, Access};
use crate::copies;
use crate::cx::{Adt, Apart, Cx, Support};
use crate::ir::{self, Arm, Block, Expr, Lit, Local, LocalId, Op, Origin, Pattern, Stmt};
use crate::iter::Source;
use crate::outline::{Exit, Outline};
use crate::std_table::{self, Mapped};
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::llbc_ast as llbc;
use charon_lib::ast::{
    AggregateKind, BinOp, Body, BodyVisitable, BranchId, Call, CastKind, ConstantExpr,
    ConstantExprKind, FieldId, FnOperand, GenericParams, GlobalDeclId, GlobalPlace,
    GlobalPlaceKind, GlobalProvenance, IndexVec, IntegerTy, IntegerValue, Operand, Place,
    PlaceKind, ProjectionElem, Rvalue, ScalarTy, SwitchData, SwitchScrutinee, Ty, TyKind,
    TypeDeclRef, TypeSource, TypeVarId, UnOp, VariantId,
};
use charon_lib::ast::{
    DeBruijnVar, FnPtr, FnPtrKind, FunDeclId, FunSig, FunSource, GenericArgs, GlobalKind, RefKind,
    TraitImplId, TypeDbVar, TypeDeclId, TypeDeclKind, UnsizingMetadata,
};
use charon_lib::pretty::print::Pretty;
use std::collections::{BTreeMap, BTreeSet};

/// The longest table written out where it is read.
const INLINED_ITEMS: usize = 16;

pub(crate) struct Lower<'a, 'b> {
    pub cx: &'b Cx<'a>,
    /// The function it is the body of, unless that is a closure or a constant.
    pub of: Option<FunDeclId>,
    pub g: &'b GenericParams,
    pub locals: Vec<Local>,
    /// Rust type of each local, parallel to `locals`.
    pub rty: Vec<Ty>,
    /// Single-assignment temporaries holding a reference, replaced by the place.
    pub(crate) aliases: BTreeMap<LocalId, Expr>,
    /// Those of them that refer to a local which has an alias itself, so they
    /// stand for the place two references away.
    reborrowed: BTreeSet<LocalId>,
    /// The places of options that the code has an `Option<&mut T>` of.
    pub(crate) lent: Vec<Expr>,
    /// The locals with one definition.
    single_def: BTreeSet<LocalId>,
    /// The locals that are read or borrowed at one place, outside loops.
    pub used_once: BTreeSet<LocalId>,
    /// Active match binders: (scrutinee, variant, binder).
    pub binders: Vec<(Expr, VariantId, LocalId)>,
    pub ret_unit: bool,
    /// The locals with more than one definition.
    pub reassigned: BTreeSet<LocalId>,
    /// The parameters whose new values the function returns.
    pub in_out: Vec<LocalId>,
    /// The parameters of a closure, which Rust gives it as a tuple, its
    /// second argument.
    unpacked: Vec<LocalId>,
    /// Places read through a `&mut` that something other than a local
    /// holds, each with the type it refers to.
    pub held: Vec<(Expr, Ty)>,
    /// The tuples whose fields the body names, with their lengths.
    pub tuples: Vec<(Expr, usize)>,
    /// What each temporary that is a copy of a place was copied from.
    copies: BTreeMap<LocalId, Expr>,
    /// The fields of each temporary tuple that holds the arguments of a call
    /// of a function value, where one is a `&mut` BAML copies.
    given: BTreeMap<LocalId, Vec<Expr>>,
    /// The locals next to another: whether the `Cow` in it is `Owned`, or
    /// the list it is a part of and where it starts.
    pub companions: BTreeMap<LocalId, Vec<LocalId>>,
    /// Whether the function returns those of its result.
    pub returns_companions: bool,
    /// The references chosen between locals.
    pub chosen: BTreeMap<(LocalId, Option<usize>), crate::chosen::Choice>,
    /// The sides of a `split_at_mut` that are no parts and need not be.
    pub shared_sides: BTreeSet<LocalId>,
    /// What `split_at_mut` gave: the list both sides are of and where the
    /// first starts, unless it is of a part that is no local, and the local
    /// that holds the length of the first.
    pub splits: BTreeMap<LocalId, (Option<(Expr, Expr)>, LocalId)>,
    /// The places dropped only when they still hold a value.
    pub owned: Vec<crate::drops::Owned>,
    /// The drops with nothing left to do: of iterators whose `for` loop took
    /// all they had, those that outlines do, and those nothing reaches.
    pub emptied: BTreeSet<charon_lib::ast::llbc_ast::StatementId>,
    /// What each closure the function makes has for its captures.
    pub captured_by: BTreeMap<TypeDeclId, Vec<Expr>>,
    /// Statements that must run before the one being lowered.
    pub(crate) prelude: Block,
    /// The outlines that run statements in Rust, and the path that calls each.
    pub outlines: Vec<(&'b Outline, String)>,
}

/// Names the compiler and std macros give their temporaries.
fn is_macro_temp(n: &str) -> bool {
    let base = n
        .trim_end_matches(|c: char| c.is_ascii_digit())
        .trim_end_matches('_');
    matches!(
        base,
        "left_val" | "right_val" | "kind" | "args" | "res" | "residual" | "val" | "iter"
    )
}

/// Whether the name of `l` is one the source gave it. A name the compiler
/// also gives what it makes for a `?`, a `for` or a format is the source's
/// where a binding such as `mut l` or `l @ Some(_)` declares it: the
/// compiler's are declared by an expression, which can be that name alone
/// only where a `for` says what it goes over.
fn is_named_by_source(cx: &Cx, l: &charon_lib::ast::Local) -> bool {
    let Some(name) = l.name.as_deref() else {
        return false;
    };
    if !is_macro_temp(name) {
        return true;
    }
    let Some((before, text)) = cx.source_at(&l.span.data()) else {
        return false;
    };
    let mut rest = text.trim();
    for modifier in ["ref", "mut"] {
        if let Some(after) = rest.strip_prefix(modifier)
            && after.starts_with(char::is_whitespace)
        {
            rest = after.trim_start();
        }
    }
    let rest = rest.strip_prefix("r#").unwrap_or(rest);
    let binds = rest
        .strip_prefix(name)
        .is_some_and(|after| after.is_empty() || after.trim_start().starts_with('@'));
    let gone_over = before
        .trim_end()
        .strip_suffix("in")
        .is_some_and(|b| b.ends_with(char::is_whitespace));
    binds && !gone_over
}

/// The locals that `b` reads or borrows at one place, outside loops.
fn used_once(b: &llbc::Block) -> BTreeSet<LocalId> {
    use llbc::StatementKind as K;
    let mut uses: BTreeMap<LocalId, usize> = BTreeMap::new();
    let mut count = |b: &llbc::Block| {
        b.dyn_visit_in_body(|p: &Place| {
            if let PlaceKind::Local(l) = p.kind {
                *uses.entry(l.index()).or_default() += 1;
            }
        });
    };
    count(b);
    b.dyn_visit_in_body(|s: &K| {
        if let K::Loop(body) = s {
            count(body);
        }
    });
    b.dyn_visit_in_body(|s: &K| {
        let dest = match s {
            K::Assign(dest, _) => dest,
            K::Call { dest, .. } => &**dest,
            _ => return,
        };
        if let PlaceKind::Local(l) = dest.kind
            && let Some(n) = uses.get_mut(&l.index())
        {
            *n = n.saturating_sub(1);
        }
    });
    let once = uses.into_iter().filter(|(_, n)| *n == 1);
    once.map(|(l, _)| l).collect()
}

impl<'a, 'b> Lower<'a, 'b> {
    pub(crate) fn new(
        cx: &'b Cx<'a>,
        g: &'b GenericParams,
        body: &llbc::ExprBody,
        ret_unit: bool,
    ) -> Self {
        let mut locals = vec![];
        let mut rty = vec![];
        let file = body.span.data().file_id;
        for l in &body.locals.locals {
            let i = l.index.index();
            let from_macro =
                l.span.data().file_id != file || l.span.generated_from_span().is_some();
            let origin = if i == 0 {
                Origin::Return
            } else if i <= body.locals.arg_count {
                Origin::Param
            } else if !from_macro && is_named_by_source(cx, l) {
                Origin::User
            } else {
                Origin::Temp
            };
            let ty = cx.quiet(|| cx.ty(&l.ty, g));
            locals.push(Local {
                lent: is_lent(&l.ty),
                ..Local::new(l.name.clone(), ty, origin)
            });
            rty.push(l.ty.clone());
        }
        let mut all_defs = BTreeMap::new();
        defs(&body.body, &mut all_defs);
        let (single_def, reassigned) = all_defs.keys().partition(|l| all_defs[*l].len() == 1);
        Lower {
            single_def,
            used_once: used_once(&body.body),
            reassigned,
            ..Lower::bare(cx, g, locals, rty, ret_unit)
        }
    }

    /// A function with the locals `locals`, of the Rust types `rty`, and no
    /// MIR body of its own.
    pub(crate) fn bare(
        cx: &'b Cx<'a>,
        g: &'b GenericParams,
        locals: Vec<Local>,
        rty: Vec<Ty>,
        ret_unit: bool,
    ) -> Self {
        Lower {
            cx,
            of: None,
            g,
            locals,
            rty,
            aliases: BTreeMap::new(),
            reborrowed: BTreeSet::new(),
            lent: vec![],
            single_def: BTreeSet::new(),
            used_once: BTreeSet::new(),
            binders: vec![],
            reassigned: BTreeSet::new(),
            in_out: vec![],
            unpacked: vec![],
            held: vec![],
            tuples: vec![],
            copies: BTreeMap::new(),
            given: BTreeMap::new(),
            companions: BTreeMap::new(),
            returns_companions: false,
            splits: BTreeMap::new(),
            shared_sides: BTreeSet::new(),
            chosen: BTreeMap::new(),
            owned: vec![],
            emptied: BTreeSet::new(),
            captured_by: BTreeMap::new(),
            prelude: vec![],
            ret_unit,
            outlines: vec![],
        }
    }

    pub(crate) fn fresh(&mut self, name: Option<String>, ty: Ty, origin: Origin) -> LocalId {
        let b = self.cx.quiet(|| self.cx.ty(&ty, self.g));
        self.locals.push(Local {
            lent: is_lent(&ty),
            ..Local::new(name, b, origin)
        });
        self.rty.push(ty);
        self.locals.len() - 1
    }

    pub(crate) fn ty(&self, t: &Ty) -> B {
        self.cx.ty(t, self.g)
    }

    /// `Some<T>`, which holds the value of an `Option` of a nullable `t`.
    pub(crate) fn some_ty(&self, t: &Ty) -> B {
        self.cx.need(Support::Some);
        B::Apply("Some".into(), vec![self.ty(t)])
    }

    pub(crate) fn single_def_temp(&self, l: LocalId) -> bool {
        self.locals[l].is_temp() && self.single_def.contains(&l)
    }

    pub(crate) fn lower_body(&mut self, body: &llbc::ExprBody) -> Block {
        self.lower_fn(body, None)
    }

    /// The body of the function `id`, or of what is none.
    pub(crate) fn lower_fn(&mut self, body: &llbc::ExprBody, id: Option<FunDeclId>) -> Block {
        self.returns_companions = id.is_some_and(|id| !self.cx.companions(id).is_empty());
        for l in crate::cows::flagged(self.cx, body, id) {
            let flag = self.fresh(Some("owned".into()), bool_ty(), Origin::Temp);
            self.companions.insert(l, vec![flag]);
        }
        self.find_chosen(body);
        let mut start = vec![];
        let (parts, shared_sides) = crate::parts::parts(self.cx, body, id);
        self.shared_sides = shared_sides;
        for l in parts {
            let list = self.rty[l].clone();
            let of = self.fresh(Some("list".into()), list, Origin::Temp);
            let small = TyKind::Scalar(ScalarTy::Integer(IntegerTy::Signed(
                charon_lib::ast::IntTy::I32,
            )));
            let at = self.fresh(Some("at".into()), small.into_ty(), Origin::Temp);
            self.companions.insert(l, vec![of, at]);
            // A parameter is a whole list at first.
            if (1..=body.locals.arg_count).contains(&l) {
                start.push(Stmt::Set(of, Expr::Local(l)));
                start.push(Stmt::Set(at, Expr::int(0)));
            }
        }
        self.flag_owned(body, &mut start);
        start.extend(self.block(&body.body.statements));
        let flags: Vec<LocalId> = self.owned.iter().filter_map(|o| o.flag).collect();
        for flag in flags {
            crate::drops::settle(&mut start, flag);
        }
        start
    }

    // ---- places and operands ----

    pub(crate) fn place(&mut self, p: &Place) -> Expr {
        match &p.kind {
            PlaceKind::Local(id) => {
                let i = id.index();
                self.aliases.get(&i).cloned().unwrap_or(Expr::Local(i))
            }
            PlaceKind::Global(g) => self.global(g.id),
            PlaceKind::Projection(b) => {
                let (base, elem) = &**b;
                match elem {
                    ProjectionElem::Deref => {
                        let held = self.place(base);
                        if let TyKind::Ref(_, t, RefKind::Mut) = base.ty.kind()
                            && !matches!(base.kind, PlaceKind::Local(_))
                            && !crate::writes::is_capture(self.cx, base)
                            && !matches!(base.as_projection(), Some((of, ProjectionElem::Deref))
                                if matches!(of.kind, PlaceKind::Local(l)
                                    if self.reborrowed.contains(&l.index())))
                            && !self.held.iter().any(|(p, _)| *p == held)
                        {
                            self.held.push((held.clone(), t.clone()));
                        }
                        if self.cx.owns(&base.ty) {
                            return held.field("value");
                        }
                        held
                    }
                    ProjectionElem::Field(v, f) => match self.inside_handle(p) {
                        Some(e) => e,
                        None => self.field(base, *v, *f),
                    },
                    ProjectionElem::Index { offset, from_end } => {
                        let b = self.place(base);
                        let i = small(self.operand(offset));
                        if *from_end {
                            let len = b.clone().method("length", vec![]);
                            Expr::Index(Box::new(b), Box::new(Expr::bin("-", len, i)))
                        } else {
                            Expr::Index(Box::new(b), Box::new(i))
                        }
                    }
                    ProjectionElem::Subslice { from, to, from_end } => {
                        let b = self.place(base);
                        let from = small(self.operand(from));
                        let to = small(self.operand(to));
                        let end = if *from_end {
                            Expr::bin("-", b.clone().method("length", vec![]), to)
                        } else {
                            to
                        };
                        b.method("slice", vec![from, end])
                    }
                    ProjectionElem::PtrMetadata => big(self.place(base).method("length", vec![])),
                    ProjectionElem::Offset { .. } => self.cx.hole("place projection Offset"),
                }
            }
        }
    }

    /// The read of `p`, a field inside a handle, when one accessor serves it.
    fn inside_handle(&mut self, p: &Place) -> Option<Expr> {
        let cx = self.cx;
        let path = boundary::handle_path(cx, p, &|r| cx.rust_type_ref(r).is_some())?;
        let TyKind::Adt(r) = path.root.ty.kind() else {
            return None;
        };
        let name = cx.accessor(r, &Access::Read(path.variant, path.field, path.rest))?;
        Some(Expr::Call(vec![name], vec![self.place(path.root)]))
    }

    fn field(&mut self, base: &Place, variant: Option<VariantId>, f: FieldId) -> Expr {
        if let PlaceKind::Local(args) = base.kind
            && args.index() == 2
            && let Some(param) = self.unpacked.get(f.index())
        {
            return Expr::Local(*param);
        }
        // A handle's field is read through the accessor the boundary made
        // for it; a field the code moves out is taken when it can't be read.
        if let TyKind::Adt(r) = base.ty.kind()
            && self.cx.rust_type_ref(r).is_some()
        {
            let accessor = self.cx.accessor(r, &Access::Take(variant, f));
            return match accessor {
                Some(name) => Expr::Call(vec![name], vec![self.place(base)]),
                None => self.cx.hole("field of a handle without an accessor"),
            };
        }
        let b = self.place(base);
        let Some((adt, r)) = self.cx.adt_of(&base.ty) else {
            return self
                .cx
                .hole(format!("field of {}", self.cx.ty_str(&base.ty)));
        };
        if let Some(v) = variant {
            if is_cow(&adt) || matches!(&adt, Adt::Foreign(n) if n == crate::std_path::COMPONENT) {
                return b;
            }
            if adt == Adt::ControlFlow(true) && v.index() == 1 {
                return Expr::null();
            }
            // The only variant is the whole type, so nothing tests for it.
            if matches!(adt, Adt::DataEnum(_))
                && let charon_lib::ast::TypeDeclKind::Enum(vs) = &self.cx.k.type_decls[r.id].kind
                && vs.len() == 1
            {
                return b.field(self.cx.field_name(r.id, Some(v), f));
            }
            let binder = self
                .binders
                .iter()
                .rev()
                .find(|(s, bv, _)| *s == b && *bv == v)
                .map(|x| x.2);
            let be = match binder {
                Some(binder) => Expr::Local(binder),
                None => match self.as_variant(b, &r, &adt, v) {
                    Some(e) => e,
                    None => {
                        return self.cx.hole(format!(
                            "downcast of {adt:?} to variant {} outside a match arm",
                            v.index()
                        ));
                    }
                },
            };
            let arg = |i: usize| r.generics.types[TypeVarId::new(i)].clone();
            return match adt {
                Adt::Option if self.cx.needs_some(&arg(0)) => be.field("value"),
                Adt::Option => be,
                Adt::ControlFlow(_) if v.index() == 1 => be,
                Adt::ControlFlow(true) if self.cx.needs_some(&arg(1)) => be.field("value"),
                Adt::ControlFlow(true) => be,
                Adt::ControlFlow(false) => be.field("value"),
                Adt::StdEnum(_) => be.field("value"),
                Adt::Result => be.field(if v.index() == 0 { "value" } else { "error" }),
                _ => be.field(self.cx.field_name(r.id, Some(v), f)),
            };
        }
        match adt {
            Adt::Tuple => {
                if !self.tuples.iter().any(|(t, _)| *t == b) {
                    self.tuples.push((b.clone(), r.generics.types.len()));
                }
                b.field(f.index().to_string())
            }
            Adt::Box | Adt::Vec | Adt::String | Adt::Shared | Adt::Scalar => b,
            Adt::Foreign(n)
                if n == "core::mem::maybe_uninit::MaybeUninit"
                    || n == "core::mem::manually_drop::ManuallyDrop" =>
            {
                b
            }
            Adt::Struct(_) => b.field(self.cx.field_name(r.id, None, f)),
            Adt::Closure => b.field(format!("_{}", f.index())),
            Adt::Cell => b.field("value"),
            Adt::Range => b.field(if f.index() == 0 { "start" } else { "end" }),
            // The `end` of one that ends before it; an inclusive one is kept
            // as the one that ends one later.
            Adt::RangeTo => {
                let end = b.field("end");
                if self.cx.item_key(r.id) == "core::ops::range::RangeTo" {
                    end
                } else if crate::cx::ty_is_big(&r.generics.types[TypeVarId::new(0)]) {
                    Expr::bin("-", end, Expr::Lit(Lit::BigInt(1i128.into())))
                } else {
                    Expr::bin("-", end, Expr::int(1))
                }
            }
            Adt::Foreign(key) if let Some(name) = crate::process::field(&key, f.index()) => {
                b.field(name)
            }
            _ => self.cx.hole(format!("field {} of {adt:?}", f.index())),
        }
    }

    pub(crate) fn operand(&mut self, o: &Operand) -> Expr {
        match o {
            Operand::Copy(p, _) if !matches!(p.ty.kind(), TyKind::Ref(..)) => {
                let e = self.place(p);
                copies::copied(self, e, &p.ty)
            }
            Operand::Copy(p, _) | Operand::Move(p) | Operand::Read(p) => self.place(p),
            Operand::Const(c) => self.constant(c),
        }
    }

    pub(crate) fn constant(&mut self, c: &ConstantExpr) -> Expr {
        match c.kind() {
            ConstantExprKind::Bool(b) => Expr::Lit(Lit::Bool(*b)),
            ConstantExprKind::Integer(v) => Expr::Lit(int_lit(v)),
            ConstantExprKind::Float(f) => Expr::Lit(Lit::Float(f.value.clone())),
            ConstantExprKind::Char(ch) => Expr::str(ch.to_string()),
            ConstantExprKind::Str(s) => Expr::str(s.clone()),
            ConstantExprKind::Ref(gp, _) | ConstantExprKind::Ptr(_, gp, _) => self.global_place(gp),
            ConstantExprKind::Call(f, args) => {
                let tys: Vec<Ty> = args.iter().map(|a| a.ty().clone()).collect();
                let args: Vec<Expr> = args.iter().map(|a| self.constant(a)).collect();
                if let Some(name) = self.cx.rust_call_ref(f) {
                    return Expr::Call(vec![name], args);
                }
                if let Some(id) = self.cx.local_callee(f) {
                    return Expr::Call(vec![self.cx.fn_ref(id)], args);
                }
                let key = crate::names::std_key(self.cx, f);
                match std_table::call(
                    self,
                    &key,
                    args,
                    &tys,
                    c.ty(),
                    &f.generics.types.iter().cloned().collect::<Vec<_>>(),
                ) {
                    Mapped::Expr(e) => e,
                    _ => self.cx.hole(format!("constant call {key}")),
                }
            }
            ConstantExprKind::Adt(v, fields) => {
                let ops: Vec<Expr> = fields.iter().map(|f| self.constant(f)).collect();
                match c.ty().kind() {
                    TyKind::Adt(r) => self.aggregate_adt(r, *v, ops),
                    _ => self.cx.hole("constant aggregate of a non-ADT"),
                }
            }
            ConstantExprKind::Array(xs) => {
                Expr::Array(xs.iter().map(|x| self.constant(x)).collect())
            }
            ConstantExprKind::Repeat { value, count, .. } => {
                let x = self.constant(value);
                let n = small(self.constant(count));
                copies::repeated(self, x, n, value.ty())
            }
            ConstantExprKind::Global(g) => self.global(g.id),
            ConstantExprKind::TraitConst(of, c) if let Some(g) = self.cx.impl_const(of, *c) => {
                self.global(g)
            }
            ConstantExprKind::FnDef(f) | ConstantExprKind::FnPtr(f) => {
                if let Some(name) = self.cx.rust_call_ref(f) {
                    return self.bound_ref(f, name);
                }
                if let Some(closure) = f.kind.as_fun().and_then(|id| self.cx.closure_as_fn(*id)) {
                    return self.closure(closure, &[]);
                }
                match self.cx.local_callee(f) {
                    Some(id)
                        if !self.cx.in_out(id).is_empty() || !self.cx.companions(id).is_empty() =>
                    {
                        self.cx
                            .hole("reference to a function that returns new values")
                    }
                    Some(id) => self.generic_ref(f, id),
                    None => self.called_ref(f).unwrap_or_else(|| {
                        self.cx
                            .hole(format!("function reference {}", self.cx.callee_key(f)))
                    }),
                }
            }
            _ => self
                .cx
                .hole(format!("constant {}", c.to_string_with_ctx(&self.cx.fmt))),
        }
    }

    /// The ported function `id` used as a value, with the type arguments that
    /// its own type does not tell.
    fn generic_ref(&mut self, f: &FnPtr, id: FunDeclId) -> Expr {
        let path = Expr::Path(vec![self.cx.fn_ref(id)]);
        let d = &self.cx.k.fun_decls[id];
        let Some((_, given)) = crate::inst::callee(self.cx, f) else {
            return path;
        };
        let mut told = std::collections::BTreeSet::new();
        for t in &d.signature.inputs {
            crate::cx::inferable_vars(&self.cx.ty(t, &d.generics), &mut told);
        }
        let params = self.cx.fn_type_params(&d.generics, 0);
        if params.iter().all(|p| told.contains(&p.name)) {
            return path;
        }
        let types = given
            .types
            .iter_enumerated()
            .filter_map(|(i, t)| self.cx.type_arg(i, &d.generics, t, self.g))
            .collect();
        Expr::TypeArgs(Box::new(path), types)
    }

    /// The bound function `name` used as a value: a lambda that calls it, as
    /// the native backend takes no `rust function` for a value.
    fn bound_ref(&mut self, f: &FnPtr, name: String) -> Expr {
        let changes = |id| !self.cx.in_out(id).is_empty();
        let sig = crate::inst::signature_of(self.cx, f);
        let Some(sig) = sig.filter(|_| !self.cx.local_callee(f).is_some_and(changes)) else {
            return self.cx.hole("reference to a function that stays in Rust");
        };
        let params: Vec<LocalId> = sig
            .inputs
            .iter()
            .map(|t| self.fresh(Some("x".into()), t.clone(), Origin::Lambda))
            .collect();
        let args = params.iter().map(|p| Expr::Local(*p)).collect();
        let result = self.ty(&sig.output);
        let call = Expr::Call(vec![name], args);
        Expr::Lambda(params, result, vec![Stmt::Tail(call)])
    }

    /// A std function or a method of a trait clause used as a value: a
    /// lambda that calls it.
    fn called_ref(&mut self, f: &FnPtr) -> Option<Expr> {
        let sig = crate::inst::signature_of(self.cx, f)?;
        let params: Vec<LocalId> = sig
            .inputs
            .iter()
            .map(|t| self.fresh(Some("x".into()), t.clone(), Origin::Lambda))
            .collect();
        let args: Vec<Expr> = params.iter().map(|p| Expr::Local(*p)).collect();
        let result = self.ty(&sig.output);
        if let Some(e) = self.trait_call(f, &args, &sig.inputs) {
            if !self.declared_in_out(f).is_empty() {
                return None;
            }
            return Some(Expr::Lambda(params, result, vec![Stmt::Tail(e)]));
        }
        let key = crate::names::std_key(self.cx, f);
        let generics: Vec<Ty> = f.generics.types.iter().cloned().collect();
        let mapped = std_table::call(self, &key, args, &sig.inputs, &sig.output, &generics);
        let e = match mapped {
            Mapped::Expr(e) | Mapped::Alias(e) => e,
            // What drops a value does nothing in BAML.
            Mapped::Drop if self.cx.is_unit(&sig.output) => Expr::null(),
            _ => return None,
        };
        Some(Expr::Lambda(params, result, vec![Stmt::Tail(e)]))
    }

    fn global_place(&mut self, gp: &GlobalPlace) -> Expr {
        match &gp.kind {
            GlobalPlaceKind::Value(v) => self.constant(v),
            GlobalPlaceKind::Global(GlobalProvenance::Global(g)) => self.global(g.id),
            _ => self.cx.hole("global place"),
        }
    }

    /// A global whose initializer folds to one closed expression is inlined;
    /// others are referenced by name.
    fn global(&mut self, id: GlobalDeclId) -> Expr {
        if let Some(g) = self.cx.k.global_decls.get(id)
            && let Some(v) = std_global(&self.cx.key(&g.item_meta.name))
        {
            return v;
        }
        if let Some(init) = self.cx.rust_initialized.borrow().get(&id) {
            return Expr::Call(vec![self.cx.fn_ref(*init)], vec![]);
        }
        let name = Expr::Path(vec![crate::cx::Cx::qualify(
            &self.cx.ns_of(id),
            &self.cx.global_name(id),
        )]);
        let Some(g) = self.cx.k.global_decls.get(id) else {
            return name;
        };
        let named = || {
            self.cx.globals_used.borrow_mut().insert(id);
            name.clone()
        };
        let changes = self.cx.changing_statics().contains(&id);
        // A value that holds a handle is made in Rust, which no BAML global
        // can call for its value: one that never changes is made where it is
        // read.
        if !changes
            && self.cx.mentions_rust_type(&g.ty)
            && let ConstantExprKind::Call(f, _) = g.value.kind()
            && let Some(init) = f.kind.as_fun()
            && !self.cx.kept.borrow().contains(init)
        {
            return Expr::Call(vec![self.cx.fn_ref(*init)], vec![]);
        }
        if changes || self.cx.mentions_rust_type(&g.ty) {
            return named();
        }
        let ConstantExprKind::Call(f, _) = g.value.kind() else {
            return self.constant(&g.value.clone());
        };
        let Some(fid) = f.kind.as_fun().copied() else {
            return named();
        };
        let Some(fd) = self.cx.k.fun_decls.get(fid) else {
            return named();
        };
        let Body::Structured(body) = &fd.body else {
            return named();
        };
        let mut sub = Lower::new(self.cx, &fd.generics, body, false);
        let mut b = sub.lower_body(body);
        crate::passes::simplify(&mut sub.locals, &mut b);
        match b.as_slice() {
            // A table is made once.
            [Stmt::Tail(Expr::Array(items))]
                if items.len() > INLINED_ITEMS
                    && g.item_meta.is_local
                    && matches!(g.global_kind, GlobalKind::Static { .. }) =>
            {
                named()
            }
            [Stmt::Tail(e)] if !has_locals(e) => e.clone(),
            _ => {
                if g.item_meta.is_local {
                    return named();
                }
                self.cx
                    .hole(format!("global {}", self.cx.key(&g.item_meta.name)))
            }
        }
    }

    pub(crate) fn aggregate_adt(
        &mut self,
        r: &TypeDeclRef,
        v: Option<VariantId>,
        mut ops: Vec<Expr>,
    ) -> Expr {
        if let Some(make) = self.cx.accessor(r, &Access::Make(v)) {
            return Expr::Call(vec![make], ops);
        }
        let variant0 = v.map(charon_lib::ast::VariantId::index) == Some(0);
        match self.cx.adt(r) {
            Adt::Unit => Expr::null(),
            Adt::Tuple => Expr::Tuple(ops),
            Adt::Scalar => ops.remove(0),
            Adt::Option if variant0 => Expr::null(),
            Adt::Option => {
                let t = &r.generics.types[TypeVarId::new(0)];
                if self.cx.needs_some(t) {
                    Expr::Construct(self.some_ty(t), vec![("value".into(), ops.remove(0))])
                } else {
                    ops.remove(0)
                }
            }
            Adt::Result => {
                self.cx.need(Support::Result);
                let (class, field, i) = if variant0 {
                    ("Ok", "value", 0)
                } else {
                    ("Err", "error", 1)
                };
                let t = self.ty(&r.generics.types[TypeVarId::new(i)]);
                Expr::Construct(
                    B::Apply(class.into(), vec![t]),
                    vec![(field.into(), ops.remove(0))],
                )
            }
            Adt::Struct(_) => {
                let iterated = self.cx.iterated_fields(r);
                let fs = ops
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let e = match iterated.get(&i) {
                            Some(t) if matches!(self.ty(t), B::Array(_)) => {
                                crate::iter::coerced(self, e, t)
                            }
                            _ => e,
                        };
                        (self.cx.field_name(r.id, None, FieldId::new(i)), e)
                    })
                    .collect();
                let t = self.cx.ty(&TyKind::Adt(r.clone()).into_ty(), self.g);
                self.cx.note_construct(&t, r.id, None);
                Expr::Construct(t, fs)
            }
            Adt::UnitEnum(n) => Expr::Path(vec![n, self.cx.variant_name(r.id, v.unwrap())]),
            Adt::DataEnum(n) => {
                let v = v.unwrap();
                let fs = ops
                    .into_iter()
                    .enumerate()
                    .map(|(i, e)| (self.cx.field_name(r.id, Some(v), FieldId::new(i)), e))
                    .collect();
                let class = self.cx.variant_class(&n, r.id, v);
                let args = self.cx.local_type_args(r, self.g);
                let t = if args.is_empty() {
                    B::Named(class)
                } else {
                    B::Apply(class, args)
                };
                self.cx.note_construct(&t, r.id, Some(v));
                Expr::Construct(t, fs)
            }
            Adt::Closure if self.cx.is_async(r.id) => {
                let whole = self.closure(r.id, &ops);
                let held = self.cx.future(&TyKind::Adt(r.clone()).into_ty(), self.g);
                let output = held.expect("an `async` block is a future").output();
                self.cx.need(Support::Futures);
                std_table::rstd(self, "future", vec![output], vec![whole])
            }
            Adt::Closure => self.closure(r.id, &ops),
            Adt::StdEnum(e) => {
                let class = self.cx.std_variant(e, v.unwrap().index(), r, self.g);
                let value = ops.into_iter().map(|e| ("value".into(), e));
                Expr::Construct(class, value.collect())
            }
            Adt::Range => {
                let big = crate::cx::ty_is_big(&r.generics.types[TypeVarId::new(0)]);
                Expr::Op(Op::Range(big), ops)
            }
            Adt::RangeFrom => Expr::Op(Op::RangeFrom, ops),
            Adt::RangeTo => {
                let big = crate::cx::ty_is_big(&r.generics.types[TypeVarId::new(0)]);
                let zero = if big {
                    Lit::BigInt(0i128.into())
                } else {
                    Lit::Int(0)
                };
                let mut end = ops.remove(0);
                if self.cx.item_key(r.id) == "core::ops::range::RangeToInclusive" {
                    let one = if big {
                        Lit::BigInt(1i128.into())
                    } else {
                        Lit::Int(1)
                    };
                    end = Expr::bin("+", end, Expr::Lit(one));
                }
                Expr::Op(Op::Range(big), vec![Expr::Lit(zero), end])
            }
            Adt::Foreign(n) => match crate::cx::foreign_ty(&n) {
                _ if n == "core::panicking::AssertKind" => Expr::null(),
                Some(crate::cx::Foreign::Is(B::Null)) => Expr::null(),
                Some(crate::cx::Foreign::Arg(_)) if ops.len() == 1 => ops.remove(0),
                // `Component::Normal(text)`.
                Some(_) if n == crate::std_path::COMPONENT && ops.len() == 1 => ops.remove(0),
                Some(crate::cx::Foreign::Is(B::String)) if ops.is_empty() => {
                    // A fieldless variant such as `ErrorKind::NotFound`.
                    let v = v.map(|v| self.cx.variant_name(r.id, v)).unwrap_or_default();
                    Expr::str(v)
                }
                Some(crate::cx::Foreign::Is(B::Named(n))) if n == "baml.ops.Ordering" => {
                    let v = v.map(|v| self.cx.variant_name(r.id, v)).unwrap_or_default();
                    Expr::Path(vec!["baml".into(), "ops".into(), "Ordering".into(), v])
                }
                _ => self.cx.hole(format!("aggregate {n}")),
            },
            a => self.cx.hole(format!("aggregate {a:?}")),
        }
    }

    /// A closure value becomes a lambda: the closure's body with its captures
    /// substituted. The body's locals join this function's table.
    fn closure(&mut self, id: TypeDeclId, captures: &[Expr]) -> Expr {
        let decl = &self.cx.k.type_decls[id];
        let TypeSource::Closure { info } = &decl.src else {
            unreachable!()
        };
        let fid = info.closure_body.id;
        let Some(fd) = self.cx.k.fun_decls.get(fid) else {
            return self.cx.hole("closure body missing");
        };
        let Body::Structured(body) = &fd.body else {
            return self.cx.hole("closure body not structured");
        };
        let ret_unit = self.cx.is_unit(&fd.signature.output);
        let mut result = self.cx.ret_ty(&fd.signature.output, &fd.generics);
        let mut sub = Lower::new(self.cx, &fd.generics, body, ret_unit);
        // Local 1 is the closure state, whose fields are the captures; local 2 is
        // the tuple of arguments, unpacked into one parameter per element.
        let mut params = vec![];
        if body.locals.arg_count == 2
            && let TyKind::Adt(tr) = body.locals.locals[charon_lib::ast::LocalId::new(2)]
                .ty
                .kind()
            && matches!(self.cx.adt(tr), Adt::Tuple | Adt::Unit)
        {
            for t in &tr.generics.types {
                let param = sub.fresh(None, t.clone(), Origin::Param);
                params.push(param);
                if self.cx.copied_target(t).is_some() {
                    sub.in_out.push(param);
                }
            }
            sub.unpacked.clone_from(&params);
            if !sub.in_out.is_empty() {
                let news = sub.in_out.iter().map(|l| sub.locals[*l].ty.clone());
                result = crate::writes::in_out_result(result, news);
            }
        } else {
            params.extend(2..=body.locals.arg_count);
        }
        let mut b = sub.lower_body(body);
        crate::passes::simplify_lambda(&mut sub.locals, &mut b, &params);
        let captures = self.captured(&decl.kind, captures, &b);
        self.captured_by.insert(id, captures.clone());
        let off = self.locals.len();
        self.locals.extend(sub.locals.into_iter().map(|mut l| {
            if l.origin != Origin::Param {
                l.origin = Origin::Lambda;
            }
            l
        }));
        self.rty.extend(sub.rty);
        crate::passes::remap_locals(&mut b, &|l| l + off);
        let state = Expr::Local(1 + off);
        ir::rewrite_block(&mut b, &mut |e| {
            if let Expr::Field(base, f) = e
                && **base == state
                && let Some(i) = f.strip_prefix('_').and_then(|i| i.parse::<usize>().ok())
                && i < captures.len()
            {
                *e = captures[i].clone();
            }
        });
        ir::for_each_block(&mut b, &mut |b| {
            for s in b {
                if let Stmt::Assign(Expr::Local(l), e) = s {
                    *s = Stmt::Set(*l, std::mem::replace(e, Expr::null()));
                }
            }
        });
        let params: Vec<LocalId> = params.iter().map(|p| p + off).collect();
        for p in &params {
            self.locals[*p].origin = Origin::Lambda;
        }
        Expr::Lambda(params, result, b)
    }

    /// What a lambda with the body `b` uses for each capture of a closure.
    /// A lambda shares the variables it captures, so one that Rust copied
    /// into the closure gets a variable of its own if either side changes it.
    fn captured(&mut self, closure: &TypeDeclKind, captures: &[Expr], b: &Block) -> Vec<Expr> {
        let TypeDeclKind::Struct(fields) = closure else {
            return captures.to_vec();
        };
        let mut written = BTreeSet::new();
        let mut b = b.clone();
        ir::for_each_block(&mut b, &mut |b| {
            for s in b {
                if let Stmt::Assign(Expr::Field(state, f), _) = s
                    && **state == Expr::Local(1)
                    && let Some(i) = f.strip_prefix('_').and_then(|i| i.parse::<usize>().ok())
                {
                    written.insert(i);
                }
            }
        });
        let mut out = vec![];
        for (i, (capture, field)) in captures.iter().zip(fields).enumerate() {
            let by_reference = matches!(field.ty.kind(), TyKind::Ref(..));
            out.push(if by_reference {
                if written.contains(&i) && self.through(capture).is_some() {
                    self.cx.hole("closure writes through a `&mut` BAML copies")
                } else {
                    capture.clone()
                }
            } else if self.cx.is_copied(&field.ty)
                && let Expr::Local(l) = capture
                && let source = self.copies.get(l).unwrap_or(capture)
                && (written.contains(&i)
                    || !matches!(source, Expr::Local(_))
                    || !self.is_stable(source))
            {
                let name = match source {
                    Expr::Local(l) => self.locals[*l].name.clone(),
                    _ => None,
                };
                let name = name.unwrap_or_else(|| "captured".into());
                let own = self.fresh(Some(name), field.ty.clone(), Origin::User);
                self.prelude.push(Stmt::Set(own, capture.clone()));
                Expr::Local(own)
            } else {
                capture.clone()
            });
        }
        out
    }

    pub(crate) fn rvalue(&mut self, rv: &Rvalue, dest_ty: &Ty) -> Expr {
        match rv {
            Rvalue::Use(o, _) => self.operand(o),
            Rvalue::Ref { place, .. } | Rvalue::RawPtr { place, .. } => self.place(place),
            Rvalue::BinaryOp(op, lhs, rhs) => {
                let x = self.operand(lhs);
                let mut y = self.operand(rhs);
                // BAML shifts an `int` by a `bigint` to a `bigint`.
                if matches!(op, BinOp::Shl(_) | BinOp::Shr(_))
                    && self.ty(lhs.ty()) == B::Int
                    && self.ty(rhs.ty()) == B::BigInt
                {
                    y = small(y);
                }
                let s = match op {
                    BinOp::BitXor => "^",
                    BinOp::BitAnd => "&",
                    BinOp::BitOr => "|",
                    BinOp::Eq => "==",
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Ne => "!=",
                    BinOp::Ge => ">=",
                    BinOp::Gt => ">",
                    BinOp::Add(_) => "+",
                    BinOp::Sub(_) => "-",
                    BinOp::Mul(_) => "*",
                    BinOp::Div(_) => "/",
                    BinOp::Rem(_) => "%",
                    BinOp::Shl(_) => "<<",
                    BinOp::Shr(_) => ">>",
                    BinOp::Cmp => return x.method("cmp", vec![y]),
                };
                // `&&`/`||` are desugared to bitwise operators on bools.
                let s = match (s, dest_ty.kind()) {
                    ("&", TyKind::Scalar(ScalarTy::Bool)) => "&&",
                    ("|", TyKind::Scalar(ScalarTy::Bool)) => "||",
                    _ => s,
                };
                crate::std_num::operation(self, *op, Expr::bin(s, x, y), lhs.ty())
            }
            Rvalue::UnaryOp(op, a) => {
                let src = a.ty().clone();
                let e = self.operand(a);
                match op {
                    UnOp::Not if matches!(src.kind(), TyKind::Scalar(ScalarTy::Bool)) => {
                        Expr::Not(Box::new(e))
                    }
                    UnOp::Not => crate::std_num::not(e, &src),
                    UnOp::Neg(_) if matches!(a, Operand::Const(_)) => Expr::Neg(Box::new(e)),
                    UnOp::Neg(_) => crate::std_num::negation(self, e, &src),
                    UnOp::Cast(CastKind::Scalar(to)) => self.cast(e, &src, *to),
                    UnOp::Cast(_) if self.cx.owns(dest_ty) => self.owner(e, &src, dest_ty),
                    UnOp::Cast(_)
                        if matches!(self.cx.iterator(dest_ty, self.g), Some(Source::Lazy(_))) =>
                    {
                        crate::iter::coerced(self, e, &src)
                    }
                    UnOp::Cast(_) if self.cx.future(dest_ty, self.g).is_some() => {
                        crate::futures::coerced(self, e.clone(), &src, dest_ty, self.g).unwrap_or(e)
                    }
                    UnOp::Cast(CastKind::RawPtr(to)) => {
                        use crate::newtypes::Recast;
                        match crate::newtypes::recast(self.cx, &src, to) {
                            Some(Recast::Wraps(r)) => self.aggregate_adt(&r, None, vec![e]),
                            Some(Recast::Unwraps(r)) => {
                                e.field(self.cx.field_name(r.id, None, FieldId::new(0)))
                            }
                            Some(Recast::Same) => e,
                            Some(Recast::Bytes(size)) => {
                                let B::Array(item) = self.ty(&src) else {
                                    return self.cx.hole("raw pointer cast");
                                };
                                let x = self.fresh(Some("x".into()), Ty::mk_unit(), Origin::Lambda);
                                self.locals[x].ty = *item.clone();
                                let of = match *item {
                                    B::BigInt => Expr::Local(x),
                                    _ => big(Expr::Local(x)),
                                };
                                let args = vec![of, Expr::int(size), Expr::Lit(Lit::Bool(false))];
                                let bytes = std_table::rstd(self, "number_bytes", vec![], args);
                                let list = B::Array(Box::new(B::Int));
                                let f = Expr::Lambda(vec![x], list, vec![Stmt::Tail(bytes)]);
                                e.method("flat_map", vec![f])
                            }
                            None => self.cx.hole("raw pointer cast"),
                        }
                    }
                    UnOp::Cast(_)
                        if let Some(of) = self.erased(&src, dest_ty, crate::debug::is_dyn) =>
                    {
                        crate::debug::string(self, e, &of)
                    }
                    UnOp::Cast(_)
                        if let Some(of) = self.erased(&src, dest_ty, crate::any_error::is_dyn) =>
                    {
                        crate::any_error::from(self, e, &of)
                    }
                    UnOp::Cast(CastKind::Unsize(.., UnsizingMetadata::VTable(proof, _), _)) => {
                        self.as_object(e, &src, &proof.0.skip_binder)
                    }
                    UnOp::Cast(_) => e,
                    UnOp::VTableLookup(..) => self.cx.hole("vtable lookup"),
                }
            }
            Rvalue::Aggregate(AggregateKind::Adt(r, v, _), ops) => {
                let ops = ops.iter().map(|o| {
                    let e = self.operand(o);
                    copies::kept(self.cx, e, o.ty())
                });
                let ops = ops.collect();
                self.aggregate_adt(r, *v, ops)
            }
            Rvalue::Aggregate(AggregateKind::Array(..), ops) => {
                Expr::Array(ops.iter().map(|o| self.operand(o)).collect())
            }
            Rvalue::Repeat { operand, count, .. } => {
                let v = self.operand(operand);
                let n = small(self.constant(count));
                copies::repeated(self, v, n, operand.ty())
            }
            Rvalue::Discriminant(p) => {
                // Otherwise its type is the union of the numbers.
                let (n, t) = (self.discriminant(p), self.ty(dest_ty));
                std_table::rstd(self, "typed", vec![t], vec![n])
            }
            _ => self
                .cx
                .hole(format!("rvalue {}", rv.to_string_with_ctx(&self.cx.fmt))),
        }
    }

    pub(crate) fn cast(&self, e: Expr, from: &Ty, to: ScalarTy) -> Expr {
        use ScalarTy as L;
        let TyKind::Scalar(from) = from.kind() else {
            return e;
        };
        match (*from, to) {
            (L::Bool, L::Integer(t)) => {
                let (one, zero) = if crate::cx::is_big(t) {
                    (Lit::BigInt(1i128.into()), Lit::BigInt(0i128.into()))
                } else {
                    (Lit::Int(1), Lit::Int(0))
                };
                Expr::If(
                    Box::new(e),
                    vec![Stmt::Tail(Expr::Lit(one))],
                    vec![Stmt::Tail(Expr::Lit(zero))],
                )
            }
            (L::Char, L::Integer(t)) => {
                let c = std_table::rstd(self, "char_code", vec![], vec![e]);
                if crate::cx::is_big(t) { big(c) } else { c }
            }
            (L::Integer(f), L::Char) => {
                let n = if crate::cx::is_big(f) { small(e) } else { e };
                std_table::rstd(self, "char_from", vec![], vec![n])
            }
            (L::Integer(f), L::Integer(t)) => {
                let (fw, tw) = (crate::std_num::width(f), crate::std_num::width(t));
                let widens = (fw.1 == tw.1 && tw.0 >= fw.0) || (!fw.1 && tw.1 && tw.0 > fw.0);
                let (fb, tb) = (crate::cx::is_big(f), crate::cx::is_big(t));
                if widens {
                    return match (fb, tb) {
                        (false, true) => big(e),
                        (true, false) => small(e),
                        _ => e,
                    };
                }
                // `as` keeps the low bits: wrap in the wider of the two representations.
                if fb {
                    let wrapped = crate::std_num::ranged(self, "wrapping", e, tw, true);
                    if tb { wrapped } else { small(wrapped) }
                } else {
                    let e = if tb { big(e) } else { e };
                    crate::std_num::ranged(self, "wrapping", e, tw, tb)
                }
            }
            (L::Integer(f), L::Float(_)) => {
                if crate::cx::is_big(f) {
                    std_table::rstd(self, "big_to_float", vec![], vec![e])
                } else {
                    Expr::Binary(
                        "*",
                        Box::new(e),
                        Box::new(Expr::Lit(Lit::Float("1.0".into()))),
                    )
                }
            }
            (L::Float(_), L::Integer(t)) => {
                let w = crate::std_num::width(t);
                let f = if crate::cx::is_big(t) {
                    "float_to_big"
                } else {
                    "float_to_int"
                };
                let [bits, signed] = crate::std_num::width_args(w);
                std_table::rstd(self, f, vec![], vec![e, bits, signed])
            }
            _ => e,
        }
    }

    // ---- statements ----

    fn block(&mut self, stmts: &[llbc::Statement]) -> Block {
        let mut out = vec![];
        let mut i = 0;
        while i < stmts.len() {
            let s = &stmts[i];
            let outline = self.outlines.iter().find(|(o, _)| o.stmts.contains(&s.id));
            if let Some((o, path)) = outline {
                let o = *o;
                if s.id == o.first && !self.in_out.is_empty() {
                    let why = "statements in Rust in a function that returns new values";
                    out.push(Stmt::Expr(self.cx.hole(why)));
                } else if s.id == o.first {
                    let call = Expr::Call(
                        // One name: `results` looks it up.
                        vec![path.clone()],
                        o.params.iter().map(|p| self.outline_arg(p)).collect(),
                    );
                    out.extend(self.outlined(call, o));
                    if matches!(o.exit, Exit::Always(_)) {
                        return out;
                    }
                }
                self.moved(s, &mut out);
                i += 1;
                continue;
            }
            // A match with exactly one arm that falls through: lower the rest of
            // the block inside that arm, so its binder stays in scope.
            if let llbc::StatementKind::Switch { data, branches } = &s.kind
                && let SwitchScrutinee::Discriminant(_) = &data.scrutinee
                && i + 1 < stmts.len()
            {
                let live: Vec<usize> = branches
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| !llbc_diverges(&b.statements))
                    .map(|(j, _)| j)
                    .collect();
                if live.len() == 1 {
                    out.push(self.switch(data, branches, Some((live[0], &stmts[i + 1..]))));
                    return out;
                }
            }
            self.stmt(s, &mut out);
            i += 1;
        }
        out
    }

    /// The call of an outline, then what it says to do: return, or go on.
    /// One that throws is a `?` on the call.
    fn outlined(&mut self, call: Expr, o: &Outline) -> Block {
        let in_out = o.in_out(self.cx);
        if !in_out.is_empty() {
            return self.outlined_in_out(call, o, &in_out);
        }
        match &o.throws {
            Some(e) => self.outline_settled(Expr::Op(Op::Try, vec![call]), o, e),
            None => self.outline_exit(call, o),
        }
    }

    /// Acts on `result`, the `Result` of what the outline `o` returns and
    /// the error `e` it can fail with.
    fn outline_settled(&mut self, result: Expr, o: &Outline, e: &Ty) -> Block {
        let value = o.value_ty(self.cx, self.g).unwrap_or(B::Null);
        let error = self.ty(e);
        let (done, ok) = self.binder("done", B::Apply("Ok".into(), vec![value]));
        let (residual, err) = self.binder("residual", B::Apply("Err".into(), vec![error]));
        let go_on = match &o.exit {
            Exit::Finishes if o.results.is_empty() => vec![],
            _ => self.outline_exit(Expr::Local(done).field("value"), o),
        };
        let arm = |l, t, body| Arm {
            pat: Pattern::Bind(l, Some(t)),
            guard: None,
            body,
        };
        let propagate = Expr::Op(Op::FromResidual, vec![Expr::Local(residual)]);
        let mut leave = self.outline_leaves(o);
        leave.push(Stmt::Return(Some(propagate)));
        vec![Stmt::Match(
            result,
            vec![arm(done, ok, go_on), arm(residual, err, leave)],
        )]
    }

    /// What the function drops as it returns where the outline `o` says to.
    fn outline_leaves(&mut self, o: &Outline) -> Block {
        let mut out = vec![];
        for s in &o.leaving {
            self.stmt(s, &mut out);
        }
        out
    }

    /// A binder of BAML type `t`.
    fn binder(&mut self, name: &str, t: B) -> (LocalId, B) {
        self.locals
            .push(Local::new(Some(name.into()), t.clone(), Origin::Binder));
        (self.locals.len() - 1, t)
    }

    /// [`Self::outlined`] for an outline that gives new values of
    /// `in_out`, which follow what it returns: they are written back first,
    /// however it ended. Its error comes beside them, not thrown.
    fn outlined_in_out(
        &mut self,
        call: Expr,
        o: &Outline,
        in_out: &[&crate::outline::Param],
    ) -> Block {
        let mut binds = vec![];
        let settled = if let Some(e) = &o.throws {
            let failed = self.fresh_nullable("error", e);
            binds.push(failed);
            let apart = o.value_apart(self.cx, self.g);
            let (settled, value) = match apart {
                None => ("settled_unit", None),
                Some((t, false)) => ("settled_nullable", Some(self.binder("value", t).0)),
                Some((t, true)) => ("settled", Some(self.binder("value", t).0)),
            };
            binds.extend(value);
            let value_ty = o.value_ty(self.cx, self.g).filter(|_| value.is_some());
            let generics = value_ty.into_iter().chain([self.ty(e)]);
            let locals = std::iter::once(failed).chain(value).map(Expr::Local);
            Some(std_table::rstd(
                self,
                settled,
                generics.collect(),
                locals.collect(),
            ))
        } else {
            let value = o.value_ty(self.cx, self.g).unwrap_or(B::Null);
            binds.push(self.binder("ret", value).0);
            None
        };
        let ret = binds[0];
        let mut out = vec![];
        let mut back = vec![];
        for p in in_out {
            let ty = p.param_ty();
            let new = self.fresh(Some("new".into()), ty.clone(), Origin::Lambda);
            binds.push(new);
            let TyKind::Ref(_, inner, _) = ty.kind() else {
                unreachable!("only a `&mut` comes back changed")
            };
            let at = self.outline_arg(p);
            match self.cx.pointee(inner) {
                crate::writes::Pointee::Struct(r) => {
                    for f in self.struct_fields(&r) {
                        let value = Expr::Local(new).field(&f);
                        back.push(Stmt::Assign(at.clone().field(&f), value));
                    }
                }
                crate::writes::Pointee::List => {
                    back.push(Stmt::Expr(self.write_back(at, Expr::Local(new), inner)));
                }
                // A local of the function's own, which nothing else names.
                _ if p.fields.is_empty() => back.push(Stmt::Set(p.local, Expr::Local(new))),
                _ => back.push(Stmt::Assign(at, Expr::Local(new))),
            }
        }
        out.push(Stmt::LetTuple(binds, call));
        out.extend(back);
        out.extend(match (settled, &o.throws) {
            (Some(result), Some(e)) => self.outline_settled(result, o, e),
            _ if matches!(o.exit, Exit::Finishes) && o.results.is_empty() => vec![],
            _ => self.outline_exit(Expr::Local(ret), o),
        });
        out
    }

    /// Acts on what an outline returned: in a function with a `Result`, the
    /// `Ok` of it.
    fn outline_exit(&mut self, value: Expr, o: &Outline) -> Block {
        let ok = |t: B, x: Expr| match &o.throws {
            Some(_) => Expr::Construct(B::Apply("Ok".into(), vec![t]), vec![("value".into(), x)]),
            None => x,
        };
        let arm = |pat, body| Arm {
            pat,
            guard: None,
            body,
        };
        match &o.exit {
            Exit::Finishes if o.results.is_empty() => vec![Stmt::Expr(value)],
            Exit::Finishes => self.set_locals(value, o),
            Exit::Always(t) => {
                let mut leave = self.outline_leaves(o);
                if leave.is_empty() {
                    return vec![Stmt::Return(Some(ok(self.ty(t), value)))];
                }
                // The value is made before the drops, as in the function.
                let returned = if self.cx.is_unit(t) {
                    leave.insert(0, Stmt::Expr(value));
                    Expr::null()
                } else {
                    let made = self.fresh(Some("returned".into()), t.clone(), Origin::Temp);
                    leave.insert(0, Stmt::Set(made, value));
                    Expr::Local(made)
                };
                leave.push(Stmt::Return(Some(ok(self.ty(t), returned))));
                leave
            }
            Exit::ReturnsUnit => {
                let mut leave = self.outline_leaves(o);
                leave.push(Stmt::Return(
                    o.throws.as_ref().map(|_| ok(B::Null, Expr::null())),
                ));
                let Some(t) = o.results_ty(self.cx, self.g) else {
                    return vec![Stmt::If(value, leave, vec![])];
                };
                let set = Local::new(Some("set".into()), t.clone(), Origin::Binder);
                self.locals.push(set);
                let set = self.locals.len() - 1;
                let go_on = self.set_locals(Expr::Local(set), o);
                let bind = Pattern::Bind(set, Some(t));
                vec![Stmt::Match(
                    value,
                    vec![arm(Pattern::Lit(Lit::Null), leave), arm(bind, go_on)],
                )]
            }
            Exit::Returns(t) => {
                let v = self.fresh(Some("returned".into()), t.clone(), Origin::Binder);
                let t = self.ty(t);
                let returned = ok(t.clone(), Expr::Local(v));
                let mut leave = self.outline_leaves(o);
                leave.push(Stmt::Return(Some(returned)));
                vec![Stmt::Match(
                    value,
                    vec![
                        arm(Pattern::Lit(Lit::Null), vec![]),
                        arm(Pattern::Bind(v, Some(t)), leave),
                    ],
                )]
            }
        }
    }

    /// Gives the locals the outline `o` sets their parts of `value`.
    fn set_locals(&mut self, value: Expr, o: &Outline) -> Block {
        if let [one] = o.results.as_slice() {
            return self.set_local(one, value);
        }
        let news: Vec<LocalId> = o
            .results
            .iter()
            .map(|r| self.fresh(Some("new".into()), r.ty.clone(), Origin::Lambda))
            .collect();
        let mut out = vec![Stmt::LetTuple(news.clone(), value)];
        for (r, new) in o.results.iter().zip(news) {
            out.extend(self.set_local(r, Expr::Local(new)));
        }
        out
    }

    fn outline_arg(&self, p: &crate::outline::Param) -> Expr {
        p.fields.iter().fold(Expr::Local(p.local), |e, (id, f)| {
            e.field(self.cx.field_name(*id, None, *f))
        })
    }

    fn set_local(&mut self, r: &crate::outline::SetLocal, value: Expr) -> Block {
        if r.refilled {
            return vec![Stmt::Expr(self.write_back(
                Expr::Local(r.local),
                value,
                &r.ty,
            ))];
        }
        // See `SetLocal::crossing_ty`.
        let Some((ok, error)) = self.cx.result_args(&r.ty) else {
            return vec![Stmt::Set(r.local, value)];
        };
        let (ok, error) = (ok.clone(), error.clone());
        let e = self.ty(&error);
        if self.cx.is_unit(&ok) {
            let result = std_table::rstd(self, "settled_unit", vec![e], vec![value]);
            return vec![Stmt::Set(r.local, result)];
        }
        let failed = self.fresh_nullable("error", &error);
        let given = self.fresh_nullable("value", &ok);
        let parts = vec![Expr::Local(failed), Expr::Local(given)];
        let result = std_table::rstd(self, "settled", vec![self.ty(&ok), e], parts);
        vec![
            Stmt::LetTuple(vec![failed, given], value),
            Stmt::Set(r.local, result),
        ]
    }

    /// Gives the list `at`, of type `t`, the items of `new`.
    fn write_back(&self, at: Expr, new: Expr, t: &Ty) -> Expr {
        let item = crate::cx::element(self.ty(t));
        std_table::rstd(self, "write_back", vec![item], vec![at, new])
    }

    fn set(&mut self, dest: &Place, mut e: Expr, out: &mut Block) {
        if let Expr::Hole(_, ty @ None, _) = &mut e {
            *ty = Some(self.ty(&dest.ty));
        }
        match dest.kind {
            PlaceKind::Local(id) if self.cx.is_unit(&dest.ty) => {
                let _ = id;
                if is_effectful(&e) {
                    out.push(Stmt::Expr(e));
                }
            }
            PlaceKind::Local(id) => out.push(Stmt::Set(id.index(), e)),
            // A field given another reference, rather than its target written.
            _ if matches!(dest.ty.kind(), TyKind::Ref(..))
                && !matches!(dest.as_projection(), Some((_, ProjectionElem::Deref))) =>
            {
                match self.place(dest) {
                    Expr::Local(l) => out.push(Stmt::Set(l, e)),
                    p => out.push(Stmt::Assign(p, e)),
                }
            }
            _ => {
                let p = self.place(dest);
                self.write(p, e, out);
            }
        }
    }

    fn stmt(&mut self, s: &llbc::Statement, out: &mut Block) {
        let start = out.len();
        // A loop's span can cover the whole function.
        let site = (!matches!(s.kind, llbc::StatementKind::Loop(_))).then(|| s.span.data());
        let outer = self.cx.at.replace(site);
        self.lower_stmt(s, out);
        if matches!(
            s.kind,
            llbc::StatementKind::Assign(..) | llbc::StatementKind::Call { .. }
        ) {
            self.moved(s, out);
        }
        self.cx.at.set(outer);
        out.splice(start..start, std::mem::take(&mut self.prelude));
    }

    /// Whether uses of the reference `l` can name the place `p` it refers to.
    fn can_alias(&self, l: LocalId, t: &Ty, p: &Expr) -> bool {
        self.single_def_temp(l)
            || (self.single_def.contains(&l)
                // A `return` reads the result by its own name.
                && self.locals[l].origin != Origin::Return
                && self.cx.copied_target(t).is_some()
                && self.is_stable(p))
    }

    /// Whether `l` is an iterator the source names that goes over the list
    /// `p`: it is advanced apart from the list, whatever its name.
    fn own_iterator(&self, l: LocalId, p: &Expr) -> bool {
        self.locals[l].name.is_some()
            && !crate::iter::is_collection(self, &self.rty[l])
            && crate::iter::is_collection_place(self, p)
    }

    /// What a std call does, with its writes to places made as `write` does.
    fn written(&mut self, stmts: Vec<Stmt>, out: &mut Block) {
        for s in stmts {
            match s {
                Stmt::Assign(p, e) => self.write(p, e, out),
                s => out.push(s),
            }
        }
    }

    fn lower_stmt(&mut self, s: &llbc::Statement, out: &mut Block) {
        use llbc::StatementKind as K;
        if let K::Assign(p, rv) = &s.kind {
            self.chosen_moved(p, rv, out);
        }
        match &s.kind {
            K::Assign(p, rv) if self.part_moved(p, rv, out) => {}
            K::Assign(p, rv) => {
                if let PlaceKind::Local(id) = p.kind
                    && matches!(**rv, Rvalue::Ref { .. } | Rvalue::RawPtr { .. })
                {
                    let e = self.rvalue(rv, &p.ty);
                    if self.can_alias(id.index(), &p.ty, &e) {
                        if let Rvalue::Ref { place: of, .. } = &**rv
                            && let PlaceKind::Local(of_id) = of.kind
                            && self.aliases.contains_key(&of_id.index())
                        {
                            self.reborrowed.insert(id.index());
                        }
                        self.aliases.insert(id.index(), e);
                    } else {
                        self.set(p, e, out);
                    }
                    return;
                }
                let e = self.rvalue(rv, &p.ty);
                if let (PlaceKind::Local(id), TyKind::Adt(r), Expr::Tuple(xs)) =
                    (&p.kind, p.ty.kind(), &e)
                    && self.single_def_temp(id.index())
                    && r.generics
                        .types
                        .iter()
                        .any(|t| self.cx.copied_target(t).is_some())
                {
                    self.given.insert(id.index(), xs.clone());
                }
                if let PlaceKind::Local(id) = p.kind
                    && let Rvalue::Use(
                        Operand::Copy(from, _) | Operand::Move(from) | Operand::Read(from),
                        _,
                    ) = &**rv
                {
                    let l = id.index();
                    if let Some(target) = self.cx.copied_target(&p.ty)
                        && self.can_alias(l, &p.ty, &e)
                        && self.is_stable(&e)
                    {
                        if !matches!(from.kind, PlaceKind::Local(_))
                            && !crate::writes::is_capture(self.cx, from)
                        {
                            self.held.push((e.clone(), target.clone()));
                        }
                        self.aliases.insert(l, e);
                        return;
                    }
                    if self.single_def_temp(l) {
                        self.copies.insert(l, e.clone());
                    }
                }
                self.set(p, e, out);
                self.flag_cow(p, rv, out);
                self.part_written(p, out);
            }
            K::Call { call, dest, .. }
                if self.part_made(call, dest, out) || self.split_made(call, dest, out) => {}
            K::Call { call, dest, .. } => {
                self.called(call, dest, out);
                self.part_written(dest, out);
                self.parts_lent(&call.args, out);
            }
            K::Switch { data, branches } => out.push(self.switch(data, branches, None)),
            K::Loop(b) => {
                let body = self.block(&b.statements);
                out.push(Stmt::Loop(body));
            }
            K::Break(n) => out.push(Stmt::Break(*n)),
            K::Continue(n) => out.push(Stmt::Continue(*n)),
            K::Return if !self.in_out.is_empty() => {
                let ret = if self.ret_unit {
                    Expr::null()
                } else {
                    Expr::Local(0)
                };
                let news = self.in_out.iter().map(|l| Expr::Local(*l));
                let all = std::iter::once(ret).chain(news).collect();
                out.push(Stmt::Return(Some(Expr::Tuple(all))));
            }
            K::Return if self.returns_companions => {
                let next = self.companions[&0].iter().copied();
                let all = std::iter::once(0).chain(next).map(Expr::Local);
                out.push(Stmt::Return(Some(Expr::Tuple(all.collect()))));
            }
            K::Return => out.push(Stmt::Return((!self.ret_unit).then_some(Expr::Local(0)))),
            K::Panic { call, .. } => {
                let key = match &call.func {
                    FnOperand::Regular(f) => self.cx.callee_key(f),
                    FnOperand::Dynamic(..) => String::new(),
                };
                if key.ends_with("assert_failed") {
                    out.push(Stmt::Expr(Expr::Op(Op::AssertFailed, vec![])));
                } else {
                    let msg = key.rsplit("::").next().unwrap_or("panic").to_string();
                    out.push(Stmt::Expr(Expr::call(
                        "baml.sys.panic",
                        vec![Expr::str(msg)],
                    )));
                }
            }
            K::UndefinedBehavior | K::UnwindTerminate(..) | K::UnwindResume => out.push(
                Stmt::Expr(Expr::call("baml.sys.panic", vec![Expr::str("unreachable")])),
            ),
            K::Assert { assert, .. } => {
                // Checks with a kind are overflow and bounds checks BAML makes itself.
                if assert.check_kind.is_none() {
                    let c = self.operand(&assert.cond);
                    let c = if assert.expected {
                        c
                    } else {
                        Expr::Not(Box::new(c))
                    };
                    let fail = Expr::call("baml.sys.panic", vec![Expr::str("assertion failed")]);
                    out.push(Stmt::If(c, vec![], vec![Stmt::Expr(fail)]));
                }
            }
            K::Drop { .. } if self.emptied.contains(&s.id) => {}
            K::Drop { place, kind, .. } => self.drop_place(place, *kind, out),
            K::SetDiscriminant(..) => out.push(Stmt::Expr(self.cx.hole("SetDiscriminant"))),
            K::InlineAsm { .. } => out.push(Stmt::Expr(self.cx.hole("inline asm"))),
            K::StorageLive(_)
            | K::StorageDead(_)
            | K::PlaceMention(_)
            | K::Borrowck(_)
            | K::DropEmptyBox { .. }
            | K::Nop => {}
        }
    }

    /// Lowers `dest = call`.
    fn called(&mut self, call: &Call, dest: &Place, out: &mut Block) {
        match self.call(call, dest) {
            Mapped::Expr(e) => self.set(dest, e, out),
            Mapped::Stmts(st) => {
                self.written(st, out);
                // A mapping that leaves the result out is for calls whose
                // result nothing uses.
                if !self.cx.is_unit(&dest.ty) && !matches!(dest.ty.kind(), TyKind::Never) {
                    let t = self.ty(&dest.ty);
                    let what = "result of a call mapped to statements".to_owned();
                    self.set(dest, Expr::Hole(what, Some(t), self.cx.at.get()), out);
                }
            }
            Mapped::StmtsThen(st, e) => {
                self.written(st, out);
                if !self.cx.is_unit(&dest.ty) {
                    self.set(dest, e, out);
                }
            }
            Mapped::Drop => {}
            Mapped::Place(st, e) => {
                self.written(st, out);
                // Nothing else assigns to what is mutably borrowed.
                let borrowed = matches!(e, Expr::Local(_))
                    && matches!(dest.ty.kind(), TyKind::Ref(_, _, RefKind::Mut));
                match dest.kind {
                    PlaceKind::Local(id)
                        if self.single_def.contains(&id.index())
                            && self.locals[id.index()].origin != Origin::Return
                            && (borrowed || self.is_stable(&e)) =>
                    {
                        self.aliases.insert(id.index(), e);
                    }
                    _ => self.set(dest, e, out),
                }
            }
            Mapped::Alias(e) => match dest.kind {
                PlaceKind::Local(id)
                    if self.can_alias(id.index(), &dest.ty, &e)
                        && !self.own_iterator(id.index(), &e) =>
                {
                    self.aliases.insert(id.index(), e);
                }
                _ => self.set(dest, e, out),
            },
        }
    }

    pub(crate) fn call(&mut self, call: &Call, dest: &Place) -> Mapped {
        let mut args: Vec<Expr> = call.args.iter().map(|a| self.operand(a)).collect();
        let (before, after) = self.lent_parts(&mut args, &call.args, &dest.ty);
        let mapped = self.mapped_call(call, args, dest);
        if before.is_empty() {
            return mapped;
        }
        let around = |during: Vec<Stmt>| before.into_iter().chain(during).chain(after).collect();
        let (mut during, value) = match mapped {
            Mapped::Expr(e) | Mapped::Alias(e) => (vec![], e),
            Mapped::StmtsThen(stmts, e) | Mapped::Place(stmts, e) => (stmts, e),
            Mapped::Stmts(stmts) => return Mapped::Stmts(around(stmts)),
            Mapped::Drop => return Mapped::Stmts(around(vec![])),
        };
        if self.cx.is_unit(&dest.ty) {
            during.push(Stmt::Expr(value));
            return Mapped::Stmts(around(during));
        }
        let ret = self.fresh(None, dest.ty.clone(), Origin::Temp);
        during.push(Stmt::Set(ret, value));
        Mapped::StmtsThen(around(during), Expr::Local(ret))
    }

    /// Gives a call that takes part of a list, as `&mut xs[a..b]`, a list of
    /// its own in place of it, as BAML has no views of lists: what comes
    /// before the call, which makes that list, and after it, which stores
    /// the items back. The result must not borrow from the part.
    fn lent_parts(
        &mut self,
        args: &mut [Expr],
        operands: &[Operand],
        output: &Ty,
    ) -> (Block, Block) {
        let (mut before, mut after) = (vec![], vec![]);
        // A `&mut str` is a string of its own.
        let is_part = |a: &Expr| matches!(a, Expr::Op(Op::SliceMut, _));
        if !args.iter().any(is_part) || boundary::borrows(output) && self.ty(output) != B::String {
            return (before, after);
        }
        for (arg, operand) in args.iter_mut().zip(operands) {
            let Expr::Op(Op::SliceMut, of) = arg else {
                continue;
            };
            let [list, range, _] = of.as_slice() else {
                unreachable!("a part is of a list, by a range, or a hole");
            };
            let start = range_start(range);
            let part = self.fresh(Some("part".into()), operand.ty().clone(), Origin::User);
            let items = Expr::Op(Op::IndexOf, vec![list.clone(), range.clone()]);
            let store = vec![list.clone(), small(start), Expr::Local(part)];
            before.push(Stmt::Set(part, items));
            after.push(Stmt::Expr(std_table::rstd(
                self,
                "fill_part",
                vec![],
                store,
            )));
            *arg = Expr::Local(part);
        }
        (before, after)
    }

    fn mapped_call(&mut self, call: &Call, mut args: Vec<Expr>, dest: &Place) -> Mapped {
        let f = match &call.func {
            FnOperand::Regular(f) => f,
            FnOperand::Dynamic(op, _) => {
                let fe = self.operand(op);
                let tys: Vec<Ty> = call.args.iter().map(|a| a.ty().clone()).collect();
                return self.value_call(fe, args, &tys, &dest.ty);
            }
        };
        let from = self.cx.conversion_in_into(f);
        let f = from.as_ref().unwrap_or(f);
        let mut arg_tys: Vec<Ty> = call.args.iter().map(|a| a.ty().clone()).collect();
        if arg_tys.iter().any(|t| self.cx.outlives_call(t))
            && !crate::drops::takes_closure(&self.cx.callee_key(f))
        {
            let hole = self.cx.hole("closure that owns a value with a `Drop`");
            return Mapped::Expr(hole);
        }
        if let Some(from_iter) = self.cx.collector(f)
            && let Some(id) = self.cx.local_callee(&from_iter)
        {
            let mut items = crate::std_table::take(&mut args, 0);
            if self.cx.rust_call_ref(&from_iter).is_none() {
                items = crate::iter::coerced(self, items, &arg_tys[0]);
            }
            return Mapped::Expr(self.local_call(id, &from_iter, vec![items]));
        }
        if let Some(mapped) = crate::futures::poll(self, &call.func, &args, &arg_tys) {
            return mapped;
        }
        if let Some(id) = self.cx.local_callee(f) {
            // A handle's `fmt`, which stays in Rust, formats through its accessor.
            if let Some(debug) = self.cx.fmt_method(id)
                && let Some(accessor) = std_table::fmt_accessor(self, &arg_tys[0], debug)
            {
                return Mapped::Expr(std_table::write_formatted(self, accessor, args, &dest.ty));
            }
            if let Some(key) = self.cx.builtin_trait_method(id) {
                return std_table::call(self, &key, args, &arg_tys, &dest.ty, &[]);
            }
            if let Some(at) = crate::location::of_caller(self.cx, id, self.cx.at.get()) {
                return Mapped::Expr(at);
            }
            let d = &self.cx.k.fun_decls[id];
            // A call to a local closure's body: invoke the closure value.
            let receiver = d.signature.inputs.first();
            if receiver
                .and_then(|t| self.cx.adt_of(t))
                .is_some_and(|(a, _)| a == Adt::Closure)
            {
                let callee = args.remove(0);
                let args = match args.pop() {
                    Some(Expr::Tuple(xs)) => xs,
                    Some(Expr::Lit(Lit::Null)) | None => vec![],
                    Some(x) => vec![Expr::Op(Op::Untuple, vec![x])],
                };
                return Mapped::Expr(Expr::Invoke(Box::new(callee), args));
            }
            // A list passed where any iterator goes gives one of its own, but
            // what stays in Rust takes the list.
            let bound = self.cx.rust_call_ref(f).is_some();
            let args: Vec<Expr> = args
                .into_iter()
                .zip(&arg_tys)
                .zip(&d.signature.inputs)
                .map(
                    |((a, t), input)| match self.cx.iterator(input, &d.generics) {
                        Some(Source::Lazy(item)) if !bound => {
                            crate::iter::given(self, a, (t, input), &item, &d.generics)
                        }
                        _ => crate::futures::coerced(self, a.clone(), t, input, &d.generics)
                            .unwrap_or_else(|| copies::kept(self.cx, a, t)),
                    },
                )
                .collect();
            if let Some(imp) = self.cx.hand_written_arg(f) {
                return Mapped::Expr(self.unmapped(imp));
            }
            if self.cx.cloned_arg(f, false).is_some() {
                return Mapped::Expr(self.cx.hole("generic function that clones"));
            }
            let in_out = self.cx.in_out(id);
            let places = args.clone();
            let call = self.local_call(id, f, args);
            if let Some(mapped) = self.companion_call(id, f, &call, dest) {
                return mapped;
            }
            if in_out.is_empty() && arg_tys.len() == 1 {
                let it = places.first();
                let call = crate::iter::marked_next(self, f, it, &arg_tys[0], call);
                return Mapped::Expr(call);
            }
            if self.cx.rust_call_ref(f).is_some() {
                return Mapped::Expr(call);
            }
            if in_out.is_empty() {
                return Mapped::Expr(self.held_as(call, &d.signature.output, &dest.ty));
            }
            let (stmts, ret) = self.in_out_call(call, &in_out, &places, &arg_tys, &dest.ty);
            return Mapped::StmtsThen(stmts, ret);
        }
        let key = crate::names::std_key(self.cx, f);
        if let Some(mapped) = crate::tokio_table::call(self, f, &key, &mut args, &arg_tys, &dest.ty)
        {
            return mapped;
        }
        if let Some(e) = self.trait_call(f, &args, &arg_tys) {
            let in_out = self.declared_in_out(f);
            if in_out.is_empty() {
                return Mapped::Expr(match self.declared_output(f) {
                    Some(declared) => self.held_as(e, &declared, &dest.ty),
                    None => e,
                });
            }
            let (stmts, ret) = self.in_out_call(e, &in_out, &args, &arg_tys, &dest.ty);
            return Mapped::StmtsThen(stmts, ret);
        }
        if let Some(e) = self.text_call(f, &args) {
            return Mapped::Expr(e);
        }
        if let Some(e) = self.io_call(f, &args, &arg_tys) {
            return Mapped::Expr(e);
        }
        if let Some(from) = self.cx.residual_conversion(f) {
            return Mapped::Expr(self.converted_residual(&from, args, &arg_tys[0], &dest.ty));
        }
        self.own_iterators(f, &mut args, &mut arg_tys);
        let targs: Vec<Ty> = f.generics.types.iter().cloned().collect();
        if let Some(imp) = self.cx.hand_written_arg(f)
            && !((key.contains("BTree") || key.starts_with("Entry::")) && self.cx.orders_keys(imp))
        {
            return match self.compared_by(imp, &key, &args, &arg_tys) {
                Some(Expr::Method(list, sort, by)) if self.cx.is_unit(&dest.ty) => {
                    Mapped::Stmts(vec![Stmt::Expr(Expr::Method(list, sort, by))])
                }
                Some(e) => Mapped::Expr(e),
                None => Mapped::Expr(self.unmapped(imp)),
            };
        }
        if let Some(t) = self.cx.cloned_arg(f, true)
            && !std_table::copies_elements(&key)
        {
            let t = self.cx.ty_str(&t);
            return Mapped::Expr(self.cx.hole(format!("std call {key} that clones {t}")));
        }
        if !std_table::is_value_call(&key) {
            for (arg, t) in args.iter_mut().zip(&arg_tys) {
                if self.gives_news(t) {
                    let what = format!("std call {key} of a closure that writes an argument");
                    let hole = Expr::Hole(what, None, self.cx.at.get());
                    let closure = std::mem::replace(arg, Expr::null());
                    *arg = Expr::Op(Op::ResultOnly, vec![closure, hole]);
                }
            }
        }
        std_table::call(self, &key, args, &arg_tys, &dest.ty, &targs)
    }

    /// `call` of a function that returns a value with what is next to it, or
    /// of one kept in Rust, which gives the value alone.
    fn companion_call(
        &mut self,
        id: FunDeclId,
        f: &FnPtr,
        call: &Expr,
        dest: &Place,
    ) -> Option<Mapped> {
        let wanted = match dest.kind {
            PlaceKind::Local(l) => self.companions.get(&l.index()).cloned(),
            _ => None,
        };
        let given = self.cx.companions(id);
        if given.is_empty() || self.cx.rust_call_ref(f).is_some() {
            let [flag] = wanted?[..] else {
                return None;
            };
            let hole = Expr::Hole(
                "whether a `Cow` Rust gives is `Owned`".into(),
                Some(B::Bool),
                self.cx.at.get(),
            );
            return Some(Mapped::StmtsThen(vec![Stmt::Set(flag, hole)], call.clone()));
        }
        let ret = self.fresh(Some("ret".into()), dest.ty.clone(), Origin::Binder);
        let mut all = vec![ret];
        let mut sets = vec![];
        for i in 0..given.len() {
            let to = wanted.as_ref().map(|w| w[i]);
            let like = to.map_or_else(|| dest.ty.clone(), |l| self.rty[l].clone());
            let name = to.and_then(|l| self.locals[l].name.clone());
            let l = self.fresh(name, like, Origin::Binder);
            all.push(l);
            sets.extend(to.map(|to| Stmt::Set(to, Expr::Local(l))));
        }
        sets.insert(0, Stmt::LetTuple(all, call.clone()));
        Some(Mapped::StmtsThen(sets, Expr::Local(ret)))
    }

    /// Whether `t` is a closure that returns new values of its arguments.
    fn gives_news(&self, t: &Ty) -> bool {
        let Some((Adt::Closure, r)) = self.cx.adt_of(t) else {
            return false;
        };
        let TypeSource::Closure { info } = &self.cx.k.type_decls[r.id].src else {
            unreachable!()
        };
        let mut inputs = info.signature.skip_binder.inputs.iter();
        inputs.any(|t| self.cx.copied_target(t).is_some())
    }

    /// A call of the function value `f`; see `Cx::fn_value_ty`.
    pub(crate) fn value_call(
        &mut self,
        f: Expr,
        mut args: Vec<Expr>,
        tys: &[Ty],
        output: &Ty,
    ) -> Mapped {
        let in_out: Vec<usize> = (0..tys.len())
            .filter(|i| self.cx.copied_target(&tys[*i]).is_some())
            .collect();
        if in_out.is_empty() {
            return Mapped::Expr(Expr::Invoke(Box::new(f), args));
        }
        if let [Expr::Op(Op::Untuple, of)] = args.as_slice()
            && let [Expr::Local(tuple)] = of.as_slice()
            && let Some(given) = self.given.get(tuple)
        {
            args.clone_from(given);
        }
        if args.len() != tys.len() {
            let what = "function value that writes an argument, called with a tuple";
            return Mapped::Expr(self.cx.hole(what));
        }
        let call = Expr::Invoke(Box::new(f), args.clone());
        let (stmts, ret) = self.in_out_call(call, &in_out, &args, tys, output);
        Mapped::StmtsThen(stmts, ret)
    }

    /// For a call that would compare or hash through `imp`, which BAML's own
    /// operations don't call.
    fn unmapped(&self, imp: TraitImplId) -> Expr {
        let name = self.cx.key(&self.cx.k.trait_impls[imp].item_meta.name);
        self.cx.hole(format!("call that relies on {name}"))
    }

    /// Has each argument of the std call `f` that it would iterate through an
    /// impl of the crate's own be what that gives.
    fn own_iterators(&mut self, f: &FnPtr, args: &mut [Expr], tys: &mut [Ty]) {
        for proof in &f.generics.trait_refs {
            let proof = &proof.0.skip_binder;
            let trait_of = &proof.trait_decl_ref;
            let charon_lib::ast::TraitRefKind::TraitImpl(of) = &proof.kind else {
                continue;
            };
            let imp = &self.cx.k.trait_impls[of.id];
            if !imp.item_meta.is_local
                || !imp.generics.types.is_empty()
                || self.cx.item_key(trait_of.id) != "core::iter::traits::collect::IntoIterator"
            {
                continue;
            }
            let Some(from) = trait_of.generics.types.iter().next() else {
                continue;
            };
            let (Some(at), Some(into)) = (
                tys.iter().position(|t| t == from),
                imp.methods.iter().next().map(|m| m.skip_binder.id),
            ) else {
                continue;
            };
            let into_ref = FnPtr::new(FnPtrKind::Fun(into), GenericArgs::empty());
            args[at] = self.local_call(into, &into_ref, vec![args[at].clone()]);
            tys[at] = self.cx.k.fun_decls[into].signature.output.clone();
        }
    }

    /// The std call `key`, one that compares with `imp`, as a call of the
    /// method the impl has.
    fn compared_by(
        &mut self,
        imp: TraitImplId,
        key: &str,
        args: &[Expr],
        tys: &[Ty],
    ) -> Option<Expr> {
        let named = |method: &str| {
            key.starts_with("PartialEq ") && key.ends_with(method)
                || key == format!("PartialEq{method}")
        };
        if named("::eq") || named("::ne") {
            let (x, y) = (args[0].clone(), args[1].clone());
            let equal = crate::equality::test(self, x, y, &tys[0], &tys[1])?;
            return Some(if named("::ne") {
                Expr::Not(Box::new(equal))
            } else {
                equal
            });
        }
        if key == "[T]::contains" {
            let item = match std_table::peeled(&tys[0]).kind() {
                TyKind::Array(t, ..) | TyKind::Slice(t, _) => t.clone(),
                _ => return None,
            };
            let name = Some("x".to_owned());
            let x = self.fresh(name, std_table::peeled(&item).clone(), Origin::Lambda);
            let wanted = args[1].clone();
            // The item wanted is given by reference.
            let wanted_ty = match tys[1].kind() {
                TyKind::Ref(_, t, _) => t,
                _ => &tys[1],
            };
            let same = crate::equality::test(self, Expr::Local(x), wanted, &item, wanted_ty)?;
            let same = Expr::Lambda(vec![x], B::Bool, vec![Stmt::Tail(same)]);
            return Some(args[0].clone().method("some", vec![same]));
        }
        let compares = key.starts_with("Ord ")
            || key.starts_with("PartialOrd ")
            || key.starts_with("Ord::")
            || key.starts_with("PartialOrd::");
        if compares
            && let TyKind::Adt(r) = std_table::peeled(&tys[0]).kind()
            && self.cx.adt(r) == Adt::Tuple
        {
            let (x, y) = (args[0].clone(), args[1].clone());
            let test = match key.rsplit("::").next()? {
                "cmp" | "partial_cmp" => None,
                "lt" => Some("is_lt"),
                "le" => Some("is_le"),
                "gt" => Some("is_gt"),
                "ge" => Some("is_ge"),
                _ => return None,
            };
            let order = crate::equality::order(self, x, y, &tys[0])?;
            return Some(match test {
                Some(test) => std_table::rstd(self, test, vec![], vec![order]),
                None => order,
            });
        }
        let method = self.cx.k.trait_impls[imp].methods.iter().next()?;
        let id = method.skip_binder.id;
        if crate::boundary::is_generic(self.cx, id) {
            return None;
        }
        let f = FnPtr::new(FnPtrKind::Fun(id), GenericArgs::empty());
        let t = self.cx.k.fun_decls[id].signature.inputs.first()?.clone();
        let compare = |l: &mut Self, args: Vec<Expr>| l.local_call(id, &f, args);
        let test = |l: &mut Self, name: &str| {
            let order = compare(l, args.to_vec());
            std_table::rstd(l, name, vec![], vec![order])
        };
        Some(match key {
            "PartialOrd::lt" => test(self, "is_lt"),
            "PartialOrd::le" => test(self, "is_le"),
            "PartialOrd::gt" => test(self, "is_gt"),
            "PartialOrd::ge" => test(self, "is_ge"),
            "Ord::max" | "Ord::min" | "core::cmp::max" | "core::cmp::min" => {
                let a = self.fresh(Some("a".into()), t.clone(), Origin::Lambda);
                let b = self.fresh(Some("b".into()), t.clone(), Origin::Lambda);
                let both = || vec![Expr::Local(a), Expr::Local(b)];
                let order = compare(self, both());
                let pick = if key.ends_with("max") {
                    "later"
                } else {
                    "earlier"
                };
                let item = self.ty(&t);
                let picked =
                    std_table::rstd(self, pick, vec![item], [both(), vec![order]].concat());
                Expr::Block(vec![
                    Stmt::Let(a, None, args[0].clone()),
                    Stmt::Let(b, None, args[1].clone()),
                    Stmt::Tail(picked),
                ])
            }
            "[T]::binary_search" if std_table::peeled(&tys[1]) == std_table::peeled(&t) => {
                let x = self.fresh(Some("x".into()), t.clone(), Origin::Lambda);
                let order = compare(self, vec![Expr::Local(x), args[1].clone()]);
                let result = B::Named("baml.ops.Ordering".into());
                let cmp = Expr::Lambda(vec![x], result, vec![Stmt::Tail(order)]);
                let item = self.ty(&t);
                let found = vec![args[0].clone(), cmp];
                std_table::rstd(self, "list_binary_search_by", vec![item], found)
            }
            "[T]::sort" | "[T]::sort_unstable" => {
                let a = self.fresh(Some("a".into()), t.clone(), Origin::Lambda);
                let b = self.fresh(Some("b".into()), t, Origin::Lambda);
                let order = compare(self, vec![Expr::Local(a), Expr::Local(b)]);
                let result = B::Named("baml.ops.Ordering".into());
                let by = Expr::Lambda(vec![a, b], result, vec![Stmt::Tail(order)]);
                args[0].clone().method("sort_by", vec![by])
            }
            _ => return None,
        })
    }

    /// The `Result` a `?` returns for `residual`: the same one, or one with
    /// the error that `from` converts it to.
    fn converted_residual(
        &mut self,
        from: &FnPtr,
        mut residual: Vec<Expr>,
        source: &Ty,
        dest: &Ty,
    ) -> Expr {
        let key = crate::names::std_key(self.cx, from);
        if key == "From for T::from" {
            return Expr::Op(Op::FromResidual, residual);
        }
        let error = |t: &Ty| match t.kind() {
            TyKind::Adt(r) => r.generics.types.get(TypeVarId::new(1)).cloned(),
            _ => None,
        };
        let (Some(source), Some(target)) = (error(source), error(dest)) else {
            return self.cx.hole("`?` on a type other than `Result`");
        };
        let args = vec![residual.remove(0).field("error")];
        let converted = if let Some(id) = self.cx.local_callee(from) {
            self.local_call(id, from, args)
        } else if let Some(e) = self.trait_call(from, &args, std::slice::from_ref(&source)) {
            e
        } else {
            match std_table::call(self, &key, args, &[source], &target, &[]) {
                Mapped::Expr(e) | Mapped::Alias(e) => e,
                _ => self.cx.hole(format!("std call {key}")),
            }
        };
        Expr::Construct(
            B::Apply("Err".into(), vec![self.ty(&target)]),
            vec![("error".into(), converted)],
        )
    }

    /// What a cast from `src` to `to` makes a trait object of, one that
    /// `is_dyn` holds for.
    fn erased(
        &self,
        src: &Ty,
        to: &Ty,
        is_dyn: fn(&Cx, &charon_lib::ast::DynPredicate) -> bool,
    ) -> Option<Ty> {
        fn object(cx: &Cx, t: &Ty) -> Ty {
            match t.kind() {
                TyKind::Ref(_, t, _) => object(cx, t),
                TyKind::Adt(r) if cx.adt(r) == Adt::Box => {
                    object(cx, &r.generics.types[TypeVarId::new(0)])
                }
                _ => t.clone(),
            }
        }
        let of = |t: &Ty| matches!(t.kind(), TyKind::DynTrait(p) if is_dyn(self.cx, p));
        let (src, to) = (object(self.cx, src), object(self.cx, to));
        (of(&to) && !of(&src)).then_some(src)
    }

    /// A call to a local function, with explicit type arguments when a type
    /// parameter does not occur in its parameters, so BAML can't infer it.
    pub(crate) fn local_call(&mut self, id: FunDeclId, f: &FnPtr, mut args: Vec<Expr>) -> Expr {
        if let Some(name) = self.cx.rust_call_ref(f) {
            return self.rust_call(name, f, args);
        }
        let path = vec![self.cx.fn_ref(id)];
        let d = &self.cx.k.fun_decls[id];
        let Some((_, given)) = crate::inst::callee(self.cx, f) else {
            return Expr::Call(path, args);
        };
        if d.generics.types.is_empty() || given.types.len() != d.generics.types.len() {
            return Expr::Call(path, args);
        }
        let wrapped = self.stand_ins(
            &d.generics,
            (&d.signature.inputs, &d.signature.output),
            &given,
            |_| true,
            &mut args,
        );
        let params = self.cx.fn_type_params(&d.generics, 0);
        let mut inferable = std::collections::BTreeSet::new();
        for t in &d.signature.inputs {
            // An argument that is an empty list says nothing about its type.
            let list = matches!(t.kind(), TyKind::TypeVar(v)
                if matches!(self.ty(&given.types[crate::iter::var(*v)]), B::Array(_)));
            if !list {
                crate::cx::inferable_vars(&self.cx.ty(t, &d.generics), &mut inferable);
            }
        }
        if params.iter().all(|p| inferable.contains(&p.name)) {
            return Expr::Call(path, args);
        }
        let tys = given
            .types
            .iter_enumerated()
            .filter_map(|(id, t)| {
                let with = wrapped.get(&id).cloned();
                with.or_else(|| self.cx.type_arg(id, &d.generics, t, self.g))
            })
            .collect();
        Expr::Invoke(
            Box::new(Expr::TypeArgs(Box::new(Expr::Path(path)), tys)),
            args,
        )
    }

    /// A call to a `rust function`. Each `&mut` argument that crosses by
    /// copy gets its new contents back in place, as the Rust callee would
    /// have left them:
    /// `{ let a = arg; let (r, a2) = f(a); rstd.write_back(a, a2); r }`.
    fn rust_call(&mut self, name: String, f: &FnPtr, args: Vec<Expr>) -> Expr {
        let Some(inst) = crate::inst::fn_call(self.cx, f) else {
            return Expr::Call(vec![name], args);
        };
        let d = &self.cx.k.fun_decls[inst.id];
        let sig = crate::boundary::signature(self.cx, d, &inst);
        let call = self.bound_call(name, d, &inst, &sig, args);
        // The binding of an `async fn` runs when its future is awaited.
        let rust = crate::boundary::rust_signature(self.cx, d, &inst);
        if self.cx.awaited(d, &rust).is_none() {
            return call;
        }
        let (output, result) = (self.ty(&sig.output), self.cx.ret_ty(&sig.output, self.g));
        let whole = match result {
            B::Void => vec![Stmt::Expr(call)],
            _ => vec![Stmt::Tail(call)],
        };
        self.cx.need(crate::cx::Support::Futures);
        let whole = Expr::Lambda(vec![], result, whole);
        std_table::rstd(self, "future", vec![output], vec![whole])
    }

    /// The call of the `rust function` `name`, which is the use `inst` of
    /// `d` with the signature `sig`.
    fn bound_call(
        &mut self,
        name: String,
        d: &charon_lib::ast::FunDecl,
        inst: &crate::inst::FnInst,
        sig: &FunSig,
        args: Vec<Expr>,
    ) -> Expr {
        let handed_back = crate::boundary::returned_param(self.cx, d, inst);
        let in_out = self.cx.in_out_params(sig);
        let apart = self.cx.apart(d, sig);
        if !in_out.is_empty() || apart.is_some() {
            return self.refilling_call(name, args, &in_out, handed_back, sig, apart);
        }
        if let Some(i) = handed_back {
            return self.handed_back(Expr::Call(vec![name], args), i, sig);
        }
        let call = Expr::Call(vec![name], args);
        let Some((ok, error)) = self.cx.transposed(&sig.output) else {
            return call;
        };
        let (ok, error) = (self.ty(ok), self.ty(error));
        let attempt = Expr::Lambda(
            vec![],
            B::Optional(Box::new(ok.clone())),
            vec![Stmt::Tail(call)],
        );
        std_table::rstd(self, "transposed", vec![ok, error], vec![attempt])
    }

    /// A call that also returns the new contents of its arguments `in_out`,
    /// and returns the argument `handed_back`. Its `Result` comes as `apart`
    /// has it; see [`Cx::apart`].
    fn refilling_call(
        &mut self,
        name: String,
        mut args: Vec<Expr>,
        in_out: &[usize],
        handed_back: Option<usize>,
        sig: &FunSig,
        apart: Option<(&Ty, &Ty, Apart)>,
    ) -> Expr {
        let mut block = vec![];
        let mut outs = vec![];
        let mut given = None;
        for i in 0..args.len() {
            if !in_out.contains(&i) && handed_back != Some(i) {
                continue;
            }
            let a = self.fresh(Some("arg".into()), sig.inputs[i].clone(), Origin::Lambda);
            let arg = std::mem::replace(&mut args[i], Expr::Local(a));
            block.push(Stmt::Let(a, None, arg));
            if handed_back == Some(i) {
                given = Some((a, sig.inputs[i].clone()));
            }
            if !in_out.contains(&i) {
                continue;
            }
            let new = self.fresh(Some("new".into()), sig.inputs[i].clone(), Origin::Lambda);
            outs.push((i, a, new));
        }
        let result = apart.map(|(ok, error, _)| (ok.clone(), error.clone()));
        let mut binds = vec![];
        let ret = if let Some((ok, error, how)) = apart {
            let failed = self.fresh_nullable("error", error);
            binds.push(failed);
            let error = self.ty(error);
            let (settled, value) = match how {
                Apart::Unit => ("settled_unit", None),
                Apart::Nullable => {
                    let value = self.fresh(Some("value".into()), ok.clone(), Origin::Lambda);
                    ("settled_nullable", Some(value))
                }
                Apart::Value => ("settled", Some(self.fresh_nullable("value", ok))),
                Apart::Inner => ("settled_option", Some(self.fresh_nullable("value", ok))),
            };
            binds.extend(value);
            let generics = value.map(|_| self.ty(ok)).into_iter().chain([error]);
            let locals = std::iter::once(failed).chain(value).map(Expr::Local);
            std_table::rstd(self, settled, generics.collect(), locals.collect())
        } else {
            let ret = self.fresh(Some("ret".into()), sig.output.clone(), Origin::Lambda);
            binds.push(ret);
            Expr::Local(ret)
        };
        binds.extend(outs.iter().map(|(_, _, new)| *new));
        let call = Expr::Call(vec![name], args);
        block.push(match binds[..] {
            [one] => Stmt::Let(one, None, call),
            _ => Stmt::LetTuple(binds, call),
        });
        for &(i, a, new) in &outs {
            let target = match sig.inputs[i].kind() {
                TyKind::Ref(_, inner, _) => self.cx.pointee(inner),
                _ => unreachable!("only a `&mut` comes back changed"),
            };
            if let crate::writes::Pointee::Struct(r) = target {
                for f in self.struct_fields(&r) {
                    let value = Expr::Local(new).field(&f);
                    block.push(Stmt::Assign(Expr::Local(a).field(&f), value));
                }
            } else {
                let back = self.write_back(Expr::Local(a), Expr::Local(new), &sig.inputs[i]);
                block.push(Stmt::Expr(back));
            }
        }
        let ret = match (given, result) {
            (None, _) => ret,
            (Some((given, _)), None) => Expr::Local(given),
            (Some((given, t)), Some((_, error))) => {
                let (value, error) = (self.ty(&t), self.ty(&error));
                let none = self.fresh(Some("none".into()), Ty::mk_unit(), Origin::Lambda);
                let give = Expr::Lambda(
                    vec![none],
                    value.clone(),
                    vec![Stmt::Tail(Expr::Local(given))],
                );
                std_table::rstd(
                    self,
                    "result_map",
                    vec![B::Null, error, value],
                    vec![ret, give],
                )
            }
        };
        block.push(Stmt::Tail(ret));
        Expr::Block(block)
    }

    /// A local for a `t` or `null`.
    fn fresh_nullable(&mut self, name: &str, t: &Ty) -> LocalId {
        let l = self.fresh(Some(name.into()), t.clone(), Origin::Lambda);
        let t = self.locals[l].ty.clone();
        self.locals[l].ty = B::Optional(Box::new(t));
        l
    }

    /// A call that returns its argument `i`:
    /// `{ let a = arg; f(a); a }`, or `result_map(f(a), (_) -> a)` when `f`
    /// returns a `Result`.
    fn handed_back(&mut self, call: Expr, i: usize, sig: &FunSig) -> Expr {
        let Expr::Call(path, mut args) = call else {
            unreachable!("a `rust function` is called by name")
        };
        let mut block = vec![];
        let given = if let Expr::Local(given) = args[i] {
            given
        } else {
            let given = self.fresh(Some("given".into()), sig.inputs[i].clone(), Origin::Lambda);
            let arg = std::mem::replace(&mut args[i], Expr::Local(given));
            block.push(Stmt::Let(given, None, arg));
            given
        };
        let call = Expr::Call(path, args);
        if let TyKind::Adt(r) = sig.output.kind()
            && let Some(error) = r.generics.types.get(TypeVarId::new(1))
        {
            let (value, error) = (self.ty(&sig.inputs[i]), self.ty(error));
            let none = self.fresh(Some("none".into()), Ty::mk_unit(), Origin::Lambda);
            let give = Expr::Lambda(
                vec![none],
                value.clone(),
                vec![Stmt::Tail(Expr::Local(given))],
            );
            let types = vec![B::Null, error, value];
            let mapped = std_table::rstd(self, "result_map", types, vec![call, give]);
            block.push(Stmt::Tail(mapped));
        } else {
            block.push(Stmt::Expr(call));
            block.push(Stmt::Tail(Expr::Local(given)));
        }
        Expr::Block(block)
    }

    /// A call of a method that `fmt::Write` itself defines, on a type of the
    /// crate: it writes the text with the type's own `write_str`.
    fn text_call(&mut self, f: &FnPtr, args: &[Expr]) -> Option<Expr> {
        let write = self.cx.to_copy(crate::specialize::text_writer(self.cx, f)?);
        let (id, _) = crate::inst::callee(self.cx, &write)?;
        if !self.cx.in_out(id).is_empty() {
            return Some(self.cx.hole("`write_str` that takes a `&mut` BAML copies"));
        }
        Some(self.local_call(id, &write, args.to_vec()))
    }

    /// A call of a method of `io::Write`, on any writer.
    fn io_call(&mut self, f: &FnPtr, args: &[Expr], arg_tys: &[Ty]) -> Option<Expr> {
        let (tid, name) = match &*f.kind {
            FnPtrKind::Trait(tref, mid) => {
                let decl = self.cx.k.trait_decls.get(tref.trait_decl_ref.id)?;
                (
                    decl.def_id,
                    decl.methods.get(*mid)?.skip_binder.name.to_string(),
                )
            }
            FnPtrKind::Fun(id) => match &self.cx.k.fun_decls.get(*id)?.src {
                FunSource::TraitImpl { trait_ref, .. }
                | FunSource::TraitDefault { trait_ref, .. } => (trait_ref.id, self.cx.short(*id)),
                _ => return None,
            },
        };
        if !self.cx.io_trait(tid)?.methods.contains(&name.as_str()) {
            return None;
        }
        if self.ty(arg_tys.first()?) == B::Unknown {
            return Some(
                self.cx
                    .hole(format!("`{name}` of a reader or writer BAML can't hold")),
            );
        }
        self.cx.need(Support::Std);
        let (recv, args) = args.split_first()?;
        let recv = match self.writer_by_hand(f, recv) {
            Some(writer) => writer,
            None => recv.clone(),
        };
        Some(recv.method(&name, args.to_vec()))
    }

    /// `recv` as an object with the methods of `Write`, where its type
    /// implements no interface: an enum, a union of classes, or a class that
    /// has one as an argument.
    fn writer_by_hand(&mut self, f: &FnPtr, recv: &Expr) -> Option<Expr> {
        let mut parts = vec![];
        for f in crate::specialize::writer_methods(self.cx, f)? {
            let f = self.cx.to_copy(f);
            let (id, args) = crate::inst::callee(self.cx, &f)?;
            let name = self.cx.short(id);
            let sig = self.cx.k.fun_decls[id].signature.clone();
            let sig = crate::inst::try_instantiate(sig, &args);
            let Some(sig) = sig.filter(|_| self.cx.in_out(id).is_empty()) else {
                return Some(
                    self.cx
                        .hole(format!("writer whose own `{name}` can't be called")),
                );
            };
            let params: Vec<LocalId> = sig.inputs[1..]
                .iter()
                .map(|t| self.fresh(Some("buf".into()), t.clone(), Origin::Lambda))
                .collect();
            let given = std::iter::once(recv.clone())
                .chain(params.iter().map(|l| Expr::Local(*l)))
                .collect();
            let call = self.local_call(id, &f, given);
            let result = self.ty(&sig.output);
            parts.push((
                format!("{name}_with"),
                Expr::Lambda(params, result, vec![Stmt::Tail(call)]),
            ));
        }
        Some(Expr::Construct(B::Named("root.rstd.WriteBy".into()), parts))
    }

    /// The arguments whose new values the trait method `f` returns.
    fn declared_in_out(&self, f: &FnPtr) -> Vec<usize> {
        let FnPtrKind::Trait(tref, mid) = &*f.kind else {
            return vec![];
        };
        let methods = &self.cx.k.trait_decls[tref.trait_decl_ref.id].methods;
        (methods.get(*mid)).map_or(vec![], |m| {
            self.cx.declared_in_out(&m.skip_binder.signature)
        })
    }

    /// What the trait method `f` is declared to give.
    fn declared_output(&self, f: &FnPtr) -> Option<Ty> {
        let FnPtrKind::Trait(tref, mid) = &*f.kind else {
            return None;
        };
        let methods = &self.cx.k.trait_decls[tref.trait_decl_ref.id].methods;
        Some(methods.get(*mid)?.skip_binder.signature.output.clone())
    }

    /// A method of a local trait called through a clause: `x.m(..)` when it
    /// takes `self`, `T.m(..)` otherwise.
    fn trait_call(&mut self, f: &FnPtr, args: &[Expr], tys: &[Ty]) -> Option<Expr> {
        let FnPtrKind::Trait(tref, mid) = &*f.kind else {
            return None;
        };
        let tid = tref.trait_decl_ref.id;
        if !self.cx.is_local_trait(tid) {
            return None;
        }
        let method = self.cx.k.trait_decls[tid].methods.get(*mid)?;
        let m = &method.skip_binder;
        let name = m.name.to_string();
        let mut args = args.to_vec();
        // As in a call of a function, a list gives an iterator of its own.
        for ((a, t), input) in args.iter_mut().zip(tys).zip(&m.signature.inputs) {
            if let TyKind::TypeVar(DeBruijnVar::Bound(_, id)) = input.kind()
                && self.cx.bound_item(*id, &method.params).is_some()
            {
                *a = crate::iter::coerced(self, a.clone(), t);
            }
        }
        let wrapped = self.stand_ins(
            &method.params,
            (&m.signature.inputs, &m.signature.output),
            &f.generics,
            |v| matches!(v, DeBruijnVar::Bound(..)),
            &mut args,
        );
        // The method's own type parameters, spelled out when no argument fixes them.
        let mut used = std::collections::BTreeSet::new();
        for t in &m.signature.inputs {
            t.visit_once(|v: &TypeDbVar| {
                if let DeBruijnVar::Bound(_, id) = v {
                    used.insert(*id);
                }
            });
        }
        let targs: Vec<B> = if f.generics.types.indices().all(|i| used.contains(&i)) {
            vec![]
        } else {
            f.generics
                .types
                .iter_enumerated()
                .filter_map(|(id, t)| {
                    let with = wrapped.get(&id).cloned();
                    with.or_else(|| self.cx.type_arg(id, &method.params, t, self.g))
                })
                .collect()
        };
        let with_targs = |callee: Expr, args: Vec<Expr>| {
            if targs.is_empty() {
                None
            } else {
                Some(Expr::Invoke(
                    Box::new(Expr::TypeArgs(Box::new(callee), targs.clone())),
                    args,
                ))
            }
        };
        if crate::cx::takes_self(&m.signature) {
            let recv = args.remove(0);
            return Some(
                with_targs(recv.clone().field(&name), args.clone()).unwrap_or(Expr::Method(
                    Box::new(recv),
                    name,
                    args,
                )),
            );
        }
        let self_ty = tref.trait_decl_ref.generics.types.get(TypeVarId::new(0))?;
        let B::Named(t) = self.ty(self_ty) else {
            return None;
        };
        let path = vec![t, name];
        Some(with_targs(Expr::Path(path.clone()), args.clone()).unwrap_or(Expr::Call(path, args)))
    }

    fn switch(
        &mut self,
        data: &SwitchData,
        branches: &IndexVec<BranchId, llbc::Block>,
        rest: Option<(usize, &[llbc::Statement])>,
    ) -> Stmt {
        let lower_branch = |this: &mut Self, j: usize| -> Block {
            let mut out = this.block(&branches[BranchId::new(j)].statements);
            if let Some((live, rest)) = rest
                && live == j
            {
                out.extend(this.block(rest));
            }
            out
        };
        // Group the cases by target branch, keeping first-seen order.
        let mut groups: Vec<(Vec<&ConstantExpr>, usize)> = vec![];
        for (k, b) in &data.branches {
            match groups.iter_mut().find(|(_, bb)| *bb == b.index()) {
                Some(g) => g.0.push(k),
                None => groups.push((vec![k], b.index())),
            }
        }
        let fallback = data.fallback.map(charon_lib::ast::BranchId::index);
        match &data.scrutinee {
            SwitchScrutinee::Value(op)
                if matches!(op.ty().kind(), TyKind::Scalar(ScalarTy::Bool)) =>
            {
                let c = self.operand(op);
                let target = |v: bool| {
                    groups
                        .iter()
                        .find(|(ks, _)| {
                            ks.iter()
                                .any(|k| matches!(k.kind(), ConstantExprKind::Bool(b) if *b == v))
                        })
                        .map(|g| g.1)
                        .or(fallback)
                        .unwrap()
                };
                let then = lower_branch(self, target(true));
                let els = lower_branch(self, target(false));
                Stmt::If(c, then, els)
            }
            SwitchScrutinee::Value(op) => {
                let c = self.operand(op);
                let mut arms = vec![];
                for (ks, b) in groups {
                    let mut pats: Vec<Pattern> = ks
                        .iter()
                        .map(|k| match self.constant(k) {
                            Expr::Lit(l) => Pattern::Lit(l),
                            e => Pattern::Lit(Lit::Str(format!("{e:?}"))),
                        })
                        .collect();
                    let pat = if pats.len() == 1 {
                        pats.remove(0)
                    } else {
                        Pattern::Or(pats)
                    };
                    arms.push(Arm {
                        pat,
                        guard: None,
                        body: lower_branch(self, b),
                    });
                }
                if let Some(fb) = fallback {
                    arms.push(Arm {
                        pat: Pattern::Wild,
                        guard: None,
                        body: lower_branch(self, fb),
                    });
                }
                Stmt::Match(c, arms)
            }
            SwitchScrutinee::Discriminant(place) => {
                let mut cases = vec![];
                for (ks, b) in groups {
                    let mut vs = vec![];
                    for k in ks {
                        let ConstantExprKind::Discriminant(_, v) = k.kind() else {
                            return Stmt::Expr(self.cx.hole("switch on a raw discriminant value"));
                        };
                        vs.push(*v);
                    }
                    cases.push((vs, b));
                }
                self.match_variants(place, &cases, fallback, &lower_branch)
            }
        }
    }

    fn match_variants(
        &mut self,
        place: &Place,
        cases: &[(Vec<VariantId>, usize)],
        fallback: Option<usize>,
        lower_branch: &dyn Fn(&mut Self, usize) -> Block,
    ) -> Stmt {
        let scrut = self.place(place);
        // A handle enum is matched on its variant's index; the arms read its
        // fields through accessors.
        if let TyKind::Adt(r) = place.ty.kind()
            && let Some(tag) = self.cx.accessor(r, &Access::Tag)
        {
            let index = |v: &VariantId| Pattern::Lit(Lit::Int(v.index() as i128));
            let mut arms: Vec<Arm> = cases
                .iter()
                .map(|(vs, b)| Arm {
                    pat: match vs.as_slice() {
                        [v] => index(v),
                        _ => Pattern::Or(vs.iter().map(index).collect()),
                    },
                    guard: None,
                    body: lower_branch(self, *b),
                })
                .collect();
            if let Some(fb) = fallback {
                arms.push(Arm {
                    pat: Pattern::Wild,
                    guard: None,
                    body: lower_branch(self, fb),
                });
            } else if let Some(last) = arms.last_mut() {
                // The tag is an `int`; the arms cover every variant.
                last.pat = Pattern::Wild;
            }
            return Stmt::Match(Expr::Call(vec![tag], vec![scrut]), arms);
        }
        let Some((adt, r)) = self.cx.adt_of(&place.ty) else {
            return Stmt::Expr(self.cx.hole("match on a non-ADT"));
        };
        if is_cow(&adt) {
            let branch = |l: &mut Self, v: usize| {
                let named = cases.iter().find(|(vs, _)| vs.contains(&VariantId::new(v)));
                let b = named.map(|(_, b)| *b).or(fallback);
                b.map_or_else(Vec::new, |b| lower_branch(l, b))
            };
            let (borrowed, owned) = (branch(self, 0), branch(self, 1));
            let flag = match place.kind {
                PlaceKind::Local(l) => self.companions.get(&l.index()).and_then(|c| c.first()),
                _ => None,
            };
            let what = || "match on a `Cow` whose arms differ".into();
            let differ = flag.map_or_else(
                || Expr::Hole(what(), Some(B::Bool), self.cx.at.get()),
                |l| Expr::Local(*l),
            );
            return Stmt::If(Expr::Op(Op::IsOwned, vec![scrut, differ]), owned, borrowed);
        }
        if let Adt::Foreign(n) = &adt
            && !matches!(
                crate::cx::foreign_ty(n),
                Some(crate::cx::Foreign::Is(B::String | B::Named(_)))
            )
        {
            return Stmt::Expr(self.cx.hole(format!("match on {n}")));
        }
        let scrut_local = match &scrut {
            Expr::Local(l) if self.locals[*l].name.is_some() => Some(*l),
            _ => None,
        };
        let mut arms = vec![];
        for (vs, b) in cases {
            let (pat, binder) = if vs.len() > 1 {
                (
                    {
                        let pats = vs.iter().map(|v| self.variant_pattern(&r, &adt, *v));
                        let pats: Vec<Pattern> = pats.collect();
                        if pats.contains(&Pattern::Wild) {
                            Pattern::Wild
                        } else {
                            Pattern::Or(pats)
                        }
                    },
                    None,
                )
            } else {
                let v = vs[0];
                match &adt {
                    Adt::Option if v.index() == 0 => (Pattern::Lit(Lit::Null), None),
                    Adt::ControlFlow(true) if v.index() == 1 => (Pattern::Lit(Lit::Null), None),
                    Adt::UnitEnum(_) | Adt::Foreign(_) => (self.variant_pattern(&r, &adt, v), None),
                    _ => {
                        let ty = match &adt {
                            Adt::Option => {
                                let t = &r.generics.types[TypeVarId::new(0)];
                                self.cx.needs_some(t).then(|| self.some_ty(t))
                            }
                            Adt::ControlFlow(true) => {
                                let t = &r.generics.types[TypeVarId::new(1)];
                                self.cx.needs_some(t).then(|| self.some_ty(t))
                            }
                            _ => match self.variant_pattern(&r, &adt, v) {
                                Pattern::Type(t) => Some(t),
                                _ => None,
                            },
                        };
                        let bl = self.fresh(
                            scrut_local
                                .and_then(|l| self.locals[l].name.clone())
                                .or(Some("v".into())),
                            place.ty.clone(),
                            Origin::Binder,
                        );
                        self.locals[bl].shadows = scrut_local;
                        (Pattern::Bind(bl, ty), Some((v, bl)))
                    }
                }
            };
            if let Some((v, bl)) = binder {
                self.binders.push((scrut.clone(), v, bl));
            }
            let body = lower_branch(self, *b);
            if binder.is_some() {
                self.binders.pop();
            }
            // An arm that assigns the matched local needs to name it.
            if let (Some((_, bl)), Expr::Local(l)) = (binder, &scrut)
                && body.iter().any(|s| crate::passes::sets(s, *l))
            {
                self.locals[bl].shadows = None;
            }
            arms.push(Arm {
                pat,
                guard: None,
                body,
            });
        }
        if let Some(fb) = fallback {
            // With a binder arm for `Some`, the only other Option variant is None.
            let pat = if let Adt::Foreign(n) = &adt
                && n == crate::std_path::COMPONENT
            {
                let named = cases.iter().flat_map(|(vs, _)| vs).copied().collect();
                let others = crate::std_path::other_components(&named);
                let others = others.iter().map(|v| self.variant_pattern(&r, &adt, *v));
                // Only a `Normal` one has no text of its own to test for.
                if named.len() + others.len() > 4 {
                    Pattern::Or(others.collect())
                } else {
                    Pattern::Wild
                }
            } else if matches!(adt, Adt::Option | Adt::ControlFlow(true))
                && arms.iter().any(|a| matches!(a.pat, Pattern::Bind(..)))
            {
                Pattern::Lit(Lit::Null)
            } else {
                Pattern::Wild
            };
            arms.push(Arm {
                pat,
                guard: None,
                body: lower_branch(self, fb),
            });
        }
        // `null` must come first: a binder arm for `T?` would also match it.
        arms.sort_by_key(|a| a.pat != Pattern::Lit(Lit::Null));
        arms.sort_by_key(|a| a.pat == Pattern::Wild);
        Stmt::Match(scrut, arms)
    }

    /// The number of the variant that the enum in `p` is.
    fn discriminant(&mut self, p: &Place) -> Expr {
        let variants = self.cx.adt_of(&p.ty).and_then(|(adt, r)| {
            let TypeDeclKind::Enum(vs) = &self.cx.k.type_decls[r.id].kind else {
                return None;
            };
            matches!(adt, Adt::UnitEnum(_) | Adt::DataEnum(_)).then_some((adt, r, vs))
        });
        let Some((adt, r, variants)) = variants else {
            return self.cx.hole("raw discriminant read");
        };
        let arms = variants
            .iter_enumerated()
            .map(|(v, variant)| Arm {
                pat: self.variant_pattern(&r, &adt, v),
                guard: None,
                body: vec![Stmt::Tail(Expr::Lit(int_lit(&variant.discriminant)))],
            })
            .collect();
        Expr::Match(Box::new(self.place(p)), arms)
    }

    /// `x`, an `r` that the code around knows is the variant `v`, as what a
    /// match arm for `v` would bind.
    fn as_variant(&self, x: Expr, r: &TypeDeclRef, adt: &Adt, v: VariantId) -> Option<Expr> {
        let t = match adt {
            Adt::Option => {
                let held = &r.generics.types[TypeVarId::new(0)];
                let t = self.ty(held);
                if self.cx.needs_some(held) {
                    B::Apply("Some".into(), vec![t])
                } else {
                    t
                }
            }
            Adt::Result | Adt::DataEnum(_) | Adt::StdEnum(_) | Adt::ControlFlow(false) => {
                match self.variant_pattern(r, adt, v) {
                    Pattern::Type(t) => t,
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(std_table::rstd(self, "as_variant", vec![t], vec![x]))
    }

    pub(crate) fn variant_pattern(&self, r: &TypeDeclRef, adt: &Adt, v: VariantId) -> Pattern {
        let arg = |i: usize| self.ty(&r.generics.types[TypeVarId::new(i)]);
        match adt {
            Adt::Option if v.index() == 0 => Pattern::Lit(Lit::Null),
            Adt::Option => Pattern::Wild,
            Adt::Result if v.index() == 0 => Pattern::Type(B::Apply("Ok".into(), vec![arg(0)])),
            Adt::Result => Pattern::Type(B::Apply("Err".into(), vec![arg(1)])),
            Adt::StdEnum(e) => Pattern::Type(self.cx.std_variant(*e, v.index(), r, self.g)),
            Adt::UnitEnum(n) => Pattern::Path(vec![n.clone(), self.cx.variant_name(r.id, v)]),
            Adt::DataEnum(n) => {
                let class = self.cx.variant_class(n, r.id, v);
                let args = self.cx.local_type_args(r, self.g);
                Pattern::Type(if args.is_empty() {
                    B::Named(class)
                } else {
                    B::Apply(class, args)
                })
            }
            // ControlFlow<Result<Infallible, E>, T>: Continue(T) is `Ok<T>`, Break is `Err<E>`.
            Adt::ControlFlow(_) if v.index() == 0 => {
                Pattern::Type(B::Apply("Ok".into(), vec![arg(1)]))
            }
            Adt::ControlFlow(_) => {
                let e = match r.generics.types[TypeVarId::new(0)].kind() {
                    TyKind::Adt(rr) => self.ty(&rr.generics.types[TypeVarId::new(1)]),
                    _ => B::Unknown,
                };
                Pattern::Type(B::Apply("Err".into(), vec![e]))
            }
            Adt::Foreign(n) if n == crate::std_path::COMPONENT && v.index() == 4 => Pattern::Wild,
            Adt::Foreign(n) => match crate::cx::foreign_ty(n) {
                Some(crate::cx::Foreign::Is(B::String)) => {
                    Pattern::Lit(Lit::Str(self.cx.variant_name(r.id, v)))
                }
                Some(crate::cx::Foreign::Is(B::Named(n))) => Pattern::Path(
                    n.split('.')
                        .map(Into::into)
                        .chain([self.cx.variant_name(r.id, v)])
                        .collect(),
                ),
                _ => unreachable!("`match_variants` leaves a hole for {n}"),
            },
            _ => Pattern::Path(vec![self.cx.variant_name(r.id, v)]),
        }
    }
}

/// `x` as a `bigint`.
pub(crate) fn big(e: Expr) -> Expr {
    match e {
        Expr::Lit(Lit::Int(n)) => Expr::Lit(Lit::BigInt(n.into())),
        Expr::Call(p, mut a) if p == ["to_int"] && a.len() == 1 => a.remove(0),
        e => Expr::call("to_bigint", vec![e]),
    }
}

/// `x` as an `int`; panics when it does not fit.
/// The first index of a `Range` or a `RangeFrom`.
pub(crate) fn range_start(range: &Expr) -> Expr {
    match range {
        Expr::Op(Op::Range(_) | Op::RangeFrom, r) => r[0].clone(),
        Expr::Lit(Lit::Null) => Expr::int(0),
        range => range.clone().field("start"),
    }
}

pub(crate) fn small(e: Expr) -> Expr {
    match e {
        Expr::Lit(Lit::BigInt(n)) if let Some(n) = n.to_i128() => Expr::Lit(Lit::Int(n)),
        Expr::Call(p, mut a) if p == ["to_bigint"] && a.len() == 1 => a.remove(0),
        Expr::Lit(_) => e,
        e => Expr::call("to_int", vec![e]),
    }
}

fn int_lit(v: &IntegerValue) -> Lit {
    match v {
        IntegerValue::Signed(t, v) if crate::cx::is_big(IntegerTy::Signed(*t)) => {
            Lit::BigInt((*v).into())
        }
        IntegerValue::Signed(_, v) => Lit::Int(*v),
        IntegerValue::Unsigned(t, v) if crate::cx::is_big(IntegerTy::Unsigned(*t)) => {
            Lit::BigInt((*v).into())
        }
        IntegerValue::Unsigned(_, v) => {
            Lit::Int(i128::try_from(*v).expect("unsigned types narrower than u64 fit in i128"))
        }
    }
}

fn is_effectful(e: &Expr) -> bool {
    !matches!(
        e,
        Expr::Lit(_) | Expr::Local(_) | Expr::Path(_) | Expr::Tuple(_)
    )
}

fn has_locals(e: &Expr) -> bool {
    let mut found = false;
    e.visit(&mut |x| found |= matches!(x, Expr::Local(_)));
    found
}

/// The distinct definitions of each local. Structuring a body copies what
/// follows a branch into it, so one definition can occur many times.
fn defs(b: &llbc::Block, m: &mut BTreeMap<LocalId, BTreeSet<String>>) {
    use llbc::StatementKind as K;
    for s in &b.statements {
        let (dest, def) = match &s.kind {
            K::Assign(p, value) => (p, format!("{:?} {value:?}", s.span)),
            K::Call { call, dest, .. } => (&**dest, format!("{:?} {call:?}", s.span)),
            K::Switch { branches, .. } => {
                branches.iter().for_each(|b| defs(b, m));
                continue;
            }
            K::Loop(b) => {
                defs(b, m);
                continue;
            }
            _ => continue,
        };
        if let PlaceKind::Local(id) = dest.kind {
            m.entry(id.index()).or_default().insert(def);
        }
    }
}

fn is_lent(t: &Ty) -> bool {
    matches!(t.kind(), TyKind::Ref(_, _, RefKind::Mut))
}

fn bool_ty() -> Ty {
    TyKind::Scalar(ScalarTy::Bool).into_ty()
}

fn is_cow(adt: &Adt) -> bool {
    matches!(adt, Adt::Foreign(key) if key == "alloc::borrow::Cow")
}

pub(crate) fn llbc_diverges(stmts: &[llbc::Statement]) -> bool {
    use llbc::StatementKind as K;
    let last = stmts.iter().rev().find(|s| {
        !matches!(
            s.kind,
            K::StorageDead(_) | K::StorageLive(_) | K::Nop | K::Drop { .. }
        )
    });
    match last.map(|s| &s.kind) {
        Some(
            K::Return
            | K::Break(_)
            | K::Continue(_)
            | K::Panic { .. }
            | K::UndefinedBehavior
            | K::UnwindTerminate(..),
        ) => true,
        Some(K::Switch { branches, .. }) => branches.iter().all(|b| llbc_diverges(&b.statements)),
        _ => false,
    }
}

/// `u8::MAX` and friends.
/// `f64::NAN` and friends; Rust prints `MAX` and `EPSILON` exactly.
/// The value of a `core` constant from the fixed std table, as its key names it.
pub(crate) fn std_global(key: &str) -> Option<Expr> {
    match key {
        "std::path::MAIN_SEPARATOR" | "std::path::MAIN_SEPARATOR_STR" => {
            return Some(Expr::str("/"));
        }
        "std::process::{ExitCode}::SUCCESS" => return Some(Expr::int(0)),
        "std::process::{ExitCode}::FAILURE" => return Some(Expr::int(1)),
        "core::time::{Duration}::ZERO" => {
            let zero = vec![Expr::int(0)];
            return Some(Expr::call("baml.time.Duration.from_nanoseconds", zero));
        }
        "std::time::UNIX_EPOCH" | "std::time::{SystemTime}::UNIX_EPOCH" => {
            return Some(Expr::call("baml.time.Instant.epoch", vec![]));
        }
        _ => {}
    }
    int_const(key).or_else(|| float_const(key))
}

fn float_const(key: &str) -> Option<Expr> {
    let lit = |v: f64| Expr::Lit(Lit::Float(format!("{v:?}")));
    let int = |v: u32| Expr::int(i128::from(v));
    let signed = |v: i32| Expr::int(i128::from(v));
    if let Some(rest) = key.strip_prefix("core::f32::{f32}::") {
        return Some(match rest {
            "NAN" => Expr::call("float.nan", vec![]),
            "INFINITY" => Expr::call("float.inf", vec![]),
            "NEG_INFINITY" => Expr::Neg(Box::new(Expr::call("float.inf", vec![]))),
            "MAX" => lit(f64::from(f32::MAX)),
            "MIN" => lit(f64::from(f32::MIN)),
            "MIN_POSITIVE" => lit(f64::from(f32::MIN_POSITIVE)),
            "EPSILON" => lit(f64::from(f32::EPSILON)),
            "RADIX" => int(f32::RADIX),
            "MANTISSA_DIGITS" => int(f32::MANTISSA_DIGITS),
            "DIGITS" => int(f32::DIGITS),
            "MIN_EXP" => signed(f32::MIN_EXP),
            "MAX_EXP" => signed(f32::MAX_EXP),
            "MIN_10_EXP" => signed(f32::MIN_10_EXP),
            "MAX_10_EXP" => signed(f32::MAX_10_EXP),
            _ => return None,
        });
    }
    let rest = key.strip_prefix("core::f64::{f64}::")?;
    Some(match rest {
        "NAN" => Expr::call("float.nan", vec![]),
        "INFINITY" => Expr::call("float.inf", vec![]),
        "NEG_INFINITY" => Expr::Neg(Box::new(Expr::call("float.inf", vec![]))),
        "MAX" => lit(f64::MAX),
        "MIN" => lit(f64::MIN),
        "MIN_POSITIVE" => lit(f64::MIN_POSITIVE),
        "EPSILON" => lit(f64::EPSILON),
        "RADIX" => int(f64::RADIX),
        "MANTISSA_DIGITS" => int(f64::MANTISSA_DIGITS),
        "DIGITS" => int(f64::DIGITS),
        "MIN_EXP" => signed(f64::MIN_EXP),
        "MAX_EXP" => signed(f64::MAX_EXP),
        "MIN_10_EXP" => signed(f64::MIN_10_EXP),
        "MAX_10_EXP" => signed(f64::MAX_10_EXP),
        _ => return None,
    })
}

/// `core::num::{u8}::MAX`, and the deprecated `core::u8::MAX` it replaced.
fn int_const(key: &str) -> Option<Expr> {
    let (ty, which) = match key.strip_prefix("core::num::{") {
        Some(rest) => rest.split_once("}::")?,
        None => key
            .strip_prefix("core::legacy_int_modules::")?
            .split_once("::")?,
    };
    if which == "BITS" {
        let bits = ty.trim_start_matches(['i', 'u']);
        let bits = if bits == "size" {
            64
        } else {
            bits.parse().ok()?
        };
        return Some(Expr::int(bits));
    }
    if ty == "u128" {
        let v: u128 = match which {
            "MAX" => u128::MAX,
            "MIN" => 0,
            _ => return None,
        };
        return Some(Expr::Lit(Lit::BigInt(v.into())));
    }
    let (min, max, is_big): (i128, i128, bool) = match ty {
        "u8" => (0, i128::from(u8::MAX), false),
        "u16" => (0, i128::from(u16::MAX), false),
        "u32" => (0, i128::from(u32::MAX), false),
        "i8" => (i128::from(i8::MIN), i128::from(i8::MAX), false),
        "i16" => (i128::from(i16::MIN), i128::from(i16::MAX), false),
        "i32" => (i128::from(i32::MIN), i128::from(i32::MAX), false),
        "i64" | "isize" => (i128::from(i64::MIN), i128::from(i64::MAX), false),
        "u64" | "usize" => (0, i128::from(u64::MAX), true),
        "i128" => (i128::MIN, i128::MAX, true),
        _ => return None,
    };
    let v = match which {
        "MAX" => max,
        "MIN" => min,
        _ => return None,
    };
    if is_big {
        return Some(Expr::Lit(Lit::BigInt(v.into())));
    }
    if v == i128::from(i64::MIN) {
        return Some(Expr::call("int.min_value", vec![]));
    }
    Some(Expr::int(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn std_table_constants() {
        assert_eq!(
            std_global("core::legacy_int_modules::u8::MAX"),
            Some(Expr::int(255))
        );
        assert_eq!(
            std_global("core::num::{i32}::MIN"),
            Some(Expr::int(-2_147_483_648))
        );
        assert_eq!(std_global("core::num::{usize}::BITS"), Some(Expr::int(64)));
        assert_eq!(
            std_global("core::f64::{f64}::MANTISSA_DIGITS"),
            Some(Expr::int(53))
        );
        assert_eq!(
            std_global("core::f32::{f32}::MIN_10_EXP"),
            Some(Expr::int(-37))
        );
        assert_eq!(
            std_global("std::process::{ExitCode}::FAILURE"),
            Some(Expr::int(1))
        );
        assert_eq!(std_global("core::f64::{f64}::NOT_A_CONST"), None);
    }
}
