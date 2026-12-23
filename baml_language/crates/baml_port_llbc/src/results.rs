//! `Result` as BAML errors.
//!
//! A function returning `Result<T, E>` becomes `-> T throws E` when every call
//! to it is a `?` or an `unwrap`: then no caller needs the `Result` as a value.
//! Other functions keep `Ok<T> | Err<E>`. Where the two meet, a `?` on a
//! throwing call inside a value-returning function catches and rebuilds `Err`.
//!
//! A `rust function` whose Rust result is a `Result` always throws; a call
//! that needs its `Result` as a value catches the error into `Err`.

use std::collections::{BTreeMap, BTreeSet};

use baml_codegen::Ty as B;
use charon_lib::ast::FunDeclId;

use crate::ir::{self, Arm, Block, Expr, Local, LocalId, Op, Origin, Pattern, Stmt};

pub(crate) struct FnIr {
    /// The function it is the body of; none for drop glue.
    pub id: Option<FunDeclId>,
    /// The name calls use: qualified with its namespace.
    pub name: String,
    /// The name it is declared with.
    pub decl: String,
    pub ns: Vec<String>,
    pub locals: Vec<Local>,
    pub body: Block,
    pub params: Vec<LocalId>,
    pub result: B,
    pub generics: Vec<baml_codegen::TypeParam>,
    pub is_test: bool,
    /// A test that passes when it panics.
    pub should_panic: bool,
    /// Implements a trait method, so its signature must match the interface's.
    pub fixed_sig: bool,
}

/// Gives the value of a `Result`, or throws its error.
const RESULT_VALUE: &str = "root.rstd.result_value";

/// `(T, E)` of `Ok<T> | Err<E>`.
pub(crate) fn result_parts(t: &B) -> Option<(B, B)> {
    let B::Union(ms) = t else { return None };
    match ms.as_slice() {
        [B::Apply(ok, t), B::Apply(err, e)] if ok == "Ok" && err == "Err" => {
            Some((t[0].clone(), e[0].clone()))
        }
        _ => None,
    }
}

fn class_arg(t: &B, class: &str) -> Option<B> {
    match t {
        B::Apply(c, args) if c == class => args.first().cloned(),
        _ => None,
    }
}

/// The pattern type of every `let x: T` match binder in `b`.
fn binder_types(b: &mut Block) -> BTreeMap<LocalId, B> {
    let mut out = BTreeMap::new();
    let mut note = |arms: &[Arm]| {
        for a in arms {
            if let Pattern::Bind(l, Some(t)) = &a.pat {
                out.insert(*l, t.clone());
            }
        }
    };
    crate::ir::for_each_block(b, &mut |b| {
        for s in b.iter() {
            if let Stmt::Match(_, arms) = s {
                note(arms);
            }
            s.header_exprs(&mut |e| {
                e.visit(&mut |x| {
                    if let Expr::Match(_, arms) = x {
                        note(arms);
                    }
                });
            });
        }
    });
    out
}

/// Whether `e` is a `?` on a call in the form that yields its `Ok`:
/// `match (Try(F(..))) { let v: Ok<T> => v, let r: Err<E> => R }`.
fn is_try_value(e: &Expr) -> bool {
    let Expr::Match(tried, arms) = e else {
        return false;
    };
    let Expr::Op(Op::Try, call) = &**tried else {
        return false;
    };
    let yields = |a: &Arm| {
        matches!((&a.pat, &a.body[..]), (Pattern::Bind(ok, Some(t)), [Stmt::Tail(Expr::Local(value))])
            if ok == value && class_arg(t, "Ok").is_some())
    };
    let fails =
        |a: &Arm| matches!(&a.pat, Pattern::Bind(_, Some(t)) if class_arg(t, "Err").is_some());
    call.first().is_some_and(|c| single_call(c).is_some())
        && arms.len() == 2
        && arms.iter().any(yields)
        && arms.iter().any(fails)
}

fn single_call(e: &Expr) -> Option<&str> {
    match e {
        Expr::Call(p, _) if p.len() == 1 => Some(&p[0]),
        _ => None,
    }
}

