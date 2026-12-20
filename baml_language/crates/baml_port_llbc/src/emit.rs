//! IR to BAML syntax, and the crate's items to a BAML file.

use crate::boundary::{Access, Boundary};
use crate::cx::{Apart, Cx, Holes, Support};
use crate::inst::{FnInst, Inst, TypeInst};
use crate::ir::{self, Arm, Block, Expr, Lit, Local, Origin, Pattern, Stmt};
use crate::lower::Lower;
use crate::outline::Outline;
use crate::results::FnIr;
use crate::visit::VisitOnce;
use baml_codegen as b;
use baml_codegen::Ty as B;
use charon_lib::ast::from_rustc::AttributeKind;
use charon_lib::ast::{
    Attribute, Body, ConstantExprKind, Field, FieldId, FunDecl, FunDeclId, FunSource,
    GenericParams, IndexVec, LocalId, PathElem, Ty, TyKind, TypeDeclId, TypeDeclKind, TypeDeclRef,
    TypeSource,
};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

/// BAML names for a body's locals: the Rust name where there is one, made
/// unique, and none of `taken`.
pub(crate) fn name_locals(locals: &[Local], taken: &BTreeSet<String>) -> Vec<String> {
    let mut used: BTreeMap<String, usize> = taken.iter().map(|n| (n.clone(), 1)).collect();
    let mut names: Vec<String> = Vec::with_capacity(locals.len());
    for (i, l) in locals.iter().enumerate() {
        if let Some(of) = l.shadows {
            names.push(names[of].clone());
            continue;
        }
        let base = match (&l.name, i) {
            (_, 0) => "result".to_string(),
            // `self` names a method receiver in BAML.
            (Some(n), _) if n == "self" => "this".to_string(),
            (Some(n), _) if is_reserved(n) || SUPPORT_FNS.contains(&n.as_str()) => {
                format!("{n}_")
            }
            (Some(n), _) => n.clone(),
            (None, _) => format!("t{i}"),
        };
        let n = used.entry(base.clone()).or_default();
        *n += 1;
        names.push(if *n == 1 { base } else { format!("{base}_{n}") });
    }
    names
}

/// The names `body` calls the items of its own namespace `ns` by, which is
/// by the name alone (see [`localize`]): a local of that name would hide the
/// item.
fn own_names(ns: &[String], body: &Block) -> BTreeSet<String> {
    let prefix = Cx::qualify(ns, "");
    let mut names = BTreeSet::new();
    ir::block_visit(body, &mut |e| {
        if let Expr::Call(p, _) | Expr::Path(p) = e
            && let Some(name) = p[0].strip_prefix(&prefix)
            && (!ns.is_empty() || !name.starts_with("root."))
        {
            names.insert(name.split('.').next().unwrap_or(name).to_owned());
        }
    });
    names
}

pub(crate) struct Emit<'a> {
    pub names: &'a [String],
    pub locals: &'a [Local],
    /// Classes whose literals spell their type arguments.
    pub explicit: &'a BTreeSet<String>,
}

/// Whether BAML may take a class literal's type arguments for less than
/// `tys`: one member of a union, or a type that isn't null. The literal then
/// never equals a value of the wider type.
fn infers_narrower(tys: &[B]) -> bool {
    fn any(t: &B, of: &dyn Fn(&B) -> bool) -> bool {
        of(t)
            || match t {
                B::Optional(t) | B::Array(t) => any(t, of),
                B::Map(k, v) => any(k, of) || any(v, of),
                B::Union(ts) | B::Tuple(ts) | B::Apply(_, ts) => ts.iter().any(|t| any(t, of)),
                _ => false,
            }
    }
    let wide = |t: &B| matches!(t, B::Optional(_) | B::Union(_));
    let unknown = |t: &B| matches!(t, B::Unknown | B::Never);
    tys.iter().any(|t| any(t, &wide)) && !tys.iter().any(|t| any(t, &unknown))
}

impl Emit<'_> {
    fn var(&self, l: usize) -> b::Expr {
        b::Expr::Var(self.names[l].clone())
    }

    fn path(p: &[String]) -> b::Expr {
        let mut e = b::Expr::Var(p[0].clone());
        for s in &p[1..] {
            e = e.field(s.clone());
        }
        e
    }

    fn lit(l: &Lit) -> b::Expr {
        match l {
            Lit::Int(n) if *n < 0 => b::Expr::Neg(Box::new(b::Expr::Integer(n.unsigned_abs()))),
            Lit::Int(n) => b::Expr::Integer(n.unsigned_abs()),
            Lit::BigInt(n) if n.negative => b::Expr::Neg(Box::new(b::Expr::BigInt(n.magnitude))),
            Lit::BigInt(n) => b::Expr::BigInt(n.magnitude),
            // A sign written apart, so that a method called on it takes the sign too.
            Lit::Float(f) => match f.parse::<f64>() {
                Ok(v) if v.is_sign_negative() && !v.is_nan() => {
                    b::Expr::Neg(Box::new(b::Expr::Float(-v)))
                }
                v => b::Expr::Float(v.unwrap_or(f64::NAN)),
            },
            Lit::Bool(v) => b::Expr::Bool(*v),
            Lit::Str(s) => b::Expr::String(s.clone()),
            Lit::Null => b::Expr::Null,
        }
    }

    pub(crate) fn expr(&self, e: &Expr) -> b::Expr {
        let all = |xs: &[Expr]| xs.iter().map(|x| self.expr(x)).collect::<Vec<_>>();
        match e {
            Expr::Local(l) => self.var(*l),
            Expr::Path(p) => Self::path(p),
            Expr::Lit(l) => Self::lit(l),
            Expr::Not(x) => b::Expr::Not(Box::new(self.expr(x))),
            Expr::Neg(x) => b::Expr::Neg(Box::new(self.expr(x))),
            Expr::Binary(op, x, y) => self.expr(x).binary(op, self.expr(y)),
            Expr::Call(p, args) => Self::path(p).call(all(args)),
            Expr::Invoke(f, args) if matches!(**f, Expr::TypeArgs(..)) => {
                b::Expr::Call(Box::new(self.expr(f)), all(args))
            }
            Expr::Invoke(f, args) => self.expr(f).invoke(all(args)),
            Expr::TypeArgs(f, tys) => b::Expr::TypeArgs(Box::new(self.expr(f)), tys.clone()),
            // Nothing but its own type arguments says what a receiver is.
            Expr::Method(r, m, args) => match (&**r, self.expr(r)) {
                (Expr::Construct(B::Apply(_, tys), _), b::Expr::Construct(name, _, fields)) => {
                    b::Expr::Construct(name, tys.clone(), fields)
                }
                (_, r) => r,
            }
            .method(m, all(args)),
            Expr::Field(r, f) => self.expr(r).field(f.clone()),
            Expr::Index(r, i) => self.expr(r).index(self.expr(i)),
            Expr::Construct(t, fs) => {
                let (name, tys) = match t {
                    B::Apply(n, tys) if self.explicit.contains(n) || infers_narrower(tys) => {
                        (n.clone(), tys.clone())
                    }
                    B::Named(n) | B::Apply(n, _) => (n.clone(), vec![]),
                    t => (t.to_string(), vec![]),
                };
                let fields = fs.iter().map(|(k, v)| (k.clone(), self.expr(v)));
                b::Expr::Construct(name, tys, fields.collect())
            }
            Expr::Tuple(xs) => b::Expr::Tuple(all(xs)),
            Expr::Array(xs) => b::Expr::Array(all(xs)),
            Expr::Lambda(ps, result, body) => {
                let mut stmts = match self.split_value(body) {
                    (mut stmts, Some(v)) => {
                        stmts.push(b::Stmt::Return(v));
                        stmts
                    }
                    (stmts, None) => stmts,
                };
                if stmts.is_empty() {
                    stmts.push(b::Stmt::ReturnVoid);
                }
                b::Expr::Lambda(
                    ps.iter()
                        .map(|p| (self.names[*p].clone(), self.locals[*p].ty.clone()))
                        .collect(),
                    result.clone(),
                    stmts,
                )
            }
            Expr::If(c, x, y) => b::Expr::If(
                Box::new(self.expr(c)),
                Box::new(self.block_expr(x)),
                Box::new(self.block_expr(y)),
            ),
            Expr::Match(c, arms) => b::Expr::Match(Box::new(self.expr(c)), self.arms(arms)),
            Expr::Template(parts) => {
                let mut out = vec![];
                for (text, e) in parts {
                    if !text.is_empty() {
                        out.push(b::TemplatePart::Text(text.clone()));
                    }
                    if let Some(e) = e {
                        out.push(b::TemplatePart::Expr(self.expr(e)));
                    }
                }
                b::Expr::Template(out)
            }
            Expr::Throw(x) => b::Expr::Throw(Box::new(self.expr(x))),
            Expr::Block(body) => self.block_expr(body),
            Expr::Unwrap { .. } => todo_port("unwrap"),
            Expr::Catch(x, e, handler) => b::Expr::Catch(
                Box::new(self.expr(x)),
                b::Catch::Errors,
                self.names[*e].clone(),
                vec![b::Arm {
                    pattern: b::Pattern::Wildcard,
                    guard: None,
                    body: self.block_expr(handler),
                }],
            ),
            Expr::Op(op, _) => todo_port(&format!("{op:?}")),
            Expr::Hole(what, ty, _) => todo_value(what, ty.clone().unwrap_or(B::Never)),
        }
    }

    fn arms(&self, arms: &[ir::Arm]) -> Vec<b::Arm> {
        arms.iter()
            .map(|a| b::Arm {
                pattern: self.pattern(&a.pat),
                guard: a.guard.as_ref().map(|g| self.expr(g)),
                body: self.block_expr(&a.body),
            })
            .collect()
    }

    fn pattern(&self, p: &Pattern) -> b::Pattern {
        match p {
            Pattern::Wild => b::Pattern::Wildcard,
            Pattern::Bind(l, ty) => b::Pattern::Binding(
                self.names[*l].clone(),
                ty.clone().map(|t| Box::new(b::Pattern::Type(t))),
            ),
            Pattern::Lit(l) => b::Pattern::Literal(Self::lit(l)),
            Pattern::Path(p) => b::Pattern::Literal(Self::path(p)),
            Pattern::Type(t) => b::Pattern::Type(t.clone()),
            Pattern::Or(ps) => b::Pattern::Or(ps.iter().map(|p| self.pattern(p)).collect()),
        }
    }

    fn block_expr(&self, body: &Block) -> b::Expr {
        match self.split_value(body) {
            (rest, Some(v)) if rest.is_empty() => v,
            (rest, v) => b::Expr::Block(rest, v.map(Box::new)),
        }
    }

    /// A block's statements and its value: a trailing `Tail`, or a trailing
    /// `if`/`match` whose every branch has a value.
    pub(crate) fn split_value(&self, body: &Block) -> (Vec<b::Stmt>, Option<b::Expr>) {
        match body.split_last() {
            Some((last, rest)) if has_value(last) => {
                let v = match last {
                    Stmt::Tail(e) => self.expr(e),
                    Stmt::If(c, x, y) => b::Expr::If(
                        Box::new(self.expr(c)),
                        Box::new(self.block_expr(x)),
                        Box::new(self.block_expr(y)),
                    ),
                    Stmt::Match(c, arms) => b::Expr::Match(Box::new(self.expr(c)), self.arms(arms)),
                    _ => unreachable!(),
                };
                (self.block(rest), Some(v))
            }
            _ => (self.block(body), None),
        }
    }

    pub(crate) fn block(&self, body: &[Stmt]) -> Vec<b::Stmt> {
        body.iter().map(|s| self.stmt(s)).collect()
    }

    fn stmt(&self, s: &Stmt) -> b::Stmt {
        match s {
            Stmt::Set(l, e) => self.assign(&Expr::Local(*l), e),
            Stmt::Let(l, ty, e) => b::Stmt::Let(self.names[*l].clone(), ty.clone(), self.expr(e)),
            Stmt::LetTuple(ls, e) => b::Stmt::Destructure(
                b::Pattern::Tuple(
                    ls.iter()
                        .map(|l| b::Pattern::Binding(self.names[*l].clone(), None))
                        .collect(),
                ),
                self.expr(e),
            ),
            Stmt::Assign(p, e) => self.assign(p, e),
            Stmt::Expr(e) => b::Stmt::Eval(self.expr(e)),
            Stmt::Tail(e) => b::Stmt::Eval(self.expr(e)),
            Stmt::If(c, x, y) => b::Stmt::If(
                self.expr(c),
                self.block(x),
                (!y.is_empty()).then(|| self.block(y)),
            ),
            Stmt::Match(c, arms) => {
                b::Stmt::Eval(b::Expr::Match(Box::new(self.expr(c)), self.arms(arms)))
            }
            Stmt::Loop(body) => b::Stmt::While(b::Expr::Bool(true), self.block(body)),
            Stmt::While(c, body) => b::Stmt::While(self.expr(c), self.block(body)),
            Stmt::For(l, e, body) => {
                b::Stmt::For(self.names[*l].clone(), self.expr(e), self.block(body))
            }
            Stmt::Break(0) => b::Stmt::Break,
            Stmt::Continue(0) => b::Stmt::Continue,
            Stmt::Break(_) | Stmt::Continue(_) => b::Stmt::Eval(todo_port("multi-level loop exit")),
            Stmt::Return(Some(e)) => b::Stmt::Return(self.expr(e)),
            Stmt::Return(None) => b::Stmt::ReturnVoid,
        }
    }

    /// `x = x + y` reads better as `x += y`.
    fn assign(&self, p: &Expr, e: &Expr) -> b::Stmt {
        if let Expr::Binary(op @ ("+" | "-" | "*" | "/" | "%"), x, y) = e
            && **x == *p
        {
            let op: &'static str = match *op {
                "+" => "+=",
                "-" => "-=",
                "*" => "*=",
                "/" => "/=",
                _ => "%=",
            };
            return b::Stmt::Assign(self.expr(p), op, self.expr(y));
        }
        b::Stmt::Assign(self.expr(p), "=", self.expr(e))
    }
}