/// `rust`: the `(T, E)` of each `rust function` that throws, by the name
/// calls use.
/// Whether the result calls [`RESULT_VALUE`].
pub(crate) fn apply(fns: &mut [FnIr], rust: &BTreeMap<String, (B, B)>) -> bool {
    for f in fns.iter_mut() {
        let mut w = Wrap {
            locals: &mut f.locals,
            rust,
        };
        w.block(&mut f.body);
    }
    let mut throws: BTreeMap<String, (B, B)> = fns
        .iter()
        .filter(|f| !f.is_test && !f.fixed_sig)
        .filter_map(|f| Some((f.name.clone(), result_parts(&f.result)?)))
        .collect();
    let mut escaped = BTreeSet::new();
    for f in fns.iter() {
        scan_block(&f.body, &throws, &mut escaped);
    }
    throws.retain(|n, _| !escaped.contains(n));
    throws.extend(rust.iter().map(|(n, te)| (n.clone(), te.clone())));
    let mut converts = false;
    if throws.is_empty() {
        return converts;
    }
    for f in fns.iter_mut() {
        let own = throws.get(&f.name).cloned();
        rewrite_sites(&mut f.body, &mut f.locals, &throws, own.as_ref());
        if let Some((t, e)) = own {
            let ok = if t == B::Null { B::Void } else { t.clone() };
            f.result = B::Throws(Box::new(ok.clone()), Box::new(e.clone()));
            let narrowed = binder_types(&mut f.body);
            let mut cx = Values {
                locals: &mut f.locals,
                throws: &throws,
                narrowed,
                t,
                e,
                converts: false,
            };
            cx.block_value(&mut f.body);
            cx.returns(&mut f.body);
            converts |= cx.converts;
            // BAML rejects a declared error the body never throws.
            if !throws_any(&f.body, &throws) {
                f.result = ok;
            }
        }
    }
    converts
}

/// Whether `b` throws or calls a function that does.
fn throws_any(b: &Block, throws: &BTreeMap<String, (B, B)>) -> bool {
    // A `catch` handles every error, so only its handler can throw.
    let mut uncaught = b.clone();
    ir::rewrite_block(&mut uncaught, &mut |e| {
        if let Expr::Catch(_, _, handler) = e {
            *e = Expr::Block(std::mem::take(handler));
        }
    });
    let mut found = false;
    ir::block_visit(&uncaught, &mut |e| {
        found |= match e {
            Expr::Throw(_) => true,
            Expr::Path(p) => p.len() == 1 && p[0] == RESULT_VALUE,
            Expr::Call(p, _) => p.len() == 1 && throws.contains_key(&p[0]),
            _ => false,
        };
    });
    found
}

/// Catches the error of each call to a throwing `rust function` whose
/// `Result` is used as a value: every call but a `match (?) {..}` scrutinee
/// or an `unwrap` argument.
struct Wrap<'a> {
    locals: &'a mut Vec<Local>,
    rust: &'a BTreeMap<String, (B, B)>,
}