fn has_value(s: &Stmt) -> bool {
    let ends = |b: &Block| b.last().is_some_and(has_value);
    match s {
        Stmt::Tail(_) => true,
        Stmt::If(_, x, y) => ends(x) && ends(y),
        Stmt::Match(_, arms) => !arms.is_empty() && arms.iter().all(|a| ends(&a.body)),
        _ => false,
    }
}

fn todo_port(what: &str) -> b::Expr {
    todo_value(what, B::Never)
}

pub(crate) fn todo_value(what: &str, mut ty: B) -> b::Expr {
    // BAML does not read a function type among the type arguments of a call.
    if ty.any(&mut |t| matches!(t, B::Function(..))) {
        ty = B::Never;
    }
    b::Expr::TypeArgs(Box::new(b::Expr::var("todo_port")), vec![ty])
        .call(vec![b::Expr::String(what.to_string())])
}

fn function_body(e: &Emit, body: &Block) -> b::Body {
    match e.split_value(body) {
        (stmts, Some(v)) => b::Body::Value(stmts, v),
        (stmts, None) => b::Body::Block(stmts),
    }
}

/// Functions that exist only to implement closures and the test harness.
fn closure_items(cx: &Cx) -> BTreeSet<FunDeclId> {
    let mut out = BTreeSet::new();
    for d in cx.k.type_decls.iter() {
        if let TypeSource::Closure { info } = &d.src {
            out.insert(info.closure_body.id);
        }
    }
    for imp in cx.k.trait_impls.iter() {
        let self_is_closure = matches!(
            imp.impl_trait.generics.types.iter().next().map(charon_lib::ast::Ty::kind),
            Some(TyKind::Adt(r)) if cx.adt(r) == crate::cx::Adt::Closure
        );
        if self_is_closure {
            out.extend(imp.methods.iter().map(|m| m.skip_binder.id));
        }
    }
    out
}

/// Records support the emitted body relies on.
fn note_support(cx: &Cx, b: &Block) {
    ir::block_visit(b, &mut |e| match e {
        Expr::Call(p, _) if p.len() == 1 && matches!(p[0].as_str(), "to_bigint" | "to_int") => {
            cx.need(Support::BigConv);
        }
        Expr::Call(p, _) if p.len() == 3 && p[0] == "root" && p[1] == "rstd" => {
            cx.need(Support::Std);
        }
        Expr::Op(..) | Expr::Hole(..) => cx.need(Support::Todo),
        _ => {}
    });
    if b.iter()
        .any(|s| matches!(s, Stmt::Break(1..) | Stmt::Continue(1..)))
    {
        cx.need(Support::Todo);
    }
}

/// The `main` the test harness generates: it hands the tests to `test`.
fn is_harness_main(cx: &Cx, d: &FunDecl) -> bool {
    let mut found = false;
    d.body.visit_once(|f: &FunDeclId| {
        found |= cx.item_key(*f).starts_with("test::");
    });
    found
}

pub(crate) fn is_test(d: &FunDecl) -> bool {
    d.item_meta.attr_info.attributes.iter().any(|a| {
        matches!(
            a,
            Attribute::Builtin(AttributeKind::RustcTestEntrypointMarker)
        )
    })
}

/// Whether `d` is a test that passes when it panics.
fn should_panic(d: &FunDecl) -> bool {
    let attrs = d.item_meta.attr_info.attributes.iter();
    attrs
        .into_iter()
        .any(|a| matches!(a, Attribute::Builtin(AttributeKind::ShouldPanic { .. })))
}

/// Every local type, function and test of the crate, but the functions
/// `later`, whose calls are yet to go to copies; of the functions, `only`
/// those given when some are.
pub(crate) fn crate_items(
    cx: &Cx,
    boundary: &Boundary,
    later: &BTreeSet<FunDeclId>,
    only: Option<&BTreeSet<FunDeclId>>,
) -> Vec<(Vec<String>, b::Item)> {
    let mut items: Vec<(Vec<String>, b::Item)> = vec![];
    let k = cx.k;
    for d in k.type_decls.iter() {
        if !d.item_meta.is_local
            || matches!(
                d.src,
                TypeSource::Closure { .. } | TypeSource::VTable { .. }
            )
            || cx.scalars.contains(&d.def_id)
        {
            continue;
        }
        let ns = cx.ns_of(d.def_id);
        if boundary.is_bound_type(d.def_id) {
            items.push((
                ns,
                b::Item::RustClass {
                    package: None,
                    name: cx.type_name(d.def_id),
                },
            ));
            continue;
        }
        let name = cx.type_name(d.def_id);
        cx.current.borrow_mut().clone_from(&name);
        let params = cx.class_type_params(&d.generics);
        let generics: Vec<String> = params.iter().map(|p| p.name.clone()).collect();
        let generic = |item: b::Item| {
            if params.is_empty() {
                item
            } else {
                b::Item::Bounded(params.clone(), Box::new(item))
            }
        };
        let fields = |fs: &IndexVec<FieldId, Field>| -> Vec<(String, B)> {
            fs.iter_enumerated()
                .map(|(i, f)| {
                    (
                        crate::cx::positional_or_named(f, i),
                        cx.ty(&f.ty, &d.generics),
                    )
                })
                .collect()
        };
        match &d.kind {
            TypeDeclKind::Struct(fs) => items.push((ns, generic(b::Item::Class(name, fields(fs))))),
            TypeDeclKind::Enum(vs) if vs.iter().all(|v| v.fields.is_empty()) => {
                items.push((
                    ns,
                    b::Item::Enum(name, vs.iter().map(|v| v.name.clone()).collect()),
                ));
            }
            TypeDeclKind::Enum(vs) => {
                let mut members = vec![];
                for (vid, v) in vs.iter_enumerated() {
                    let class = cx.variant_class(&name, d.def_id, vid);
                    items.push((
                        ns.clone(),
                        generic(b::Item::Class(class.clone(), fields(&v.fields))),
                    ));
                    let params: Vec<B> = generics.iter().map(|g| B::Named(g.clone())).collect();
                    members.push(if params.is_empty() {
                        B::Named(class)
                    } else {
                        B::Apply(class, params)
                    });
                }
                // BAML aliases take no type parameters; `Cx::ty` spells a
                // generic enum out as the union of its variant classes.
                if generics.is_empty() {
                    items.push((ns, b::Item::Alias(name, B::Union(members))));
                }
            }
            TypeDeclKind::Alias(_) => {}
            _ => {
                cx.hole(format!("type declaration kind of {name}"));
            }
        }
    }
    let closures = closure_items(cx);
    let mut fns = vec![];
    for d in k.fun_decls.iter() {
        if !d.item_meta.is_local || closures.contains(&d.def_id) {
            continue;
        }
        if only.is_some_and(|only| !only.contains(&d.def_id)) {
            continue;
        }
        // The port has nothing of one kept in Rust that nothing binds, and
        // nothing yet of one of `later`.
        let unwritten = boundary.in_rust(d.def_id) || later.contains(&d.def_id);
        if unwritten && !boundary.is_bound(d.def_id) {
            continue;
        }
        let key = cx.key(&d.item_meta.name);
        if key.contains("{closure") || is_harness_main(cx, d) {
            continue;
        }
        if cx.ty_str(&d.signature.output).contains("TestDescAndFn") {
            continue;
        }
        // Dynamic dispatch is the interface's job: a `dyn` shim has nothing to port.
        if cx.builtin_trait_method(d.def_id).is_some() || matches!(d.src, FunSource::VTableShim) {
            continue;
        }
        if boundary.is_bound(d.def_id) {
            items.push((
                cx.ns_of(d.def_id),
                rust_function(cx, d, &Inst::whole(d.def_id)),
            ));
            // A test kept in Rust is still one of the port's, which runs it
            // there.
            if is_test(d) {
                let run = Expr::Call(vec![cx.fn_ref(d.def_id)], vec![]);
                let result = cx.ret_ty(&d.signature.output, &d.generics);
                let run = if result == B::Void {
                    Stmt::Expr(run)
                } else {
                    Stmt::Tail(run)
                };
                fns.push(FnIr {
                    id: None,
                    // Nothing calls a test.
                    name: String::new(),
                    decl: cx.fn_name(d.def_id),
                    ns: cx.ns_of(d.def_id),
                    locals: vec![Local::new(None, B::Void, Origin::Return)],
                    body: vec![run],
                    params: vec![],
                    result,
                    generics: vec![],
                    is_test: true,
                    should_panic: should_panic(d),
                    fixed_sig: false,
                });
            }
            continue;
        }
        if unwritten {
            continue;
        }
        let Body::Structured(body) = &d.body else {
            continue;
        };
        let name = cx.fn_name(d.def_id);
        cx.current.borrow_mut().clone_from(&name);
        let mut l = Lower::new(cx, &d.generics, body, cx.is_unit(&d.signature.output));
        l.of = Some(d.def_id);
        let outlines = boundary.outlines.get(&d.def_id).into_iter().flatten();
        l.outlines = outlines
            .enumerate()
            .map(|(i, o)| {
                let name = crate::outline::name(cx, d.def_id, i);
                (o, Cx::qualify(&cx.ns_of(d.def_id), &name))
            })
            .collect();
        for (o, _) in &l.outlines {
            l.emptied.extend(&o.drops);
        }
        let in_out = cx.in_out(d.def_id);
        l.in_out = in_out.iter().map(|i| i + 1).collect();
        let stmts = l.lower_fn(body, Some(d.def_id));
        fns.push(FnIr {
            id: Some(d.def_id),
            name: cx.fn_ref(d.def_id),
            decl: name,
            ns: cx.ns_of(d.def_id),
            locals: l.locals,
            body: stmts,
            params: (1..=body.locals.arg_count).collect(),
            result: {
                let result = cx.ret_ty(&d.signature.output, &d.generics);
                let news = in_out
                    .iter()
                    .map(|i| cx.ty(&d.signature.inputs[*i], &d.generics));
                let companions = cx.companions(d.def_id);
                if !companions.is_empty() {
                    B::Tuple(std::iter::once(result).chain(companions).collect())
                } else if in_out.is_empty() {
                    result
                } else {
                    crate::writes::in_out_result(result, news)
                }
            },
            generics: cx.fn_type_params(&d.generics, 0),
            fixed_sig: matches!(
                d.src,
                FunSource::TraitImpl { .. } | FunSource::TraitDefault { .. }
            ),
            is_test: is_test(d),
            should_panic: should_panic(d),
        });
    }
    // These passes read one body and nothing else, so many run at a time.
    fns.par_iter_mut()
        .for_each(|f| crate::passes::restructure(&mut f.locals, &mut f.body));
    fns.append(&mut cx.drop_fns.borrow_mut().fns);
    fns.extend(reporting_entry(cx, boundary));
    if crate::results::apply(&mut fns, &rust_throws(cx, boundary)) {
        cx.need(Support::Std);
    }
    crate::debug::drop_unused(cx, &mut fns);
    let mut tests = vec![];
    let explicit = cx.explicit_construct.borrow().clone();
    fns.par_iter_mut()
        .for_each(|f| crate::passes::finish(&mut f.locals, &mut f.body));
    // The passes call helpers that nothing else of the port may.
    let helped = |f: &FnIr| {
        let mut helped = false;
        crate::ir::block_visit(&f.body, &mut |e| {
            if let Expr::Path(p) | Expr::Call(p, _) = e {
                helped |= p.starts_with(&["root".to_owned(), "rstd".to_owned()]);
            }
        });
        helped
    };
    if fns.iter().any(helped) {
        cx.need(Support::Std);
    }
    crate::views::apply(&mut fns);
    for mut f in fns {
        // A test that gives an `Err` fails.
        if f.is_test
            && let Some((ok, error)) = crate::results::result_parts(&f.result)
        {
            cx.need(crate::cx::Support::Std);
            let body = std::mem::take(&mut f.body);
            let run = Expr::Lambda(vec![], std::mem::replace(&mut f.result, B::Void), body);
            let given = Expr::Invoke(Box::new(run), vec![]);
            let check = Expr::Path(vec!["root.rstd.test_result".into()]);
            let check = Expr::TypeArgs(Box::new(check), vec![ok, error]);
            f.body = vec![Stmt::Expr(Expr::Invoke(Box::new(check), vec![given]))];
        }
        if f.should_panic {
            cx.need(crate::cx::Support::Std);
            let body = Expr::Lambda(vec![], B::Void, std::mem::take(&mut f.body));
            let panics = Expr::call("root.rstd.panics", vec![body]);
            f.body = vec![Stmt::Expr(Expr::call("assert.is_true", vec![panics]))];
        }
        note_support(cx, &f.body);
        // Some holes only show once the body has its final shape.
        ir::block_visit(&f.body, &mut |e| {
            if let Expr::Hole(what, ..) = e {
                cx.holes.borrow_mut().insert(format!("{}: {what}", f.decl));
            }
        });
        // What surrounds a hole may not type-check without what it stands for,
        // and could not run.
        if let Some(holes) = holes(&f.body) {
            f.body = vec![Stmt::Expr(Expr::Hole(holes.what.clone(), None, None))];
            let id = f.id.expect("drop glue with a hole is not written");
            cx.holed.borrow_mut().insert(id, holes);
        }
        let names = name_locals(&f.locals, &own_names(&f.ns, &f.body));
        let e = Emit {
            names: &names,
            locals: &f.locals,
            explicit: &explicit,
        };
        if f.is_test {
            tests.push((f.ns, b::Item::Test(f.decl, e.block(&f.body))));
            continue;
        }
        let params = f
            .params
            .iter()
            .map(|i| (names[*i].clone(), f.locals[*i].ty.clone()))
            .collect();
        let item = b::Item::Function(b::Function {
            name: f.decl,
            params,
            result: f.result,
            body: function_body(&e, &f.body),
        });
        items.push((
            f.ns,
            if f.generics.is_empty() {
                item
            } else {
                b::Item::Bounded(f.generics, Box::new(item))
            },
        ));
    }
    items.extend(tests);
    items.extend(globals(cx, boundary));
    items
}