impl Wrap<'_> {
    fn throwing<'e>(&self, e: &'e mut Expr) -> Option<&'e mut Vec<Expr>> {
        match e {
            Expr::Call(p, args) if p.len() == 1 && self.rust.contains_key(&p[0]) => Some(args),
            _ => None,
        }
    }

    fn block(&mut self, b: &mut Block) {
        for s in b {
            if let Stmt::Match(Expr::Op(Op::Try, x), arms) = s
                && let [call] = x.as_mut_slice()
                && let Some(args) = self.throwing(call)
            {
                for a in args.iter_mut() {
                    self.expr(a);
                }
                for a in arms {
                    a.guard.iter_mut().for_each(|g| self.expr(g));
                    self.block(&mut a.body);
                }
                continue;
            }
            s.header_exprs_mut(&mut |e| self.expr(e));
            match s {
                Stmt::While(c, _) => self.expr(c),
                Stmt::Match(_, arms) => arms
                    .iter_mut()
                    .filter_map(|a| a.guard.as_mut())
                    .for_each(|g| self.expr(g)),
                _ => {}
            }
            for inner in s.blocks_mut() {
                self.block(inner);
            }
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        if is_try_value(e)
            && let Expr::Match(tried, arms) = e
            && let Expr::Op(Op::Try, x) = &mut **tried
            && let Some(args) = self.throwing(&mut x[0])
        {
            for a in args {
                self.expr(a);
            }
            for a in arms {
                self.block(&mut a.body);
            }
            return;
        }
        match e {
            Expr::Unwrap { value, .. } => match self.throwing(value) {
                Some(args) => args.iter_mut().for_each(|a| self.expr(a)),
                None => self.expr(value),
            },
            Expr::Block(b) | Expr::Lambda(_, _, b) => self.block(b),
            Expr::Catch(x, _, b) => {
                self.expr(x);
                self.block(b);
            }
            Expr::If(c, a, b) => {
                self.expr(c);
                self.block(a);
                self.block(b);
            }
            Expr::Match(c, arms) => {
                self.expr(c);
                for a in arms {
                    a.guard.iter_mut().for_each(|g| self.expr(g));
                    self.block(&mut a.body);
                }
            }
            _ => e.children_mut(&mut |c| self.expr(c)),
        }
        let Expr::Call(p, _) = e else { return };
        let Some((t, err)) = p.first().and_then(|n| self.rust.get(n)).cloned() else {
            return;
        };
        let caught = self.locals.len();
        self.locals.push(Local::new(
            Some("error".into()),
            err.clone(),
            Origin::Binder,
        ));
        let call = std::mem::replace(e, Expr::null());
        let ok = Expr::Construct(B::Apply("Ok".into(), vec![t]), vec![("value".into(), call)]);
        let rebuilt = Expr::Construct(
            B::Apply("Err".into(), vec![err]),
            vec![("error".into(), Expr::Local(caught))],
        );
        *e = Expr::Catch(Box::new(ok), caught, vec![Stmt::Tail(rebuilt)]);
    }
}

/// Records candidates used other than as `match (?) {..}` scrutinees or `unwrap` arguments.
fn scan_block(b: &Block, c: &BTreeMap<String, (B, B)>, escaped: &mut BTreeSet<String>) {
    for s in b {
        if let Stmt::Match(Expr::Op(Op::Try, x), arms) = s
            && let [Expr::Call(_, args)] = x.as_slice()
        {
            for a in args {
                scan_expr(a, c, escaped);
            }
            for a in arms {
                scan_block(&a.body, c, escaped);
            }
            continue;
        }
        s.header_exprs(&mut |e| scan_expr(e, c, escaped));
        if let Stmt::While(e, _) = s {
            scan_expr(e, c, escaped);
        }
        if let Stmt::Match(_, arms) = s {
            arms.iter()
                .filter_map(|a| a.guard.as_ref())
                .for_each(|g| scan_expr(g, c, escaped));
        }
        s.blocks()
            .into_iter()
            .for_each(|x| scan_block(x, c, escaped));
    }
}

fn scan_expr(e: &Expr, c: &BTreeMap<String, (B, B)>, escaped: &mut BTreeSet<String>) {
    if is_try_value(e)
        && let Expr::Match(tried, arms) = e
        && let Expr::Op(Op::Try, x) = &**tried
        && let Expr::Call(_, args) = &x[0]
    {
        for a in args {
            scan_expr(a, c, escaped);
        }
        for a in arms {
            scan_block(&a.body, c, escaped);
        }
        return;
    }
    match e {
        Expr::Unwrap { value, .. } if single_call(value).is_some() => {
            let Expr::Call(_, inner) = &**value else {
                unreachable!()
            };
            for a in inner {
                scan_expr(a, c, escaped);
            }
        }
        Expr::Call(p, args) => {
            if p.len() == 1 && c.contains_key(&p[0]) {
                escaped.insert(p[0].clone());
            }
            for a in args {
                scan_expr(a, c, escaped);
            }
        }
        Expr::Path(p) if p.len() == 1 && c.contains_key(&p[0]) => {
            escaped.insert(p[0].clone());
        }
        Expr::Lambda(_, _, b) | Expr::Block(b) => scan_block(b, c, escaped),
        Expr::If(cond, then, els) => {
            scan_expr(cond, c, escaped);
            scan_block(then, c, escaped);
            scan_block(els, c, escaped);
        }
        Expr::Match(scrutinee, arms) => {
            scan_expr(scrutinee, c, escaped);
            for a in arms {
                a.guard.iter().for_each(|g| scan_expr(g, c, escaped));
                scan_block(&a.body, c, escaped);
            }
        }
        Expr::Catch(x, _, b) => {
            scan_expr(x, c, escaped);
            scan_block(b, c, escaped);
        }
        e => {
            let mut e = e.clone();
            e.children_mut(&mut |x| scan_expr(x, c, escaped));
        }
    }
}