fn holes(b: &Block) -> Option<Holes> {
    let mut found: Option<Holes> = None;
    ir::block_visit(b, &mut |e| {
        if let Expr::Hole(what, _, site) = e {
            let holes = found.get_or_insert_with(|| Holes {
                what: what.clone(),
                sites: Some(vec![]),
            });
            holes.sites = holes.sites.take().zip(*site).map(|(mut sites, site)| {
                sites.push(site);
                sites
            });
        }
    });
    found
}

/// A `const` for each global referenced by name, initialized by its ported
/// initializer function.
fn globals(cx: &Cx, boundary: &Boundary) -> Vec<(Vec<String>, b::Item)> {
    let used = cx.globals_used.borrow().clone();
    let mut out = vec![];
    for id in used {
        let Some(g) = cx.k.global_decls.get(id) else {
            continue;
        };
        // The test harness's registration of a `#[test]`; BAML has `test` blocks.
        if cx.ty_str(&g.ty).contains("TestDescAndFn") {
            continue;
        }
        let name = cx.global_name(id);
        cx.current.borrow_mut().clone_from(&name);
        let init = match g.value.kind() {
            ConstantExprKind::Call(f, _) if g.item_meta.is_local => f
                .kind
                .as_fun()
                .copied()
                .filter(|f| boundary.is_bound(*f) || !boundary.in_rust(*f)),
            _ => None,
        };
        let ty = cx.ty(&g.ty, &g.generics);
        let value = match init {
            Some(f) => b::Expr::var(cx.fn_ref(f)).call(vec![]),
            None => {
                cx.hole(format!("global {}", cx.item_key(id)));
                todo_value(&format!("global {name}"), ty.clone())
            }
        };
        out.push((cx.ns_of(id), b::Item::Const(name, ty, value)));
    }
    out
}

/// The one binary's `main`, when the package's entry point is a root
/// `main` that runs it: `None` when no single binary has one, or when that
/// `main` is already the root's.
fn wrapped_main<'k>(cx: &Cx<'k>, boundary: &Boundary) -> Option<&'k FunDecl> {
    let main = &cx.k.fun_decls[binary_main(cx)?];
    let unbound = boundary.in_rust(main.def_id) && !boundary.is_bound(main.def_id);
    (!unbound && cx.fn_ref(main.def_id) != "main").then_some(main)
}

/// The `E` of a `Result<(), E>`.
pub(crate) fn fallible_unit<'t>(cx: &Cx, t: &'t Ty) -> Option<&'t Ty> {
    let TyKind::Adt(r) = t.kind() else {
        return None;
    };
    let mut args = r.generics.types.iter();
    let (ok, error) = (args.next()?, args.next()?);
    (cx.adt(r) == crate::cx::Adt::Result && cx.is_unit(ok)).then_some(error)
}

/// The package's entry point where the one binary's `main` gives a
/// `Result<(), E>`: it runs that `main` and reports an error as the Rust
/// runtime does, with `Error: {e:?}` and the exit code 1.
fn reporting_entry(cx: &Cx, boundary: &Boundary) -> Option<FnIr> {
    let main = wrapped_main(cx, boundary)?;
    let error = fallible_unit(cx, &main.signature.output)?;
    let g = GenericParams::empty();
    let failed = B::Apply("Err".into(), vec![cx.ty(error, &g)]);
    let locals = vec![
        Local::new(None, B::Void, Origin::Return),
        Local::new(Some("failed".into()), failed.clone(), Origin::Binder),
    ];
    let rty = vec![Ty::mk_unit(), main.signature.output.clone()];
    let mut l = Lower::bare(cx, &g, locals, rty, true);
    // A hole here is the entry point's, which is then not written.
    let (current, holes) = (cx.current.replace("main".into()), cx.holes.take());
    let shown = crate::debug::string(&mut l, Expr::Local(1).field("error"), error);
    cx.holes.replace(holes);
    let text = Expr::Template(vec![("Error: ".into(), Some(shown)), ("\n".into(), None)]);
    let report = vec![
        Stmt::Expr(Expr::call("baml.io.eprint", vec![text])),
        Stmt::Expr(Expr::call("baml.sys.exit", vec![Expr::int(1)])),
    ];
    let entry = if self::holes(&report).is_some() {
        cx.hole(format!(
            "entry point: `{{:?}}` of the {} that `main` fails with",
            cx.ty_str(error)
        ));
        None
    } else {
        let arm = |pat, body| Arm {
            pat,
            guard: None,
            body,
        };
        let run = Expr::Call(vec![cx.fn_ref(main.def_id)], vec![]);
        let arms = vec![
            arm(Pattern::Bind(1, Some(failed)), report),
            arm(Pattern::Wild, vec![]),
        ];
        Some(FnIr {
            id: None,
            name: "main".into(),
            decl: "main".into(),
            ns: vec![],
            locals: l.locals,
            body: vec![Stmt::Match(run, arms)],
            params: vec![],
            result: B::Void,
            generics: vec![],
            is_test: false,
            should_panic: false,
            fixed_sig: false,
        })
    };
    cx.current.replace(current);
    entry
}

/// The package's entry point: a root `main` that runs the one binary's
/// `main` and exits with its code. `None` when there is no `main` to run,
/// or when it gives what [`reporting_entry`] reports, or what only the Rust
/// runtime knows how to.
pub(crate) fn entry(cx: &Cx, boundary: &Boundary) -> Option<b::Item> {
    let main = wrapped_main(cx, boundary)?;
    let call = b::Expr::var(cx.fn_ref(main.def_id)).call(vec![]);
    let output = &main.signature.output;
    let stmt = if cx.is_unit(output) {
        b::Stmt::Eval(call)
    } else if matches!(cx.adt_of(output), Some((crate::cx::Adt::Foreign(k), _)) if k == "std::process::ExitCode")
    {
        b::Stmt::Eval(b::Expr::var("baml.sys.exit").call(vec![call]))
    } else {
        if fallible_unit(cx, output).is_none() {
            cx.current.replace("main".into());
            cx.hole(format!(
                "entry point: `main` gives a {}, which the Rust runtime reports",
                cx.ty_str(output)
            ));
        }
        return None;
    };
    Some(b::Item::Function(b::Function {
        name: "main".into(),
        params: vec![],
        result: B::Void,
        body: b::Body::Block(vec![stmt]),
    }))
}