/// What a failed `unwrap`, or `unwrap_err` when `err`, panics with.
pub(crate) fn failed_unwrap(err: bool) -> &'static str {
    if err {
        "called `Result::unwrap_err()` on an `Ok` value"
    } else {
        "called `Result::unwrap()` on an `Err` value"
    }
}

/// Rewrites `?` and `unwrap` on throwing calls. `own` is the enclosing
/// function's `(T, E)` when it throws.
fn rewrite_sites(
    b: &mut Block,
    locals: &mut Vec<Local>,
    throws: &BTreeMap<String, (B, B)>,
    own: Option<&(B, B)>,
) {
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Unwrap {
            value, error, err, ..
        } = e
            && single_call(value).is_some_and(|n| throws.contains_key(n))
        {
            let call = std::mem::replace(&mut **value, Expr::null());
            let caught = locals.len();
            locals.push(Local::new(
                Some("error".into()),
                error.clone(),
                Origin::Binder,
            ));
            let fail = Expr::call("baml.sys.panic", vec![Expr::str(failed_unwrap(*err))]);
            *e = if *err {
                let body = Expr::Block(vec![Stmt::Expr(call), Stmt::Tail(fail)]);
                Expr::Catch(
                    Box::new(body),
                    caught,
                    vec![Stmt::Tail(Expr::Local(caught))],
                )
            } else {
                Expr::Catch(Box::new(call), caught, vec![Stmt::Tail(fail)])
            };
        }
    });
    rewrite_try_values(b, locals, throws, own);
    ir::for_each_block(b, &mut |b| {
        let mut out = vec![];
        for s in std::mem::take(b) {
            match try_site(&s, locals, throws, own) {
                Some(spliced) => out.extend(spliced),
                None => out.push(s),
            }
        }
        *b = out;
    });
}

/// `match (Try(F(..))) { let v: Ok<T> => A, let r: Err<E> => R }` with `F` throwing.
fn try_site(
    s: &Stmt,
    locals: &mut Vec<Local>,
    throws: &BTreeMap<String, (B, B)>,
    own: Option<&(B, B)>,
) -> Option<Vec<Stmt>> {
    let Stmt::Match(Expr::Op(Op::Try, tried), arms) = s else {
        return None;
    };
    let callee = tried.first().and_then(single_call)?;
    let (ok_ty, err_ty) = throws.get(callee).cloned()?;
    let (mut ok_arm, mut err_arm) = (None, None);
    for a in arms {
        if let Pattern::Bind(l, Some(ty)) = &a.pat {
            if class_arg(ty, "Ok").is_some() {
                ok_arm = Some((*l, a.body.clone()));
            } else if class_arg(ty, "Err").is_some() {
                err_arm = Some((*l, a.body.clone()));
            }
        }
    }
    let ((ok, mut body), (residual, handler)) = (ok_arm?, err_arm?);
    ir::rewrite_block(&mut body, &mut |x| {
        if let Expr::Field(base, f) = x
            && **base == Expr::Local(ok)
            && f == "value"
        {
            *x = Expr::Local(ok);
        }
    });
    locals[ok].ty = ok_ty;
    let value = tried_value(tried[0].clone(), err_ty, residual, handler, locals, own);
    let mut out = vec![Stmt::Let(ok, None, value)];
    out.extend(body);
    Some(out)
}