/// The `(T, E)` of each `rust function` whose Rust result is a `Result`,
/// by the name calls use.
pub(crate) fn rust_throws(cx: &Cx, boundary: &Boundary) -> BTreeMap<String, (B, B)> {
    let outlines = outlines(boundary).filter_map(|(f, i, o)| {
        let generics = &cx.k.fun_decls[f].generics;
        let value = o.value_ty(cx, generics).unwrap_or(B::Null);
        let name = Cx::qualify(&cx.ns_of(f), &crate::outline::name(cx, f, i));
        Some((name, (value, cx.ty(o.throws.as_ref()?, generics))))
    });
    boundary
        .bound_fns
        .keys()
        .filter_map(|f| {
            let d = &cx.k.fun_decls[f.id];
            let sig = crate::boundary::signature(cx, d, f);
            // Its error comes with the new contents, not thrown.
            if !cx.in_out_params(&sig).is_empty() || cx.apart(d, &sig).is_some() {
                return None;
            }
            let TyKind::Adt(r) = sig.output.kind() else {
                return None;
            };
            if cx.adt(r) != crate::cx::Adt::Result {
                return None;
            }
            let arg = |i: usize| &r.generics.types[charon_lib::ast::TypeVarId::new(i)];
            let parts = (cx.ty(arg(0), &d.generics), cx.ty(arg(1), &d.generics));
            Some((cx.rust_fn_ref(f)?, parts))
        })
        .chain(outlines)
        .collect()
}

/// The `rust class`es for bound uses of generic types, and the `rust
/// function`s for bound uses of generic functions; whole ones are declared
/// in place of their item.
pub(crate) fn instances(cx: &Cx, boundary: &Boundary) -> Vec<(Vec<String>, b::Item)> {
    let types = boundary
        .bound_types
        .keys()
        .filter(|t| !t.is_whole())
        .map(|t| {
            let name = cx.rust_types.borrow()[t].clone();
            (
                cx.ns_of(t.id),
                b::Item::RustClass {
                    package: None,
                    name,
                },
            )
        });
    let fns = boundary
        .bound_fns
        .keys()
        .filter(|f| !f.is_whole())
        .map(|f| (cx.ns_of(f.id), rust_function(cx, &cx.k.fun_decls[f.id], f)));
    let names = cx.accessors.borrow();
    let accessors = names
        .iter()
        .filter_map(|((t, a), name)| Some((cx.ns_of(t.id), accessor(cx, t, a, name)?)));
    let outlines = outlines(boundary).map(|(f, i, o)| (cx.ns_of(f), outline(cx, f, i, o)));
    types.chain(fns).chain(accessors).chain(outlines).collect()
}

/// Each outline, with its function and its place among that one's.
fn outlines(b: &Boundary) -> impl Iterator<Item = (FunDeclId, usize, &Outline)> {
    b.outlines
        .iter()
        .flat_map(|(f, os)| os.iter().enumerate().map(move |(i, o)| (*f, i, o)))
}

/// The `rust function` declaration of `o`, the `i`th outline of `f`.
fn outline(cx: &Cx, f: FunDeclId, i: usize, o: &Outline) -> b::Item {
    let generics = &cx.k.fun_decls[f].generics;
    b::Item::Function(b::Function {
        name: crate::outline::name(cx, f, i),
        params: o
            .params
            .iter()
            .map(|p| (arg_name(&p.name), cx.ty(&p.ty, generics)))
            .collect(),
        result: {
            let value = o.value_ty(cx, generics).unwrap_or(B::Void);
            match &o.throws {
                Some(e) => B::Throws(Box::new(value), Box::new(cx.ty(e, generics))),
                None => value,
            }
        },
        body: b::Body::Rust(None),
    })
}

/// A Rust parameter's name as a BAML parameter's.
fn arg_name(rust: &str) -> String {
    if rust == "self" {
        "this".into()
    } else if is_reserved(rust) {
        format!("{rust}_")
    } else {
        rust.to_owned()
    }
}

/// Whether BAML can't bind the Rust name `n`.
pub(crate) fn is_reserved(n: &str) -> bool {
    // `env.NAME` reads the environment, whatever `env` is bound to.
    b::is_keyword(n) || matches!(n, "root" | "env")
}

/// The type `id`, which has no parameters.
pub(crate) fn plain_ty(cx: &Cx, id: TypeDeclId) -> Ty {
    let generics = cx.k.type_decls[id].generics.identity_args();
    TyKind::Adt(TypeDeclRef {
        id,
        generics: Box::new(generics),
        builtin: None,
    })
    .into_ty()
}

/// The type that the handle `t` holds.
pub(crate) fn held_ty(cx: &Cx, t: &TypeInst) -> Ty {
    if t.is_whole() {
        return plain_ty(cx, t.id);
    }
    TyKind::Adt(TypeDeclRef {
        id: t.id,
        generics: Box::new(t.args.clone()),
        builtin: None,
    })
    .into_ty()
}