/// What a `?` on the throwing `call` gives. `handler` is what it does with an
/// error, the local `residual` of which has type `err_ty`.
fn tried_value(
    call: Expr,
    err_ty: B,
    residual: LocalId,
    mut handler: Block,
    locals: &mut Vec<Local>,
    own: Option<&(B, B)>,
) -> Expr {
    // A `?` that converts the error reads it out of the residual.
    let residual_error = Expr::Local(residual).field("error");
    let mut converts = false;
    ir::block_visit(&handler, &mut |x| converts |= *x == residual_error);
    match own {
        Some((_, own_err)) if *own_err == err_ty && !converts => call,
        _ => {
            // Rebuild the `Err` the value-returning code expects.
            let caught = locals.len();
            locals.push(Local::new(
                Some("error".into()),
                err_ty.clone(),
                Origin::Binder,
            ));
            let err = Expr::Construct(
                B::Apply("Err".into(), vec![err_ty]),
                vec![("error".into(), Expr::Local(caught))],
            );
            // The `Err` arm returns from the function; inside `catch` its value would not.
            if let Some(last) = handler.last_mut()
                && let Stmt::Tail(x) = last
            {
                *last = Stmt::Return(Some(std::mem::replace(x, Expr::null())));
            }
            ir::rewrite_block(&mut handler, &mut |x| {
                if *x == residual_error {
                    *x = Expr::Local(caught);
                }
            });
            ir::rewrite_block(&mut handler, &mut |x| {
                if let Expr::Op(Op::FromResidual, a) = x {
                    *x = a.remove(0);
                }
                if *x == Expr::Local(residual) {
                    *x = err.clone();
                }
            });
            Expr::Catch(Box::new(call), caught, handler)
        }
    }
}

/// Rewrites each `?` on a throwing call that [`is_try_value`] into the `Ok` of
/// the call, then that into its value where nothing needs the `Ok`.
fn rewrite_try_values(
    b: &mut Block,
    locals: &mut Vec<Local>,
    throws: &BTreeMap<String, (B, B)>,
    own: Option<&(B, B)>,
) {
    let mut found = false;
    ir::rewrite_block(b, &mut |e| {
        if !is_try_value(e) {
            return;
        }
        let Expr::Match(tried, arms) = e else {
            return;
        };
        let Expr::Op(Op::Try, x) = &mut **tried else {
            return;
        };
        let Some((ok_ty, err_ty)) = single_call(&x[0]).and_then(|f| throws.get(f)).cloned() else {
            return;
        };
        let handler = arms.iter().find_map(|a| match &a.pat {
            Pattern::Bind(l, Some(t)) if class_arg(t, "Err").is_some() => {
                Some((*l, a.body.clone()))
            }
            _ => None,
        });
        let Some((residual, handler)) = handler else {
            return;
        };
        let value = tried_value(x.remove(0), err_ty, residual, handler, locals, own);
        let ok = B::Apply("Ok".into(), vec![ok_ty]);
        *e = Expr::Construct(ok, vec![("value".into(), value)]);
        found = true;
    });
    if found {
        unwrap_oks(b, locals);
    }
}

/// `Ok { value: x }.value` is `x`, and so is `v.value` for a `v` that is
/// only ever given an `Ok` and read for its value.
fn unwrap_oks(b: &mut Block, locals: &mut [Local]) {
    let ok_parts = |e: &Expr| match e {
        Expr::Construct(t, fs) if fs.len() == 1 => class_arg(t, "Ok"),
        _ => None,
    };
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Field(base, f) = e
            && f == "value"
            && ok_parts(base).is_some()
            && let Expr::Construct(_, fs) = &mut **base
        {
            *e = fs.remove(0).1;
        }
    });
    // How often each local is given an `Ok`, given anything, read, and read
    // for its value.
    let mut given: BTreeMap<LocalId, (B, usize)> = BTreeMap::new();
    let mut defs: BTreeMap<LocalId, usize> = BTreeMap::new();
    let mut reads: BTreeMap<LocalId, (usize, usize)> = BTreeMap::new();
    for s in b.iter() {
        s.visit_defs(&mut |l| *defs.entry(l).or_default() += 1);
    }
    ir::for_each_block(b, &mut |b| {
        for s in b.iter() {
            if let Stmt::Let(l, _, e) | Stmt::Set(l, e) = s
                && let Some(t) = ok_parts(e)
            {
                given.entry(*l).or_insert((t, 0)).1 += 1;
            }
        }
    });
    ir::block_visit(b, &mut |e| match e {
        Expr::Local(l) => reads.entry(*l).or_default().0 += 1,
        Expr::Field(base, f) if f == "value" => {
            if let Expr::Local(l) = **base {
                reads.entry(l).or_default().1 += 1;
            }
        }
        _ => {}
    });
    given.retain(|l, (_, n)| {
        let (all, values) = reads.get(l).copied().unwrap_or_default();
        defs.get(l) == Some(n) && all == values
    });
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Field(base, f) = e
            && f == "value"
            && let Expr::Local(l) = **base
            && given.contains_key(&l)
        {
            *e = Expr::Local(l);
        }
    });
    ir::for_each_block(b, &mut |b| {
        for s in b {
            if let Stmt::Let(l, t, e) = s
                && given.contains_key(l)
                && let Expr::Construct(_, fs) = e
            {
                let value = fs.remove(0).1;
                if reads.contains_key(l) {
                    (*t, *e) = (None, value);
                } else {
                    *s = Stmt::Expr(value);
                }
            } else if let Stmt::Set(l, e) = s
                && given.contains_key(l)
                && let Expr::Construct(_, fs) = e
            {
                *e = fs.remove(0).1;
            }
        }
    });
    for (l, (t, _)) in given {
        locals[l].ty = t;
    }
}

/// Turns the `Result` values a throwing function produces into values and throws.
struct Values<'a> {
    locals: &'a mut Vec<Local>,
    throws: &'a BTreeMap<String, (B, B)>,
    /// The type each typed match binder narrows its scrutinee to.
    narrowed: BTreeMap<LocalId, B>,
    t: B,
    e: B,
    converts: bool,
}

impl Values<'_> {
    fn value(&mut self, x: Expr) -> Expr {
        match x {
            Expr::Construct(B::Apply(c, _), mut fs) if c == "Ok" => fs.remove(0).1,
            Expr::Construct(B::Apply(c, _), mut fs) if c == "Err" => {
                Expr::Throw(Box::new(fs.remove(0).1))
            }
            Expr::Op(Op::FromResidual, mut a) => self.value(a.remove(0)),
            Expr::Local(l) if class_arg(self.local_ty(l), "Err").is_some() => {
                Expr::Throw(Box::new(Expr::Local(l).field("error")))
            }
            Expr::Local(l) if class_arg(self.local_ty(l), "Ok").is_some() => {
                Expr::Local(l).field("value")
            }
            x @ Expr::Call(..) if single_call(&x).is_some_and(|n| self.throws.contains_key(n)) => x,
            Expr::If(c, mut a, mut b) => {
                self.block_value(&mut a);
                self.block_value(&mut b);
                Expr::If(c, a, b)
            }
            Expr::Match(c, mut arms) => {
                for a in &mut arms {
                    self.block_value(&mut a.body);
                }
                Expr::Match(c, arms)
            }
            // A `?`'s residual is only ever an `Err`.
            Expr::Local(l)
                if result_parts(self.local_ty(l)).is_some_and(|(t, _)| t == B::Never) =>
            {
                let ty = B::Apply("Err".into(), vec![self.e.clone()]);
                let err = self.fresh("err", ty.clone());
                let thrown = Expr::Throw(Box::new(Expr::Local(err).field("error")));
                let arm = Arm {
                    pat: Pattern::Bind(err, Some(ty)),
                    guard: None,
                    body: vec![Stmt::Tail(thrown)],
                };
                Expr::Match(Box::new(Expr::Local(l)), vec![arm])
            }
            // Through a function, as BAML may know which of the two `x` is
            // and reject a `match` with an arm for the other.
            x => {
                self.converts = true;
                let value = Box::new(Expr::Path(vec![RESULT_VALUE.into()]));
                let types = vec![self.t.clone(), self.e.clone()];
                Expr::Invoke(Box::new(Expr::TypeArgs(value, types)), vec![x])
            }
        }
    }

    fn local_ty(&self, l: LocalId) -> &B {
        self.narrowed.get(&l).unwrap_or(&self.locals[l].ty)
    }

    fn fresh(&mut self, name: &str, ty: B) -> LocalId {
        self.locals
            .push(Local::new(Some(name.into()), ty, Origin::Binder));
        self.locals.len() - 1
    }

    /// The block's value: its trailing `Tail`, or the tails of a trailing `if`/`match`.
    fn block_value(&mut self, b: &mut Block) {
        let unit = self.t == B::Null;
        match b.pop() {
            Some(Stmt::Tail(x)) => match self.value(x) {
                Expr::Lit(ir::Lit::Null) if unit => {}
                v @ Expr::Throw(_) => b.push(Stmt::Expr(v)),
                v => b.push(Stmt::Tail(v)),
            },
            Some(Stmt::If(c, mut x, mut y)) => {
                self.block_value(&mut x);
                self.block_value(&mut y);
                b.push(Stmt::If(c, x, y));
            }
            Some(Stmt::Match(c, mut arms)) => {
                for a in &mut arms {
                    self.block_value(&mut a.body);
                }
                b.push(Stmt::Match(c, arms));
            }
            Some(s) => b.push(s),
            None => {}
        }
    }

    /// Every `return` outside lambdas.
    fn returns(&mut self, b: &mut Block) {
        for s in b.iter_mut() {
            if let Stmt::Return(Some(x)) = s {
                *s = match self.value(std::mem::replace(x, Expr::null())) {
                    v @ Expr::Throw(_) => Stmt::Expr(v),
                    Expr::Lit(ir::Lit::Null) if self.t == B::Null => Stmt::Return(None),
                    v => Stmt::Return(Some(v)),
                };
            }
            s.header_exprs_mut(&mut |e| self.expr_returns(e));
            if let Stmt::While(c, _) = s {
                self.expr_returns(c);
            }
            for inner in s.blocks_mut() {
                self.returns(inner);
            }
        }
    }

    /// The returns in the blocks `e` holds. A lambda's returns are its own.
    fn expr_returns(&mut self, e: &mut Expr) {
        match e {
            Expr::Lambda(..) => {}
            Expr::Block(b) => self.returns(b),
            Expr::Catch(x, _, b) => {
                self.expr_returns(x);
                self.returns(b);
            }
            Expr::If(c, a, b) => {
                self.expr_returns(c);
                self.returns(a);
                self.returns(b);
            }
            Expr::Match(c, arms) => {
                self.expr_returns(c);
                for arm in arms {
                    if let Some(g) = &mut arm.guard {
                        self.expr_returns(g);
                    }
                    self.returns(&mut arm.body);
                }
            }
            e => e.children_mut(&mut |c| self.expr_returns(c)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fn_ir(body: Block) -> FnIr {
        FnIr {
            id: Some(FunDeclId::ZERO),
            name: "g".into(),
            decl: "g".into(),
            ns: vec![],
            locals: vec![Local::new(None, B::Null, Origin::Return)],
            body,
            params: vec![],
            result: B::Null,
            generics: vec![],
            is_test: false,
            should_panic: false,
            fixed_sig: false,
        }
    }

    #[test]
    fn a_throwing_rust_call_used_as_a_value_catches_into_err() {
        let call = Expr::Call(vec!["f".into()], vec![]);
        let unwrap = Expr::Unwrap {
            value: Box::new(call.clone()),
            ok: B::Int,
            error: B::String,
            err: false,
        };
        let mut fns = [fn_ir(vec![Stmt::Expr(unwrap), Stmt::Tail(call.clone())])];
        let rust = BTreeMap::from([("f".to_owned(), (B::Int, B::String))]);
        apply(&mut fns, &rust);
        let [f] = &fns;
        // `unwrap` panics on the error.
        let Stmt::Expr(Expr::Catch(unwrapped, _, handler)) = &f.body[0] else {
            panic!("{:?}", f.body[0]);
        };
        assert_eq!(**unwrapped, call);
        assert!(
            matches!(&handler[..], [Stmt::Tail(Expr::Call(p, _))] if p.join(".") == "baml.sys.panic"),
            "{handler:?}"
        );
        // A value use rebuilds the `Result`.
        let Stmt::Tail(Expr::Catch(ok, caught, handler)) = &f.body[1] else {
            panic!("{:?}", f.body[1]);
        };
        assert_eq!(
            **ok,
            Expr::Construct(
                B::Apply("Ok".into(), vec![B::Int]),
                vec![("value".into(), call)]
            )
        );
        assert_eq!(f.locals[*caught].ty, B::String);
        assert_eq!(
            handler,
            &vec![Stmt::Tail(Expr::Construct(
                B::Apply("Err".into(), vec![B::String]),
                vec![("error".into(), Expr::Local(*caught))]
            ))]
        );
    }
}