/// The `rust function` declaration of an accessor: it takes the handle and
/// returns the variant's index, the field, or the formatted handle, or takes
/// the fields and returns the handle.
fn accessor(cx: &Cx, t: &TypeInst, a: &Access, name: &str) -> Option<b::Item> {
    let this = match cx.rust_types.borrow().get(t) {
        Some(handle) => B::Named(Cx::qualify(&cx.ns_of(t.id), handle)),
        // A plain value, which only formatting has an accessor for.
        None => cx.ty(&plain_ty(cx, t.id), &GenericParams::empty()),
    };
    let mut params = vec![("this".into(), this.clone())];
    let result = match a {
        Access::Make(v) => {
            let fields = crate::boundary::made_fields(cx, t, *v)?.into_iter();
            let generics = &cx.k.type_decls[t.id].generics;
            params = fields
                .map(|(name, t)| (arg_name(&name), cx.ty(&t, generics)))
                .collect();
            this
        }
        Access::Tag => B::Int,
        Access::Read(..) | Access::Take(..) => {
            let (v, f, rest) = match a {
                Access::Read(v, f, rest) => (v, f, rest.as_slice()),
                Access::Take(v, f) => (v, f, [].as_slice()),
                _ => return None,
            };
            let ty = crate::boundary::accessor_field(cx, t, *v, *f, rest)?;
            cx.ret_ty(&ty, &cx.k.type_decls[t.id].generics)
        }
        Access::Fmt { .. } => {
            params.push(("alternate".into(), B::Bool));
            B::String
        }
        Access::Drop => B::Void,
    };
    Some(b::Item::Function(b::Function {
        name: name.to_owned(),
        params,
        result,
        body: b::Body::Rust(None),
    }))
}

/// The one binary's `main`, if exactly one binary has one.
pub(crate) fn binary_main(cx: &Cx) -> Option<FunDeclId> {
    let mut mains = cx.k.fun_decls.iter().filter(|d| {
        d.item_meta.is_local
            && matches!(d.src, FunSource::Normal)
            && d.signature.inputs.is_empty()
            && !is_test(d)
            && d.item_meta.name.len() == 2
            && matches!(
                d.item_meta.name.elems().last(),
                Some(PathElem::Ident(n, _)) if n.as_str() == "main"
            )
            && !is_harness_main(cx, d)
    });
    let main = mains.next()?;
    mains.next().is_none().then_some(main.def_id)
}

/// What the port is for: the one binary's `main` and the tests. `None`
/// without such a `main`, when it is for every function.
pub(crate) fn roots(cx: &Cx) -> Option<Vec<FunDeclId>> {
    let main = binary_main(cx)?;
    let local = cx.k.fun_decls.iter().filter(|d| d.item_meta.is_local);
    let tests = local.filter(|d| is_test(d)).map(|d| d.def_id);
    Some(std::iter::once(main).chain(tests).collect())
}

/// The `rust function` declaration through which BAML calls the use `f` of
/// a bound function.
fn rust_function(cx: &Cx, d: &FunDecl, f: &FnInst) -> b::Item {
    let name = cx.rust_fns.borrow()[f].clone();
    cx.current.borrow_mut().clone_from(&name);
    let param_name = |i: usize| -> String {
        let rust = match &d.body {
            Body::Structured(body) => body
                .locals
                .locals
                .get(LocalId::new(i + 1))
                .and_then(|l| l.name.clone()),
            _ => None,
        };
        rust.map_or_else(|| format!("arg{i}"), |n| arg_name(&n))
    };
    let sig = crate::boundary::signature(cx, d, f);
    let in_out = cx.in_out_params(&sig);
    let params = sig
        .inputs
        .iter()
        .enumerate()
        .map(|(i, t)| (param_name(i), cx.ty(t, &d.generics)))
        .collect();
    let apart = cx.apart(d, &sig);
    let result = match sig.output.kind() {
        _ if !in_out.is_empty() || apart.is_some() => cx.ret_ty(&sig.output, &d.generics),
        TyKind::Adt(r) if cx.adt(r) == crate::cx::Adt::Result => {
            let arg = |i: usize| &r.generics.types[charon_lib::ast::TypeVarId::new(i)];
            B::Throws(
                Box::new(cx.ret_ty(arg(0), &d.generics)),
                Box::new(cx.ty(arg(1), &d.generics)),
            )
        }
        _ if let Some((ok, error)) = cx.transposed(&sig.output) => B::Throws(
            Box::new(B::Optional(Box::new(cx.ty(ok, &d.generics)))),
            Box::new(cx.ty(error, &d.generics)),
        ),
        _ => cx.ret_ty(&sig.output, &d.generics),
    };
    // The new contents of each `&mut` parameter that crosses by copy follow
    // the result.
    let outs = in_out.iter().map(|&i| cx.ty(&sig.inputs[i], &d.generics));
    let result = if let Some((ok, error, how)) = apart {
        let maybe = |t| B::Optional(Box::new(cx.ty(t, &d.generics)));
        let value = match how {
            Apart::Unit => None,
            Apart::Nullable => Some(cx.ty(ok, &d.generics)),
            Apart::Value | Apart::Inner => Some(maybe(ok)),
        };
        crate::writes::in_out_result(maybe(error), value.into_iter().chain(outs))
    } else if in_out.is_empty() {
        result
    } else {
        crate::writes::in_out_result(result, outs)
    };
    let awaited = cx
        .awaited(d, &crate::boundary::rust_signature(cx, d, f))
        .is_some();
    b::Item::Function(b::Function {
        name,
        params,
        result,
        body: if awaited {
            b::Body::RustAsync
        } else {
            b::Body::Rust(None)
        },
    })
}

/// Support declarations live at the package root.
const SUPPORT_TYPES: &[&str] = &["Some", "Ok", "Err", "Cell"];
const SUPPORT_FNS: &[&str] = &["todo_port", "to_bigint", "to_int"];

/// Rewrites the names an item in namespace `ns` refers to: items of `ns`
/// itself by their bare name, support declarations through `root`.
pub(crate) fn localize(item: &mut b::Item, ns: &[String]) {
    if ns.is_empty() {
        return;
    }
    let prefix = format!("root.{}.", ns.join("."));
    item.visit_names(&mut |kind, name| {
        let support = match kind {
            b::NameKind::Type => SUPPORT_TYPES,
            b::NameKind::Value => SUPPORT_FNS,
        };
        if support.contains(&name.as_str()) {
            *name = format!("root.{name}");
        } else if let Some(rest) = name.strip_prefix(&prefix)
            && !rest.contains('.')
        {
            *name = rest.to_string();
        }
    });
}
