//! Readability passes over a lowered body.
//!
//! Order matters; `simplify` runs them in sequence. Each pass keeps the
//! body's meaning and only changes how it reads.

use crate::format::{bare_arg, decode_format};
use crate::fresh::drop_fresh_copies;
use crate::ir::{self, Arm, Block, Expr, Lit, Local, LocalId, Op, Origin, Pattern, Stmt};
use crate::lower::{big, small};
use baml_codegen::Ty as B;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn simplify(locals: &mut Vec<Local>, b: &mut Block) {
    restructure(locals, b);
    finish(locals, b);
}

/// Everything but resolving markers, which crate-level analyses still read.
pub(crate) fn restructure(locals: &mut Vec<Local>, b: &mut Block) {
    split_by_assignment(locals, b, |l| {
        matches!(l.origin, Origin::User | Origin::Temp)
    });
    split_tuples(locals, b);
    inline_temps(locals, b);
    resugar_asserts(b);
    fold_returns(b);
    // Those of the result that `fold_returns` leaves have code before their
    // `return`.
    split_by_assignment(locals, b, |l| {
        l.origin == Origin::Return && default_value(&l.ty).is_none()
    });
    inline_temps(locals, b);
    resugar_for(b);
    rename_binders(locals, b);
    crate::item_writes::apply(locals, b);
    resugar_loops(b);
    lower_multi_level_exits(locals, b);
    tidy_ifs(b);
    prune_decided_matches(locals, b);
    flatten_guards(locals, b);
    tailify(b);
    split_by_branch(locals, b);
    declare_locals(locals, b);
    inline_lets(locals, b);
    collapse_moves(locals, b);
    destructure_tuples(locals, b);
}

pub(crate) fn finish(locals: &mut Vec<Local>, b: &mut Block) {
    collapse_moves(locals, b);
    own_hand_advanced(locals, b);
    forward_ranges(locals, b);
    inline_pulled(locals, b);
    promote_tails(b);
    unwraps(locals, b);
    finalize(b);
    type_iterated(locals, b);
    resolve_known_matches(b);
    fold_conditions(b);
    drop_noops(b);
    drop_idle(locals, b);
    fold_casts(b);
    drop_fresh_copies(b);
    rename_binders(locals, b);
    collapse_moves(locals, b);
    join_cow_arms(b);
}

/// Drops conversions between `int` and `bigint` that undo each other or only
/// serve a comparison.
fn fold_casts(b: &mut Block) {
    /// `e` as an `int`, when it is one in all but its type.
    fn narrow(e: &Expr) -> Option<Expr> {
        match e {
            Expr::Call(f, a) if *f == ["to_bigint"] && a.len() == 1 => Some(a[0].clone()),
            Expr::Lit(Lit::BigInt(n)) => {
                let n = n.to_i128().filter(|n| i64::try_from(*n).is_ok())?;
                Some(Expr::Lit(Lit::Int(n)))
            }
            _ => None,
        }
    }
    ir::rewrite_block(b, &mut |e| {
        let new = match e {
            Expr::Call(f, a) if *f == ["to_int"] && a.len() == 1 => narrow(&a[0]),
            Expr::Binary(op @ ("<" | "<=" | ">" | ">=" | "==" | "!="), x, y) => {
                // Two literals have no need of it.
                let literal = |e: &Expr| matches!(e, Expr::Lit(_));
                match (narrow(x), narrow(y)) {
                    (Some(x), Some(y)) if !(literal(&x) && literal(&y)) => {
                        Some(Expr::bin(op, x, y))
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(new) = new {
            *e = new;
        }
    });
}

/// A `match` on a local that an enclosing arm already decided keeps only the
/// arms that can run. Control-flow reconstruction copies code
/// into both arms of the first test, and BAML rejects the arm that a
/// narrowed scrutinee makes unreachable.
fn prune_decided_matches(locals: &[Local], b: &mut Block) {
    let cx = Prune { locals };
    prune_block(b, &mut BTreeMap::new(), &cx);
}

struct Prune<'a> {
    locals: &'a [Local],
}

impl Prune<'_> {
    /// Whether `e` is `null`, when that is certain.
    fn nullness(&self, e: &Expr) -> Option<bool> {
        match e {
            Expr::Lit(Lit::Null) => Some(true),
            Expr::Lit(_)
            | Expr::Construct(..)
            | Expr::Tuple(_)
            | Expr::Array(_)
            | Expr::Template(_)
            | Expr::Binary(..)
            | Expr::Not(_)
            | Expr::Neg(_) => Some(false),
            Expr::Local(l) => match &self.locals[*l].ty {
                B::Int | B::BigInt | B::Float | B::Bool | B::String | B::Array(_) | B::Tuple(_) => {
                    Some(false)
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl Prune<'_> {
    /// `fact` about the local `x`, or that it is of the one class of its
    /// union that `fact` leaves: BAML narrows it to that one, and rejects a
    /// later test for any other.
    fn one_left(&self, x: LocalId, fact: Fact) -> Fact {
        let (Fact::Not(classes), B::Union(members)) = (&fact, &self.locals[x].ty) else {
            return fact;
        };
        let heads: Option<Vec<&str>> = members.iter().map(class_head).collect();
        let Some(heads) = heads else {
            return fact;
        };
        let mut left = heads.iter().filter(|h| !classes.iter().any(|c| c == *h));
        match (left.next(), left.next()) {
            (Some(only), None) => Fact::Is((*only).to_string()),
            _ => fact,
        }
    }
}

/// The null arm and the other arm of `match (x) { null => .., let v => .. }`.
/// The other arm may name a type: the match is exhaustive, so it holds every
/// value but `null`.
fn option_arms(arms: &[Arm]) -> Option<(usize, usize)> {
    let [a, b] = arms else {
        return None;
    };
    if a.guard.is_some() || b.guard.is_some() {
        return None;
    }
    let catch_all = |p: &Pattern| matches!(p, Pattern::Wild | Pattern::Bind(..));
    match (&a.pat, &b.pat) {
        (Pattern::Lit(Lit::Null), p) if catch_all(p) => Some((0, 1)),
        _ => None,
    }
}

/// What an enclosing `match` or an assignment says about a local.
#[derive(Clone, Debug)]
enum Fact {
    Null(bool),
    /// Not `null`, as an assignment says. BAML narrows the local at some
    /// assignments only: not at a `let` with a type.
    Assigned,
    /// Of this class.
    Is(String),
    /// Of none of these classes.
    Not(Vec<String>),
}

type Facts = BTreeMap<LocalId, Fact>;

/// What `match (x) { .. }` with these arms says about `x` in each arm, when
/// every arm tests for a class and only the last can be a catch-all.
fn class_facts(arms: &[Arm]) -> Option<Vec<Fact>> {
    let mut before = vec![];
    let mut out = vec![];
    for (i, a) in arms.iter().enumerate() {
        match &a.pat {
            Pattern::Bind(_, Some(t)) | Pattern::Type(t) => {
                let class = class_head(t)?.to_string();
                out.push(Fact::Is(class.clone()));
                if a.guard.is_none() {
                    before.push(class);
                }
            }
            Pattern::Wild | Pattern::Bind(_, None) if i + 1 == arms.len() => {
                out.push(Fact::Not(before.clone()));
            }
            _ => return None,
        }
    }
    Some(out)
}

/// Drops the arms of `match (x) { .. }` that `known` rules out, then gives
/// the body of the one arm left, if one is.
fn decided_arm(e: &Expr, arms: &mut Vec<Arm>, known: &Facts) -> Option<Block> {
    let Expr::Local(x) = e else {
        return None;
    };
    let fact = known.get(x)?;
    let is_null = match fact {
        Fact::Null(is_null) => *is_null,
        Fact::Assigned => false,
        Fact::Is(class) => {
            let arm = &arms[known_arm(class, arms)?];
            return Some(bound_body(arm, Expr::Local(*x)));
        }
        Fact::Not(classes) => {
            class_facts(arms)?;
            let ruled_out = |a: &Arm| {
                let (Pattern::Bind(_, Some(t)) | Pattern::Type(t)) = &a.pat else {
                    return false;
                };
                class_head(t).is_some_and(|h| classes.iter().any(|c| c == h))
            };
            if arms.iter().all(ruled_out) {
                return None;
            }
            arms.retain(|a| !ruled_out(a));
            let [only] = arms.as_slice() else {
                return None;
            };
            let all = matches!(only.pat, Pattern::Wild | Pattern::Bind(_, None));
            return (all && only.guard.is_none()).then(|| bound_body(only, Expr::Local(*x)));
        }
    };
    let (null, other) = option_arms(arms)?;
    if is_null {
        return Some(arms[null].body.clone());
    }
    let mut body = arms[other].body.clone();
    if let Pattern::Bind(w, _) = arms[other].pat {
        let mut used = false;
        ir::block_visit(&body, &mut |e| used |= *e == Expr::Local(w));
        if used {
            let value = match fact {
                Fact::Assigned => Expr::bin(
                    "??",
                    Expr::Local(*x),
                    Expr::call("baml.sys.panic", vec![Expr::str("assigned a value")]),
                ),
                _ => Expr::Local(*x),
            };
            body.insert(0, Stmt::Let(w, None, value));
        }
    }
    Some(body)
}

/// Facts learned from assignments in `b` hold in `b` only, until the local
/// is written again; a loop body starts without the facts of the locals it
/// writes, as a later iteration may follow such a write.
fn prune_block(b: &mut Block, outer: &mut Facts, p: &Prune) {
    let known = &mut outer.clone();
    let mut i = 0;
    while i < b.len() {
        if let Stmt::Match(Expr::Local(_), arms) = &b[i]
            && arms.iter().all(|a| a.guard.is_none() && a.body.is_empty())
        {
            b.remove(i);
            continue;
        }
        if let Stmt::Match(e, arms) = &mut b[i]
            && let Some(body) = decided_arm(e, arms, known)
        {
            b.splice(i..=i, body);
            continue;
        }
        let w = writes(&b[i]);
        if matches!(b[i], Stmt::Loop(_) | Stmt::While(..) | Stmt::For(..)) {
            known.retain(|l, _| !w.contains(l));
        }
        let s = &mut b[i];
        s.header_exprs_mut(&mut |e| prune_expr(e, known, p));
        if let Stmt::While(c, _) = s {
            prune_expr(c, known, p);
        }
        let mut after = None;
        match s {
            Stmt::Match(e, arms) => prune_arms(e, arms, known, p),
            Stmt::If(c, then, els) if let Some((x, null_then)) = null_test(c) => {
                for (b, null) in [(&mut *then, null_then), (&mut *els, !null_then)] {
                    let mut inside = known.clone();
                    inside.insert(x, Fact::Null(null));
                    prune_block(b, &mut inside, p);
                }
                // Past an `if` one arm of which always leaves, the other's test holds.
                after = match (ir::diverges(then), ir::diverges(els)) {
                    (true, false) => Some((x, Fact::Null(!null_then))),
                    (false, true) => Some((x, Fact::Null(null_then))),
                    _ => None,
                };
            }
            s => {
                for inner in s.blocks_mut() {
                    prune_block(inner, known, p);
                }
            }
        }
        known.retain(|l, _| !w.contains(l));
        if let Some((x, fact)) = after
            && !w.contains(&x)
        {
            known.insert(x, fact);
        }
        if let Stmt::Set(l, e) | Stmt::Let(l, _, e) | Stmt::Assign(Expr::Local(l), e) = &b[i] {
            let copied = match e {
                Expr::Local(of) => known.get(of).cloned(),
                _ => None,
            };
            let fact = copied.or_else(|| {
                let null = p.nullness(e)?;
                Some(if null {
                    Fact::Null(true)
                } else {
                    Fact::Assigned
                })
            });
            if let Some(fact) = fact {
                known.insert(*l, fact);
            }
        }
        i += 1;
    }
}

/// The local `c` tests against `null`, and whether `c` holds when it is `null`.
fn null_test(c: &Expr) -> Option<(LocalId, bool)> {
    match c {
        Expr::Not(c) => null_test(c).map(|(x, null)| (x, !null)),
        Expr::Binary(op @ ("==" | "!="), a, b) => match (&**a, &**b) {
            (Expr::Local(x), Expr::Lit(Lit::Null)) | (Expr::Lit(Lit::Null), Expr::Local(x)) => {
                Some((*x, *op == "=="))
            }
            _ => None,
        },
        _ => None,
    }
}

fn prune_arms(e: &Expr, arms: &mut [Arm], known: &mut Facts, p: &Prune) {
    let facts = match e {
        Expr::Local(x) if !known.contains_key(x) => match option_arms(arms) {
            Some((null, _)) => {
                let facts = (0..arms.len()).map(|i| Fact::Null(i == null));
                Some((*x, facts.collect()))
            }
            None => class_facts(arms).map(|facts| {
                let facts = facts.into_iter().map(|f| p.one_left(*x, f));
                (*x, facts.collect::<Vec<_>>())
            }),
        },
        _ => None,
    };
    let by_class = class_facts(arms).is_some();
    for (i, arm) in arms.iter_mut().enumerate() {
        if let Some((x, facts)) = &facts {
            known.insert(*x, facts[i].clone());
        }
        // The binder is the matched value.
        if by_class
            && let Pattern::Bind(v, Some(t)) = &arm.pat
            && let Some(class) = class_head(t)
        {
            known.insert(*v, Fact::Is(class.to_string()));
        }
        if let Some(g) = &mut arm.guard {
            prune_expr(g, known, p);
        }
        prune_block(&mut arm.body, known, p);
        if let Some((x, _)) = &facts {
            known.remove(x);
        }
    }
}

fn prune_expr(e: &mut Expr, known: &mut Facts, p: &Prune) {
    if let Expr::Match(x, arms) = e
        && let Some(body) = decided_arm(x, arms, known)
    {
        *e = Expr::Block(body);
    }
    match e {
        // A lambda runs later, when assignments may have changed anything.
        Expr::Lambda(_, _, b) => prune_block(b, &mut BTreeMap::new(), p),
        Expr::Block(b) => prune_block(b, known, p),
        Expr::Catch(x, _, b) => {
            prune_expr(x, known, p);
            prune_block(b, known, p);
        }
        Expr::If(c, then, els) => {
            prune_expr(c, known, p);
            prune_block(then, known, p);
            prune_block(els, known, p);
        }
        Expr::Match(x, arms) => {
            prune_expr(x, known, p);
            prune_arms(x, arms, known, p);
        }
        e => e.children_mut(&mut |c| prune_expr(c, known, p)),
    }
}

/// `match (x) { null => return .., let v => { rest } }`, where every arm but
/// one binding arm diverges, becomes `let v = match (x) { null => return ..,
/// let w => w }; rest`. Each `?` would otherwise nest the rest of the
/// function one level deeper, past what BAML parses.
fn flatten_guards(locals: &mut Vec<Local>, b: &mut Block) {
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            let Stmt::Match(_, arms) = &b[i] else {
                i += 1;
                continue;
            };
            let live: Vec<usize> = (0..arms.len())
                .filter(|&k| !ir::diverges(&arms[k].body))
                .collect();
            let [k] = live.as_slice() else {
                i += 1;
                continue;
            };
            let k = *k;
            let (Pattern::Bind(x, ty), None) = (&arms[k].pat, &arms[k].guard) else {
                i += 1;
                continue;
            };
            if arms.len() < 2 {
                i += 1;
                continue;
            }
            let (x, ty) = (*x, ty.clone());
            let Stmt::Match(scrutinee, mut arms) = b.remove(i) else {
                unreachable!()
            };
            let w = locals.len();
            locals.push(Local::new(
                locals[x].name.clone(),
                locals[x].ty.clone(),
                Origin::Binder,
            ));
            let rest = std::mem::replace(
                &mut arms[k],
                Arm {
                    pat: Pattern::Bind(w, ty),
                    guard: None,
                    body: vec![Stmt::Tail(Expr::Local(w))],
                },
            )
            .body;
            // `x` is now a variable the flattened `let` declares, not a binder.
            locals[x].origin = Origin::Temp;
            b.insert(i, Stmt::Set(x, Expr::Match(Box::new(scrutinee), arms)));
            // The rest is scanned next, so its own guards flatten too.
            for (j, s) in rest.into_iter().enumerate() {
                b.insert(i + 1 + j, s);
            }
            i += 1;
        }
    });
}

/// A closure body: `simplify`, then `(p) -> { let w = p; ... }` becomes `(w) -> { ... }`.
pub(crate) fn simplify_lambda(locals: &mut Vec<Local>, b: &mut Block, params: &[LocalId]) {
    simplify(locals, b);
    while let Some(Stmt::Let(w, _, Expr::Local(p))) = b.first() {
        let (w, p) = (*w, *p);
        if !params.contains(&p) {
            break;
        }
        b.remove(0);
        rename_local(b, w, p);
        locals[p].name = locals[w].name.take();
    }
}

pub(crate) fn is_pure(e: &Expr) -> bool {
    const PURE_METHODS: &[&str] = &[
        "length",
        "byte_length",
        "chars",
        "slice",
        "at",
        "char_count",
        "includes",
        "to_string",
    ];
    let mut pure = true;
    e.visit(&mut |x| match x {
        Expr::Method(_, m, _) if PURE_METHODS.contains(&m.as_str()) => {}
        Expr::Call(p, _) if p.len() == 1 && matches!(p[0].as_str(), "to_bigint" | "to_int") => {}
        Expr::Call(p, _)
            if p.len() == 3
                && p[1] == "rstd"
                && matches!(
                    p[2].as_str(),
                    "unsigned" | "int_fits" | "big_fits" | "int_wrapping" | "big_wrapping"
                ) => {}
        Expr::Op(
            Op::Range(_)
            | Op::RangeFrom
            | Op::Format
            | Op::FmtArg(_)
            | Op::IntoIter
            | Op::IterMut
            | Op::FromResidual,
            _,
        ) => {}
        Expr::Call(..)
        | Expr::Invoke(..)
        | Expr::Method(..)
        | Expr::Hole(..)
        | Expr::Lambda(..)
        | Expr::Op(..) => pure = false,
        Expr::Throw(_) => pure = false,
        _ => {}
    });
    pure
}

/// Whether `e` is the value of a `Cell`, which any call may write.
fn is_cell_value(e: &Expr) -> bool {
    matches!(e, Expr::Field(_, f) if f == "value")
}

/// Whether `e` gives the same value after any other code as before it.
fn is_movable(e: &Expr) -> bool {
    let mut reads_cell = false;
    e.visit(&mut |x| reads_cell |= is_cell_value(x));
    is_pure(e) && !reads_cell
}

fn base_local(e: &Expr) -> Option<LocalId> {
    match e {
        Expr::Local(l) => Some(*l),
        Expr::Field(b, _) | Expr::Index(b, _) => base_local(b),
        _ => None,
    }
}

/// Locals a statement's header writes: assignments and mutating-method receivers.
fn header_writes(s: &Stmt) -> BTreeSet<LocalId> {
    let mut w = BTreeSet::new();
    match s {
        Stmt::Set(l, _) | Stmt::Let(l, _, _) => {
            w.insert(*l);
        }
        Stmt::Assign(a, _) => w.extend(base_local(a)),
        _ => {}
    }
    s.header_exprs(&mut |e| {
        e.visit(&mut |x| {
            if let Expr::Method(r, _, _) = x {
                w.extend(base_local(r));
            }
        });
    });
    w
}

fn is_temp(locals: &[Local], l: LocalId) -> bool {
    locals[l].origin == Origin::Temp
}

/// Folds single-definition, single-use temporaries into their use, and drops
/// dead pure ones.
pub(crate) fn inline_temps(locals: &[Local], b: &mut Block) {
    let u = ir::use_counts(b);
    let d = ir::def_counts(b);
    let cands: BTreeSet<LocalId> = d
        .iter()
        .filter(|(l, n)| **n == 1 && u.get(l) == Some(&1) && is_temp(locals, **l))
        .map(|(l, _)| *l)
        .collect();
    let dead: BTreeSet<LocalId> = d
        .keys()
        .filter(|l| !u.contains_key(l) && is_temp(locals, **l))
        .copied()
        .collect();
    inline_block(locals, b, &cands, &dead);
}

/// The lists, maps and objects `s` names outside what only reads them: code
/// it calls may change them.
fn may_change(locals: &[Local], s: &Stmt) -> BTreeSet<LocalId> {
    let mut out = BTreeSet::new();
    s.visit_exprs(&mut |e| {
        if is_pure(e) {
            return;
        }
        e.visit(&mut |x| {
            if let Expr::Local(l) = x
                && !matches!(
                    locals[*l].ty,
                    B::Int | B::BigInt | B::Float | B::Bool | B::String | B::Null
                )
            {
                out.insert(*l);
            }
        });
    });
    out
}

/// Whether `e` is `[]`, or what its `into_iter` gives.
fn is_empty_list(e: &Expr) -> bool {
    match e {
        Expr::Array(items) => items.is_empty(),
        Expr::Op(Op::IntoIter, of) => of.len() == 1 && is_empty_list(&of[0]),
        _ => false,
    }
}

/// Whether BAML gives the list `e`, or what its `into_iter` gives, another type
/// than `t`: it has no items, or they are variants of the enum in `t`.
fn is_narrower_list(t: &B, e: &Expr) -> bool {
    match (t, e) {
        (B::Array(t), Expr::Array(items)) => {
            items.is_empty() || items.iter().any(|x| is_narrower(t, x))
        }
        (_, Expr::Op(Op::IntoIter, of)) => of.len() == 1 && is_narrower_list(t, &of[0]),
        _ => false,
    }
}

/// Whether the literal `e` is of a narrower type than `t`.
fn is_narrower(t: &B, e: &Expr) -> bool {
    match (t, e) {
        (B::Optional(_), Expr::Lit(_) | Expr::Construct(..)) => true,
        (_, Expr::Construct(class, _)) => class != t,
        (B::Tuple(ts), Expr::Tuple(es)) => ts.iter().zip(es).any(|(t, e)| is_narrower(t, e)),
        (B::Array(_), Expr::Array(_)) => is_narrower_list(t, e),
        _ => false,
    }
}

/// The list that `e` is, or that its `into_iter` iterates.
fn listed(e: Expr) -> Expr {
    match e {
        Expr::Op(Op::IntoIter, mut of) if of.len() == 1 => listed(of.remove(0)),
        e => e,
    }
}

/// A temporary to fold into its use.
struct Pending {
    local: LocalId,
    value: Expr,
    /// How many statements came before it.
    after: usize,
    /// The locals `value` reads, and whether it [`is_movable`]: every
    /// statement up to the use asks, and the value can be large.
    reads: BTreeSet<LocalId>,
    movable: bool,
}

impl Pending {
    fn new(local: LocalId, value: Expr, after: usize) -> Pending {
        let mut reads = BTreeSet::new();
        value.visit(&mut |x| {
            if let Expr::Local(r) = x {
                reads.insert(*r);
            }
        });
        let movable = is_movable(&value);
        Pending {
            local,
            value,
            after,
            reads,
            movable,
        }
    }
}

/// Writes to `out` the temporaries that `s` could interfere with, or that it
/// uses in a nested block.
fn flush(locals: &[Local], s: &Stmt, pending: &mut Vec<Pending>, out: &mut Block) {
    let mut w = header_writes(s);
    w.extend(may_change(locals, s));
    let mut nested = BTreeSet::new();
    if s.has_blocks() {
        s.visit_exprs(&mut |e| {
            e.visit(&mut |x| {
                if let Expr::Local(l) = x {
                    nested.insert(*l);
                }
            });
        });
    }
    let mut impure = s.has_blocks() || matches!(s, Stmt::Assign(a, _) if is_cell_value(a));
    s.header_exprs(&mut |e| impure |= !is_pure(e));
    // A loop and the statement that makes its iterator stay together.
    let mut iterator = match s {
        Stmt::Loop(_) => out.len().checked_sub(1),
        _ => None,
    };
    let before = out.len();
    let interferes = |p: &mut Pending| {
        !p.reads.is_disjoint(&w) || (impure && !p.movable) || nested.contains(&p.local)
    };
    for p in pending.extract_if(.., interferes) {
        let set = Stmt::Set(p.local, p.value);
        match &mut iterator {
            Some(at) if p.after < before => {
                out.insert(*at, set);
                *at += 1;
            }
            _ => out.push(set),
        }
    }
}

fn inline_block(
    locals: &[Local],
    b: &mut Block,
    cands: &BTreeSet<LocalId>,
    dead: &BTreeSet<LocalId>,
) {
    let stmts = std::mem::take(b);
    let mut out: Block = Vec::with_capacity(stmts.len());
    let mut pending: Vec<Pending> = vec![];
    for mut s in stmts {
        for inner in s.blocks_mut() {
            inline_block(locals, inner, cands, dead);
        }
        s.header_exprs_mut(&mut |e| {
            // The type of the list put in last, if BAML gives it another.
            let mut narrowed = None;
            e.rewrite(&mut |x| {
                if let Expr::Local(l) = x
                    && let Some(i) = pending.iter().position(|p| p.local == *l)
                {
                    let t = &locals[*l].ty;
                    *x = pending.remove(i).value;
                    narrowed = is_narrower_list(t, x).then(|| t.clone());
                } else if let Expr::Method(list, m, _) = x
                    && m == "iter"
                    && let Some(t) = narrowed.take()
                    && is_narrower_list(&t, list)
                {
                    let items = std::mem::replace(&mut **list, Expr::null());
                    **list = typed(t, listed(items));
                }
            });
        });
        if !pending.is_empty() {
            flush(locals, &s, &mut pending, &mut out);
        }
        match s {
            Stmt::Set(l, e) if cands.contains(&l) => pending.push(Pending::new(l, e, out.len())),
            Stmt::Set(l, e) if dead.contains(&l) => {
                if !is_pure(&e) {
                    out.push(Stmt::Expr(e));
                }
            }
            s => out.push(s),
        }
    }
    out.extend(pending.into_iter().map(|p| Stmt::Set(p.local, p.value)));
    *b = out;
}

/// `if (a == b) {} else { assert_failed }` becomes `assert.equal(a, b)`.
pub(crate) fn resugar_asserts(b: &mut Block) {
    // What the failure's message is made of may come before it.
    fn fails(b: &[Stmt]) -> bool {
        matches!(b.split_last(), Some((Stmt::Expr(Expr::Op(Op::AssertFailed, _)), before))
        if before.iter().all(|s| {
            matches!(s, Stmt::Set(_, e) | Stmt::Let(_, _, e) if is_pure(e))
        }))
    }
    fn asserted(c: &Expr) -> Stmt {
        Stmt::Expr(match c {
            Expr::Binary("==", x, y) => {
                Expr::call("assert.equal", vec![(**x).clone(), (**y).clone()])
            }
            c => Expr::call("assert.is_true", vec![c.clone()]),
        })
    }
    ir::for_each_block(b, &mut |b| {
        for s in b.iter_mut() {
            if let Stmt::If(c, then, els) = s
                && then.is_empty()
                && fails(els)
            {
                *s = asserted(c);
            }
        }
        // The success returns, and the failure is the rest of the block.
        let last = b.iter().rposition(|s| matches!(s, Stmt::If(..)));
        if let Some(i) = last
            && let Stmt::If(c, then, els) = &b[i]
            && els.is_empty()
            && matches!(then.last(), Some(Stmt::Return(_)))
            && fails(&b[i + 1..])
        {
            let mut rest = vec![asserted(c)];
            rest.extend(then.iter().cloned());
            b.splice(i.., rest);
        }
    });
}

/// `loop { if (c) { body } else { break } }` becomes `while (c) { body }`.
pub(crate) fn resugar_loops(b: &mut Block) {
    ir::for_each_block(b, &mut |b| {
        for s in b.iter_mut() {
            if let Stmt::Loop(body) = s
                && let Some(Stmt::If(c, then, els)) = body.first()
            {
                let (c, mut inner) = match (then.as_slice(), els.as_slice()) {
                    (_, [Stmt::Break(0)]) => (c.clone(), then.clone()),
                    ([Stmt::Break(0)], _) => (negate(c), els.clone()),
                    _ => continue,
                };
                if body.len() > 1 {
                    if ir::diverges(&inner) {
                        continue;
                    }
                    inner.extend(body[1..].iter().cloned());
                }
                // `break 0` inside the old if-arm still exits the same loop.
                *s = Stmt::While(c, inner);
            }
            if let Stmt::Loop(body) | Stmt::While(_, body) | Stmt::For(_, _, body) = s
                && matches!(body.last(), Some(Stmt::Continue(0)))
            {
                body.pop();
            }
        }
    });
}

pub(crate) fn negate(c: &Expr) -> Expr {
    let flip = |op: &'static str, a: &Expr, b: &Expr| Expr::bin(op, a.clone(), b.clone());
    match c {
        Expr::Not(x) => (**x).clone(),
        Expr::Binary("==", a, b) => flip("!=", a, b),
        Expr::Binary("!=", a, b) => flip("==", a, b),
        Expr::Binary("<", a, b) => flip(">=", a, b),
        Expr::Binary(">=", a, b) => flip("<", a, b),
        Expr::Binary(">", a, b) => flip("<=", a, b),
        Expr::Binary("<=", a, b) => flip(">", a, b),
        c => Expr::Not(Box::new(c.clone())),
    }
}

/// `it = into_iter(e); loop { match (next(it)) { null => break, let x => body } }`
/// becomes `for (let x in e) { body }`.
pub(crate) fn resugar_for(b: &mut Block) {
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i + 1 < b.len() {
            if let Stmt::Set(it, Expr::Op(Op::IntoIter, args)) = &b[i]
                && let Stmt::Loop(body) = &b[i + 1]
                && let Some(Stmt::Match(Expr::Op(Op::Next, nargs), arms)) = body.first()
                && nargs.first() == Some(&Expr::Local(*it))
                && arms.len() == 2
                && arms[0].pat == Pattern::Lit(Lit::Null)
                && matches!(arms[0].body.as_slice(), [Stmt::Break(0)])
                && let Pattern::Bind(var, item) = &arms[1].pat
            {
                let var = *var;
                let iterable = args[0].clone();
                let mut inner = arms[1].body.clone();
                // The loop gives a nullable item itself, where `next` wraps it.
                if matches!(item, Some(B::Apply(some, _)) if some == "Some") {
                    ir::rewrite_block(&mut inner, &mut |e| {
                        if matches!(e, Expr::Field(some, field) if **some == Expr::Local(var) && field == "value")
                        {
                            *e = Expr::Local(var);
                        }
                    });
                }
                inner.extend(body[1..].iter().cloned());
                if matches!(inner.last(), Some(Stmt::Continue(0))) {
                    inner.pop();
                }
                b[i] = Stmt::For(var, iterable, inner);
                b.remove(i + 1);
            }
            i += 1;
        }
    });
}

/// `match (x) { let v => { let c = v; ... } }`: name the binder `c`, when only
/// its arm uses that.
pub(crate) fn rename_binders(locals: &mut [Local], b: &mut Block) {
    let d = ir::def_counts(b);
    let uses = local_counts(b);
    let mut renames: Vec<(LocalId, LocalId)> = vec![];
    ir::for_each_block(b, &mut |b| {
        for s in b.iter_mut() {
            let mut targets: Vec<(&mut LocalId, &mut Block)> = match s {
                Stmt::For(x, _, body) => vec![(x, body)],
                Stmt::Match(_, arms) => arms
                    .iter_mut()
                    .filter_map(|a| match &mut a.pat {
                        Pattern::Bind(x, _) => Some((x, &mut a.body)),
                        _ => None,
                    })
                    .collect(),
                _ => vec![],
            };
            for (x, body) in &mut targets {
                if let Some(Stmt::Set(c, Expr::Local(src)) | Stmt::Let(c, None, Expr::Local(src))) =
                    body.first()
                    && *src == **x
                    && d.get(c) == Some(&1)
                    && matches!(locals[*c].origin, Origin::User | Origin::Temp)
                    && uses.get(c) == local_counts(body).get(c)
                {
                    let c = *c;
                    body.remove(0);
                    rename_local(body, **x, c);
                    renames.push((**x, c));
                    **x = c;
                }
            }
        }
    });
    for (_, c) in renames {
        locals[c].origin = Origin::Binder;
    }
}

/// Splits a single-assignment tuple temporary read only through its fields
/// into one temporary per field.
pub(crate) fn split_tuples(locals: &mut Vec<Local>, b: &mut Block) {
    fn find(b: &Block, d: &BTreeMap<LocalId, usize>, out: &mut BTreeMap<LocalId, usize>) {
        for s in b {
            if let Stmt::Set(l, Expr::Tuple(xs)) = s
                && d.get(l) == Some(&1)
            {
                out.insert(*l, xs.len());
            }
            for x in s.blocks() {
                find(x, d, out);
            }
        }
    }
    let d = ir::def_counts(b);
    let mut tuples: BTreeMap<LocalId, usize> = BTreeMap::new();
    find(b, &d, &mut tuples);
    tuples.retain(|l, _| is_temp(locals, *l));
    let mut bad = BTreeSet::new();
    for s in b.iter() {
        s.visit_exprs(&mut |e| whole_tuple_uses(e, &tuples, &mut bad));
    }
    tuples.retain(|l, _| !bad.contains(l));
    if tuples.is_empty() {
        return;
    }
    let mut parts: BTreeMap<LocalId, Vec<LocalId>> = BTreeMap::new();
    for (l, n) in &tuples {
        let field_tys = match &locals[*l].ty {
            B::Tuple(ts) => ts.clone(),
            _ => vec![B::Unknown; *n],
        };
        let v = field_tys
            .into_iter()
            .map(|ty| {
                locals.push(Local::new(None, ty, Origin::Temp));
                locals.len() - 1
            })
            .collect();
        parts.insert(*l, v);
    }
    ir::rewrite_block(b, &mut |x| {
        if let Expr::Field(bx, f) = x
            && let Expr::Local(l) = **bx
            && let Some(p) = parts.get(&l)
            && let Ok(i) = f.parse::<usize>()
        {
            *x = Expr::Local(p[i]);
        }
    });
    ir::for_each_block(b, &mut |b| {
        let mut out = vec![];
        for s in std::mem::take(b) {
            match s {
                Stmt::Set(l, Expr::Tuple(xs)) if parts.contains_key(&l) => {
                    out.extend(
                        xs.into_iter()
                            .zip(&parts[&l])
                            .map(|(x, p)| Stmt::Set(*p, x)),
                    );
                }
                s => out.push(s),
            }
        }
        *b = out;
    });
}

/// Records tuple locals used other than through a field.
fn whole_tuple_uses(e: &Expr, t: &BTreeMap<LocalId, usize>, bad: &mut BTreeSet<LocalId>) {
    match e {
        Expr::Field(bx, _) if matches!(**bx, Expr::Local(l) if t.contains_key(&l)) => {}
        Expr::Local(l) if t.contains_key(l) => {
            bad.insert(*l);
        }
        _ => {
            let mut e = e.clone();
            e.children_mut(&mut |c| whole_tuple_uses(c, t, bad));
        }
    }
}

/// `result = e; return result;` becomes `return e;`, and a `return result`
/// after an `if` or `match` moves into its branches, so a branch that sets
/// the result returns where it does so. So does a loop that always sets the
/// result before it ends.
pub(crate) fn fold_returns(b: &mut Block) {
    ir::for_each_block(b, &mut |b| {
        for i in 1..b.len() {
            if let Stmt::Return(Some(result)) = &b[i]
                && is_result(result)
                && let result = result.clone()
                && let Stmt::Loop(body) = &mut b[i - 1]
                && sets_result_at_exits(body, 0)
            {
                return_at_exits(body, 0, &result);
                b.truncate(i);
                break;
            }
        }
    });
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i + 1 < b.len() {
            if let Stmt::Return(Some(result)) = &b[i + 1]
                && is_result(result)
                && matches!(b[i], Stmt::Set(0, _) | Stmt::If(..) | Stmt::Match(..))
            {
                let result = result.clone();
                b.remove(i + 1);
                let mut tail = b.split_off(i);
                return_result(&mut tail, &result);
                b.extend(tail);
            }
            i += 1;
        }
    });
}

/// Whether the loop `depth` levels out from `b` is only left right after the
/// result is set.
fn sets_result_at_exits(b: &Block, depth: usize) -> bool {
    b.iter().enumerate().all(|(i, s)| match s {
        Stmt::Break(n) if *n == depth => i > 0 && matches!(b[i - 1], Stmt::Set(0, _)),
        Stmt::Loop(b) | Stmt::While(_, b) | Stmt::For(_, _, b) => {
            sets_result_at_exits(b, depth + 1)
        }
        s => s
            .blocks()
            .into_iter()
            .all(|b| sets_result_at_exits(b, depth)),
    })
}

fn return_at_exits(b: &mut Block, depth: usize, result: &Expr) {
    for s in b {
        match s {
            Stmt::Break(n) if *n == depth => *s = Stmt::Return(Some(result.clone())),
            Stmt::Loop(b) | Stmt::While(_, b) | Stmt::For(_, _, b) => {
                return_at_exits(b, depth + 1, result);
            }
            s => {
                for b in s.blocks_mut() {
                    return_at_exits(b, depth, result);
                }
            }
        }
    }
}

/// Whether `e` is the function's result: the result slot, or the tuple of it
/// and the new values of parameters.
fn is_result(e: &Expr) -> bool {
    match e {
        Expr::Local(0) => true,
        Expr::Tuple(xs) => xs.first() == Some(&Expr::Local(0)),
        _ => false,
    }
}

/// Ends `b` with `return result`, folded into its last statement.
fn return_result(b: &mut Block, result: &Expr) {
    match b.last_mut() {
        Some(Stmt::Set(0, e)) => {
            let e = std::mem::replace(e, Expr::null());
            let value = match result {
                Expr::Tuple(xs) => {
                    let news = xs[1..].iter().cloned();
                    Expr::Tuple(std::iter::once(e).chain(news).collect())
                }
                _ => e,
            };
            *b.last_mut().unwrap() = Stmt::Return(Some(value));
        }
        Some(Stmt::If(_, x, y)) => {
            for branch in [x, y] {
                if !ir::diverges(branch) {
                    return_result(branch, result);
                }
            }
        }
        Some(Stmt::Match(_, arms)) if !arms.is_empty() => {
            for a in arms {
                if !ir::diverges(&a.body) {
                    return_result(&mut a.body, result);
                }
            }
        }
        _ => b.push(Stmt::Return(Some(result.clone()))),
    }
}

/// A `break`/`continue` that leaves more than the innermost loop sets an exit
/// code, breaks, and is re-dispatched after the loop.
pub(crate) fn lower_multi_level_exits(locals: &mut Vec<Local>, b: &mut Block) {
    let mut i = 0;
    while i < b.len() {
        for inner in b[i].blocks_mut() {
            lower_multi_level_exits(locals, inner);
        }
        let is_loop = matches!(b[i], Stmt::Loop(_) | Stmt::While(..) | Stmt::For(..));
        if !is_loop {
            i += 1;
            continue;
        }
        let body = b[i].blocks_mut().remove(0);
        let mut exits: Vec<Stmt> = vec![];
        let flag = locals.len();
        collect_exits(body, flag, &mut exits);
        if exits.is_empty() {
            i += 1;
            continue;
        }
        locals.push(Local::new(Some("exit".into()), B::Int, Origin::User));
        b.insert(i, Stmt::Set(flag, Expr::int(0)));
        let dispatch: Vec<Stmt> = exits
            .into_iter()
            .enumerate()
            .map(|(k, exit)| {
                Stmt::If(
                    Expr::bin("==", Expr::Local(flag), Expr::int(k as i128 + 1)),
                    vec![exit],
                    vec![],
                )
            })
            .collect();
        let at = i + 2;
        for (k, s) in dispatch.into_iter().enumerate() {
            b.insert(at + k, s);
        }
        i = at;
    }
}

/// Replaces exits from the loop whose body is `b` that go further out, at loop
/// depth 0, with `exit = k; break;`, collecting the outer exit for each `k`.
fn collect_exits(b: &mut Block, flag: LocalId, exits: &mut Vec<Stmt>) {
    let mut out = vec![];
    for mut s in std::mem::take(b) {
        let outer = match &s {
            Stmt::Break(n) if *n >= 1 => Some(Stmt::Break(n - 1)),
            Stmt::Continue(n) if *n >= 1 => Some(Stmt::Continue(n - 1)),
            _ => None,
        };
        if let Some(outer) = outer {
            let k = match exits.iter().position(|e| *e == outer) {
                Some(k) => k,
                None => {
                    exits.push(outer);
                    exits.len() - 1
                }
            };
            out.push(Stmt::Set(flag, Expr::int(k as i128 + 1)));
            out.push(Stmt::Break(0));
            continue;
        }
        if !matches!(s, Stmt::Loop(_) | Stmt::While(..) | Stmt::For(..)) {
            for inner in s.blocks_mut() {
                collect_exits(inner, flag, exits);
            }
        }
        out.push(s);
    }
    *b = out;
}

/// Turns trailing returns into block values.
pub(crate) fn tailify(b: &mut Block) {
    match b.last_mut() {
        Some(Stmt::Return(Some(e))) => {
            let e = e.clone();
            *b.last_mut().unwrap() = Stmt::Tail(e);
        }
        Some(Stmt::Return(None)) => {
            b.pop();
        }
        Some(Stmt::If(_, x, y)) if ends_in_return(x) && ends_in_return(y) => {
            tailify(x);
            tailify(y);
        }
        Some(Stmt::Match(_, arms)) if arms.iter().all(|a| ends_in_return(&a.body)) => {
            for a in arms {
                tailify(&mut a.body);
            }
        }
        _ => {}
    }
}

fn ends_in_return(b: &[Stmt]) -> bool {
    match b.last() {
        Some(Stmt::Return(_)) => true,
        Some(Stmt::If(_, x, y)) => ends_in_return(x) && ends_in_return(y),
        Some(Stmt::Match(_, arms)) => arms.iter().all(|a| ends_in_return(&a.body)),
        _ => false,
    }
}

/// Gives each assignment its own local, where every use of the old one
/// follows an assignment in the block that holds it. Code the CFG shares is
/// written out once for each way in, and its temporaries come with it.
fn split_by_assignment(locals: &mut Vec<Local>, b: &mut Block, splits: fn(&Local) -> bool) {
    /// Calls `f` with the rest of each outermost block from where it assigns `l`.
    fn regions(b: &mut Block, l: LocalId, f: &mut dyn FnMut(&mut [Stmt])) {
        for i in 0..b.len() {
            if let Stmt::Set(d, e) = &b[i]
                && *d == l
                && !e.mentions(l)
            {
                return f(&mut b[i..]);
            }
            for inner in b[i].blocks_mut() {
                regions(inner, l, f);
            }
        }
    }
    let totals = local_counts(b);
    for (l, defs) in ir::def_counts(b) {
        if defs < 2 || !splits(&locals[l]) {
            continue;
        }
        let (mut uses, mut n) = (0, 0);
        regions(b, l, &mut |r| {
            uses += local_counts(r).get(&l).copied().unwrap_or(0);
            n += 1;
        });
        if n < 2 || Some(&uses) != totals.get(&l) {
            continue;
        }
        regions(b, l, &mut |r| {
            let mut own = locals[l].clone();
            if own.origin == Origin::Return {
                own.origin = Origin::Temp;
            }
            locals.push(own);
            let own = locals.len() - 1;
            remap_locals(r, &|x| if x == l { own } else { x });
        });
    }
}

/// How often each local occurs, as a definition or a use.
fn local_counts(b: &[Stmt]) -> BTreeMap<LocalId, usize> {
    let seen = std::cell::RefCell::new(BTreeMap::new());
    remap_locals(&mut b.to_vec(), &|l| {
        *seen.borrow_mut().entry(l).or_default() += 1;
        l
    });
    seen.into_inner()
}

/// Gives each branch of an `if` or `match` its own copy of a local that only
/// the branches use. Rust lets one uninitialized local serve them all, and it
/// is set in a branch before it is read there; BAML has no value to declare
/// it with before the statement.
fn split_by_branch(locals: &mut Vec<Local>, b: &mut Block) {
    fn walk(locals: &mut Vec<Local>, b: &mut Block, totals: &mut BTreeMap<LocalId, usize>) {
        for s in b {
            if matches!(s, Stmt::If(..) | Stmt::Match(..)) {
                let mut branches = s.blocks_mut();
                let used: Vec<_> = branches.iter().map(|b| local_counts(b)).collect();
                for (l, total) in totals.clone() {
                    let uses: Vec<usize> = used
                        .iter()
                        .map(|u| u.get(&l).copied().unwrap_or(0))
                        .collect();
                    let splits = matches!(locals[l].origin, Origin::User | Origin::Temp)
                        && default_value(&locals[l].ty).is_none()
                        && uses.iter().sum::<usize>() == total
                        && uses.iter().filter(|n| **n > 0).count() > 1;
                    if !splits {
                        continue;
                    }
                    for (branch, uses) in branches.iter_mut().zip(uses) {
                        if uses > 0 {
                            locals.push(locals[l].clone());
                            rename_local(branch, l, locals.len() - 1);
                            totals.insert(locals.len() - 1, uses);
                        }
                    }
                    totals.remove(&l);
                }
            }
            for inner in s.blocks_mut() {
                walk(locals, inner, totals);
            }
        }
    }
    let mut totals = local_counts(b);
    totals.retain(|l, _| default_value(&locals[*l].ty).is_none());
    if !totals.is_empty() {
        walk(locals, b, &mut totals);
    }
}

/// Declares every local at its first assignment in the narrowest block that
/// holds all of its uses.
pub(crate) fn declare_locals(locals: &[Local], b: &mut Block) {
    fn walk(
        b: &mut Block,
        path: &mut Vec<usize>,
        counter: &mut usize,
        lca: &mut BTreeMap<LocalId, Vec<usize>>,
    ) {
        *counter += 1;
        path.push(*counter);
        for s in b {
            let mut direct = BTreeSet::new();
            let mut leaf = |e: &Expr| match e {
                Expr::Local(l) => {
                    direct.insert(*l);
                }
                // What a lambda captures occurs where the lambda does.
                Expr::Lambda(_, _, body) => {
                    direct.extend(ir::def_counts(body).into_keys());
                    ir::block_visit(body, &mut |e| {
                        if let Expr::Local(l) = e {
                            direct.insert(*l);
                        }
                    });
                }
                _ => {}
            };
            s.header_exprs_mut(&mut |e| ir::own_blocks(e, &mut leaf, &mut |_| {}));
            match s {
                Stmt::Set(l, _) => {
                    direct.insert(*l);
                }
                Stmt::While(c, _) => c.visit(&mut |x| {
                    if let Expr::Local(l) = x {
                        direct.insert(*l);
                    }
                }),
                _ => {}
            }
            for l in direct {
                let e = lca.entry(l).or_insert_with(|| path.clone());
                let n = e
                    .iter()
                    .zip(path.iter())
                    .take_while(|(a, b)| a == b)
                    .count();
                e.truncate(n);
            }
            let mut inner = |b: &mut Block| walk(b, path, counter, lca);
            s.header_exprs_mut(&mut |e| ir::own_blocks(e, &mut |_| {}, &mut inner));
            s.blocks_mut().into_iter().for_each(inner);
        }
        path.pop();
    }
    /// Whether the type BAML infers for a tuple of type `t` could name an
    /// enum's variants rather than the enum.
    fn may_hold_variants(t: &B) -> bool {
        let t = if let B::Optional(t) = t { t } else { t };
        matches!(t, B::Tuple(ts)
            if ts.iter().any(|t| matches!(t, B::Named(_)) || is_sum(t)))
    }
    fn apply(
        locals: &[Local],
        b: &mut Block,
        counter: &mut usize,
        by_block: &BTreeMap<usize, Vec<LocalId>>,
        matched: &BTreeSet<LocalId>,
    ) {
        *counter += 1;
        let me = *counter;
        for s in b.iter_mut() {
            let mut inner = |b: &mut Block| apply(locals, b, counter, by_block, matched);
            s.header_exprs_mut(&mut |e| ir::own_blocks(e, &mut |_| {}, &mut inner));
            s.blocks_mut().into_iter().for_each(inner);
        }
        let Some(ls) = by_block.get(&me) else { return };
        let mut ls = ls.clone();
        ls.sort_unstable();
        for l in ls {
            let Some(i) = b.iter().position(|s| occurs(s, l)) else {
                continue;
            };
            match &b[i] {
                Stmt::Set(dest, value) if *dest == l => {
                    let value = value.clone();
                    // A later assignment may widen past what the first value
                    // implies (`null` into an `int?` that starts as `1`).
                    let reassigned = || b[i + 1..].iter().any(|s| sets(s, l));
                    let widens = match &locals[l].ty {
                        // An enum's name: the value is of a variant's class.
                        t @ (B::Named(_) | B::Apply(..)) => {
                            matches!(&value, Expr::Construct(c, _) if c != t) || reassigned()
                        }
                        t => {
                            is_sum(t)
                                && (matches!(value, Expr::Construct(..) | Expr::Lit(_))
                                    || reassigned())
                        }
                    } || (matches!(value, Expr::Tuple(_))
                        && may_hold_variants(&locals[l].ty))
                        || infers_narrower(&locals[l].ty, &value)
                        // BAML knows more about a place than Rust does, and
                        // rejects the arms that rules out.
                        || (matched.contains(&l)
                            && matches!(value, Expr::Local(_) | Expr::Field(..)));
                    let ty = (widens || needs_annotation(&value)).then(|| locals[l].ty.clone());
                    // BAML rejects the arms for what the literal is not.
                    let value = match (&value, &locals[l].ty) {
                        (Expr::Construct(..), t @ B::Union(_)) if matched.contains(&l) => {
                            typed(t.clone(), value)
                        }
                        _ => value,
                    };
                    b[i] = Stmt::Let(l, ty, value);
                }
                Stmt::If(cond, then, els)
                    if assigns_last(l, then) && assigns_last(l, els) && !cond.mentions(l) =>
                {
                    let (cond, mut then, mut els) = (cond.clone(), then.clone(), els.clone());
                    set_to_tail(&mut then);
                    set_to_tail(&mut els);
                    let untyped =
                        |b: &Block| matches!(b.last(), Some(Stmt::Tail(e)) if needs_annotation(e));
                    let widens = is_sum(&locals[l].ty) || may_hold_variants(&locals[l].ty);
                    let ty =
                        (widens || untyped(&then) || untyped(&els)).then(|| locals[l].ty.clone());
                    b[i] = Stmt::Let(l, ty, Expr::If(Box::new(cond), then, els));
                }
                Stmt::Match(scrutinee, arms)
                    if arms.iter().all(|a| assigns_last(l, &a.body)) && !scrutinee.mentions(l) =>
                {
                    let (c, mut arms) = (scrutinee.clone(), arms.clone());
                    for a in &mut arms {
                        set_to_tail(&mut a.body);
                    }
                    b[i] = Stmt::Let(
                        l,
                        Some(locals[l].ty.clone()),
                        Expr::Match(Box::new(c), arms),
                    );
                }
                assign
                    if default_value(&locals[l].ty).is_none()
                        && sets_or_leaves(l, std::slice::from_ref(assign)) =>
                {
                    let mut value = vec![assign.clone()];
                    set_to_tail(&mut value);
                    let Some(Stmt::Tail(value)) = value.pop() else {
                        unreachable!("set_to_tail leaves a tail")
                    };
                    b[i] = Stmt::Let(l, Some(locals[l].ty.clone()), value);
                }
                _ => {
                    let ty = locals[l].ty.clone();
                    let declared = if let Some(init) = default_value(&ty) {
                        Stmt::Let(l, Some(ty), init)
                    } else if written_into(b, l) {
                        let what = format!("default value of {ty:?}");
                        Stmt::Let(l, Some(ty.clone()), Expr::Hole(what, Some(ty), None))
                    } else {
                        // `null` until the first assignment, which every read
                        // comes after.
                        ir::rewrite_block(&mut b[i..], &mut |e| {
                            if *e == Expr::Local(l) {
                                let unset = vec![Expr::str("read before it was set")];
                                let unset = Expr::call("baml.sys.panic", unset);
                                *e = Expr::bin("??", Expr::Local(l), unset);
                            }
                        });
                        Stmt::Let(l, Some(B::Optional(Box::new(ty))), Expr::null())
                    };
                    b.insert(i, declared);
                }
            }
        }
    }
    // For each local, the common prefix of the block paths it occurs in.
    let mut lca: BTreeMap<LocalId, Vec<usize>> = BTreeMap::new();
    walk(b, &mut vec![], &mut 0, &mut lca);
    let mut by_block: BTreeMap<usize, Vec<LocalId>> = BTreeMap::new();
    for (l, p) in &lca {
        if matches!(
            locals[*l].origin,
            Origin::Return | Origin::User | Origin::Temp
        ) && let Some(last) = p.last()
        {
            by_block.entry(*last).or_default().push(*l);
        }
    }
    let mut matched = BTreeSet::new();
    ir::for_each_block(b, &mut |b| {
        for s in b.iter() {
            if let Stmt::Match(Expr::Local(l), _) = s {
                matched.insert(*l);
            }
        }
    });
    ir::block_visit(b, &mut |e| {
        let of = match e {
            Expr::Match(of, _) => Some(&**of),
            Expr::Op(Op::Try, of) => of.first(),
            _ => None,
        };
        if let Some(Expr::Local(l)) = of {
            matched.insert(*l);
        }
    });
    apply(locals, b, &mut 0, &by_block, &matched);
}

/// Whether `b` assigns a part of the value `l` holds.
fn written_into(b: &Block, l: LocalId) -> bool {
    let mut found = false;
    ir::for_each_block(&mut b.clone(), &mut |b| {
        found |= b.iter().any(|s| {
            matches!(s, Stmt::Assign(to, _) if *to != Expr::Local(l) && base_local(to) == Some(l))
        });
    });
    found
}

fn occurs(s: &Stmt, l: LocalId) -> bool {
    let mut found = false;
    s.visit_exprs(&mut |e| found |= e.mentions(l));
    found || ir::def_counts(&vec![s.clone()]).contains_key(&l)
}

/// Whether `s` assigns the whole of `l` anywhere inside it.
pub(crate) fn sets(s: &Stmt, l: LocalId) -> bool {
    matches!(s, Stmt::Set(d, _) | Stmt::Assign(Expr::Local(d), _) if *d == l)
        || s.blocks().into_iter().any(|b| b.iter().any(|s| sets(s, l)))
}

/// A type a single value can be narrower than, so a `let` of it may need
/// its declared type for later uses to see every case.
fn is_sum(t: &B) -> bool {
    matches!(t, B::Optional(_) | B::Union(_))
}

/// Whether the literal `e` of type `t` can give a type with narrower type
/// arguments, as `[Size_Small {}]` does where `t` is `Size[]`.
fn infers_narrower(t: &B, e: &Expr) -> bool {
    let is_scalar = |t: &B| matches!(t, B::Int | B::BigInt | B::Float | B::Bool | B::String);
    match (t, e) {
        (B::Optional(t), e) => infers_narrower(t, e),
        (B::Array(t), Expr::Array(_)) => !is_scalar(t),
        (B::Apply(_, ts), Expr::Construct(..)) => !ts.iter().all(is_scalar),
        (B::Tuple(ts), Expr::Tuple(es)) => ts.iter().zip(es).any(|(t, e)| infers_narrower(t, e)),
        _ => false,
    }
}

/// A `let` whose initializer does not pin its type. BAML leaves that of a
/// generic call open while the type of the argument, made by another, is.
fn needs_annotation(e: &Expr) -> bool {
    match e {
        Expr::Array(xs) => xs.is_empty(),
        Expr::Call(f, args) => {
            *f == ["baml", "deep_copy"] && matches!(args.as_slice(), [Expr::Local(_)])
        }
        e => *e == Expr::null(),
    }
}

pub(crate) fn default_value(t: &B) -> Option<Expr> {
    Some(match t {
        B::Int => Expr::int(0),
        B::BigInt => Expr::Lit(Lit::BigInt(0i128.into())),
        B::Float => Expr::Lit(Lit::Float("0.0".into())),
        B::Bool => Expr::Lit(Lit::Bool(false)),
        B::String => Expr::str(""),
        B::Array(_) => Expr::Array(vec![]),
        B::Optional(_) | B::Null => Expr::null(),
        B::Tuple(ts) => Expr::Tuple(ts.iter().map(default_value).collect::<Option<_>>()?),
        t => {
            let (ok, err) = crate::results::result_parts(t)?;
            let of = |class: &str, t: B, field: &str, value| {
                Expr::Construct(B::Apply(class.into(), vec![t]), vec![(field.into(), value)])
            };
            match default_value(&ok) {
                Some(value) => of("Ok", ok, "value", value),
                None => of("Err", err.clone(), "error", default_value(&err)?),
            }
        }
    })
}

/// True when `b` ends by assigning `l` on every path and mentions it nowhere else.
fn assigns_last(l: LocalId, b: &[Stmt]) -> bool {
    let Some((last, rest)) = b.split_last() else {
        return false;
    };
    if rest.iter().any(|s| occurs(s, l)) {
        return false;
    }
    match last {
        Stmt::Set(dest, value) => *dest == l && !value.mentions(l),
        Stmt::If(cond, then, els) => {
            !cond.mentions(l) && assigns_last(l, then) && assigns_last(l, els)
        }
        Stmt::Match(c, arms) => !c.mentions(l) && arms.iter().all(|a| assigns_last(l, &a.body)),
        _ => false,
    }
}

/// Whether `b` either sets `l` last, as [`assigns_last`] has it, or leaves
/// the statement `l` is declared in without reaching its end.
fn sets_or_leaves(l: LocalId, b: &[Stmt]) -> bool {
    if assigns_last(l, b) {
        return true;
    }
    let Some((last, rest)) = b.split_last() else {
        return false;
    };
    let leaves = |b: &[Stmt]| ir::diverges(b) && !b.iter().any(|s| occurs(s, l));
    let branch = |b: &[Stmt]| leaves(b) || sets_or_leaves(l, b);
    !rest.iter().any(|s| occurs(s, l))
        && match last {
            Stmt::If(cond, then, els) => !cond.mentions(l) && branch(then) && branch(els),
            Stmt::Match(c, arms) => !c.mentions(l) && arms.iter().all(|a| branch(&a.body)),
            _ => false,
        }
}

fn set_to_tail(b: &mut Block) {
    if ir::diverges(b) {
        return;
    }
    match b.pop() {
        Some(Stmt::Set(_, e)) => b.push(Stmt::Tail(e)),
        Some(Stmt::If(c, mut x, mut y)) => {
            set_to_tail(&mut x);
            set_to_tail(&mut y);
            b.push(Stmt::Tail(Expr::If(Box::new(c), x, y)));
        }
        Some(Stmt::Match(c, mut arms)) => {
            for a in &mut arms {
                set_to_tail(&mut a.body);
            }
            b.push(Stmt::Tail(Expr::Match(Box::new(c), arms)));
        }
        other => unreachable!("assigns_last admitted {other:?}"),
    }
}

/// Drops empty `else` blocks; `if (c) {} else { b }` becomes `if (!c) { b }`.
pub(crate) fn tidy_ifs(b: &mut Block) {
    ir::for_each_block(b, &mut |b| {
        for s in b.iter_mut() {
            if let Stmt::If(c, a, e) = s
                && a.is_empty()
                && !e.is_empty()
            {
                *s = Stmt::If(negate(c), std::mem::take(e), vec![]);
            }
        }
    });
}

/// `let t = e; <next statement, the only use of t>` substitutes `e` for a temporary.
pub(crate) fn inline_lets(locals: &[Local], b: &mut Block) {
    let uses = ir::use_counts(b);
    let defs = ir::def_counts(b);
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i + 1 < b.len() {
            if let Stmt::Let(l, _, e) = &b[i]
                && uses.get(l) == Some(&1)
                && defs.get(l) == Some(&1)
                && is_temp(locals, *l)
            {
                let (temp, value) = (*l, e.clone());
                // Everything between must be a `let` that commutes with `value`.
                let mut j = i + 1;
                let mut ok = true;
                while j < b.len() {
                    let mut used = false;
                    b[j].header_exprs(&mut |x| used |= x.mentions(temp));
                    if used {
                        break;
                    }
                    match &b[j] {
                        Stmt::Let(_, _, other)
                            if is_movable(&value)
                                && !may_change(locals, &b[j])
                                    .iter()
                                    .any(|l| value.mentions(*l))
                                || is_movable(other)
                                || (is_pure(&value) && is_pure(other)) => {}
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                    j += 1;
                }
                if ok && j < b.len() {
                    let mut found = false;
                    b[j].header_exprs_mut(&mut |x| {
                        x.rewrite(&mut |y| {
                            if *y == Expr::Local(temp) {
                                *y = value.clone();
                                found = true;
                            }
                        });
                    });
                    if found {
                        b.remove(i);
                        continue;
                    }
                }
            }
            i += 1;
        }
    });
}

/// `let b = e; let a = b;` with `b` otherwise unused becomes `let a = e;`.
/// The class a type names, without its namespace or arguments.
fn class_head(t: &B) -> Option<&str> {
    match t {
        B::Named(n) | B::Apply(n, _) => n.rsplit('.').next(),
        _ => None,
    }
}

/// The arm a `match` on the class literal of `class` runs, when every arm
/// before it is a type test that can't match.
fn known_arm(class: &str, arms: &[Arm]) -> Option<usize> {
    for (i, a) in arms.iter().enumerate() {
        if a.guard.is_some() {
            return None;
        }
        match &a.pat {
            Pattern::Wild | Pattern::Bind(_, None) => return Some(i),
            Pattern::Bind(_, Some(t)) | Pattern::Type(t) => match class_head(t) {
                Some(h) if h == class => return Some(i),
                Some(_) => {}
                None => return None,
            },
            _ => return None,
        }
    }
    None
}

/// The arm's body run with its binder set to `value`.
fn bound_body(arm: &Arm, value: Expr) -> Block {
    let mut body = Vec::with_capacity(arm.body.len() + 1);
    match &arm.pat {
        Pattern::Bind(v, _) => body.push(Stmt::Let(*v, None, value)),
        _ if matches!(value, Expr::Local(_)) => {}
        _ => body.push(Stmt::Expr(value)),
    }
    body.extend(arm.body.iter().cloned());
    body
}

/// The arm `match (e) { .. }` runs, when `e` is a class literal, or a constant
/// tested for `null`.
fn matching_arm(e: &Expr, arms: &[Arm]) -> Option<usize> {
    match e {
        Expr::Construct(t, _) => known_arm(class_head(t)?, arms),
        Expr::Lit(lit) => {
            let (null, other) = option_arms(arms)?;
            Some(if *lit == Lit::Null { null } else { other })
        }
        _ => None,
    }
}

/// A `match` on a value known here, as the `?` on an `Ok` or an unset
/// `option_env!` leaves, runs the one arm that matches; BAML rejects the
/// others as unreachable.
fn resolve_known_matches(b: &mut Block) {
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Match(scrutinee, arms) = e
            && let Some(i) = matching_arm(scrutinee, arms)
        {
            *e = Expr::Block(bound_body(&arms[i], (**scrutinee).clone()));
        }
    });
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Stmt::Match(scrutinee, arms) = &b[i]
                && let Some(k) = matching_arm(scrutinee, arms)
            {
                let Stmt::Match(scrutinee, arms) = b.remove(i) else {
                    unreachable!()
                };
                let body = bound_body(&arms[k], scrutinee);
                let n = body.len();
                b.splice(i..i, body);
                i += n;
                continue;
            }
            i += 1;
        }
    });
}

/// Whether `e` is a range, or `null` for `RangeFull`.
fn is_range(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Op(Op::Range(_) | Op::RangeFrom, _) | Expr::Lit(Lit::Null)
    )
}

/// The locals `s` writes, in nested blocks and expressions too.
fn writes(s: &Stmt) -> BTreeSet<LocalId> {
    let mut out = BTreeSet::new();
    s.visit_defs(&mut |l| {
        out.insert(l);
    });
    if let Stmt::Assign(place, _) = s {
        let mut place = place;
        while let Expr::Field(base, _) | Expr::Index(base, _) = place {
            place = base;
        }
        if let Expr::Local(l) = place {
            out.insert(*l);
        }
    }
    for st in s.blocks().into_iter().flatten() {
        out.extend(writes(st));
    }
    s.visit_exprs(&mut |e| {
        e.visit(&mut |x| {
            if let Expr::Block(b) | Expr::Lambda(_, _, b) = x {
                for st in b {
                    out.extend(writes(st));
                }
            }
        });
    });
    out
}

/// A range held in a local reaches the indexing that uses it, so that
/// the indexing can become a `slice`, and so do its bounds where they are
/// read; the local is then dropped.
fn forward_ranges(locals: &[Local], b: &mut Block) {
    /// Drops the ranges that `s` writes, or writes a bound of.
    fn forget(known: &mut BTreeMap<LocalId, Expr>, s: &Stmt) {
        let w = writes(s);
        known.retain(|l, e| {
            let mut stale = w.contains(l);
            e.visit(&mut |x| {
                if let Expr::Local(o) = x {
                    stale |= w.contains(o);
                }
            });
            !stale
        });
    }
    fn walk(b: &mut Block, known: &mut BTreeMap<LocalId, Expr>) {
        for s in b.iter_mut() {
            if matches!(s, Stmt::Assign(..)) {
                forget(known, s);
            }
            s.header_exprs_mut(&mut |e| {
                e.rewrite(&mut |x| {
                    if let Expr::Op(Op::IndexOf | Op::StrIndex | Op::SliceMut, r) = x
                        && let Some(Expr::Local(l)) = r.get(1)
                        && let Some(k) = known.get(l)
                    {
                        r[1] = k.clone();
                    }
                    if let Expr::Field(l, bound) = x
                        && let Expr::Local(l) = **l
                        && let Some(range) = known.get(&l)
                    {
                        match range {
                            Expr::Op(Op::Range(_), r) => {
                                *x = r[usize::from(bound == "end")].clone();
                            }
                            Expr::Op(Op::RangeFrom, r) if bound == "start" => *x = r[0].clone(),
                            _ => {}
                        }
                    }
                });
            });
            // What a loop writes is stale from its second turn on.
            if matches!(s, Stmt::Loop(..) | Stmt::While(..) | Stmt::For(..)) {
                forget(known, s);
            }
            for inner in s.blocks_mut() {
                walk(inner, &mut known.clone());
            }
            forget(known, s);
            if let Stmt::Set(l, e) | Stmt::Let(l, _, e) | Stmt::Assign(Expr::Local(l), e) = s
                && is_range(e)
            {
                known.insert(*l, e.clone());
            }
        }
    }
    walk(b, &mut BTreeMap::new());
    let uses = ir::use_counts(b);
    ir::for_each_block(b, &mut |b| {
        b.retain(|s| match s {
            Stmt::Set(l, e) | Stmt::Let(l, _, e) => {
                !(is_range(e) && locals[*l].is_temp() && !uses.contains_key(l))
            }
            Stmt::Assign(Expr::Local(l), e) => {
                !(is_range(e) && locals[*l].is_temp() && uses.get(l) == Some(&1))
            }
            _ => true,
        });
    });
}

pub(crate) fn collapse_moves(locals: &[Local], b: &mut Block) {
    let u = ir::use_counts(b);
    let d = ir::def_counts(b);
    ir::for_each_block(b, &mut |b| {
        let mut i = 1;
        while i < b.len() {
            if let Stmt::Let(a, aty, Expr::Local(src)) = &b[i]
                && let Stmt::Let(prev, pty, e) = &b[i - 1]
                && prev == src
                && u.get(src) == Some(&1)
                && d.get(src) == Some(&1)
                && matches!(
                    locals[*src].origin,
                    Origin::User | Origin::Temp | Origin::Binder
                )
            {
                b[i - 1] = Stmt::Let(*a, aty.clone().or(pty.clone()), e.clone());
                b.remove(i);
                continue;
            }
            i += 1;
        }
    });
}

/// `let t = e; let a = t.0; let b = t.1;` becomes `let (a, b) = e;`.
pub(crate) fn destructure_tuples(locals: &[Local], b: &mut Block) {
    let uses = ir::use_counts(b);
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Stmt::Let(t, _, e) = &b[i]
                && locals[*t].name.is_none()
                && let Some(n) = uses.get(t).copied()
                && n >= 2
            {
                let (tuple, value) = (*t, e.clone());
                let names: Vec<LocalId> = (0..n)
                    .map_while(|k| match b.get(i + 1 + k) {
                        Some(Stmt::Let(a, None, Expr::Field(base, field)))
                            if **base == Expr::Local(tuple) && *field == k.to_string() =>
                        {
                            Some(*a)
                        }
                        _ => None,
                    })
                    .collect();
                if names.len() == n {
                    b.drain(i + 1..i + 1 + n);
                    if matches!(value, Expr::If(..) | Expr::Match(..) | Expr::Block(_)) {
                        // BAML takes the arms' own tuple types, and calls a
                        // tuple pattern on a union of them refutable.
                        b[i] = Stmt::Let(tuple, Some(locals[tuple].ty.clone()), value);
                        i += 1;
                        b.insert(i, Stmt::LetTuple(names, Expr::Local(tuple)));
                    } else {
                        b[i] = Stmt::LetTuple(names, value);
                    }
                }
            }
            i += 1;
        }
    });
}

/// `b` with the locals it sets itself numbered in the order it names them.
fn numbered(b: &Block) -> Block {
    let mut b = b.clone();
    while let [Stmt::Tail(Expr::Block(inner))] = b.as_mut_slice() {
        b = std::mem::take(inner);
    }
    while let [.., Stmt::Let(t, _, e), Stmt::Tail(Expr::Local(l))] = b.as_slice()
        && t == l
    {
        let tail = Stmt::Tail(e.clone());
        b.truncate(b.len() - 2);
        b.push(tail);
    }
    let mut own: BTreeSet<LocalId> = ir::def_counts(&b).into_keys().collect();
    ir::block_visit(&b, &mut |e| {
        if let Expr::Lambda(params, ..) = e {
            own.extend(params);
        }
    });
    let order = std::cell::RefCell::new(vec![]);
    remap_locals(&mut b, &|l| {
        if !own.contains(&l) {
            return l;
        }
        let mut order = order.borrow_mut();
        let at = order.iter().position(|x| *x == l).unwrap_or_else(|| {
            order.push(l);
            order.len() - 1
        });
        LocalId::MAX - at
    });
    b
}

/// A `match` on a `Cow` whose arms do the same thing is that thing.
fn join_cow_arms(b: &mut Block) {
    let same = |cond: &Expr, x: &Block, y: &Block| {
        matches!(cond, Expr::Op(Op::IsOwned, _)).then(|| numbered(x) == numbered(y))
    };
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Stmt::If(cond, owned, borrowed) = &b[i]
                && same(cond, owned, borrowed) == Some(true)
            {
                let arm = borrowed.clone();
                b.splice(i..=i, arm);
                continue;
            }
            i += 1;
        }
    });
    ir::rewrite_block(b, &mut |e| {
        if let Expr::If(cond, owned, borrowed) = e
            && same(cond, owned, borrowed) == Some(true)
        {
            *e = match borrowed.as_slice() {
                [Stmt::Tail(value)] => value.clone(),
                _ => Expr::Block(std::mem::take(borrowed)),
            };
        }
    });
    // On its own: a rewrite sees a condition before its `if`.
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Op(Op::IsOwned, operands) = e {
            *e = operands.pop().expect("the hole that stands for it");
        }
    });
}

/// `if (!false) { .. }`, as a decided `match` in a condition leaves, is the
/// branch it runs.
fn fold_conditions(b: &mut Block) {
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Not(x) = e
            && let Expr::Lit(Lit::Bool(v)) = **x
        {
            *e = Expr::Lit(Lit::Bool(!v));
        }
        if let Expr::Block(b) = e
            && let [Stmt::Tail(x @ Expr::Lit(_))] = b.as_slice()
        {
            *e = x.clone();
        }
    });
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Stmt::If(Expr::Lit(Lit::Bool(v)), then, els) = &mut b[i] {
                let taken = std::mem::take(if *v { then } else { els });
                // Names the branch declares would clash with later ones.
                if !taken
                    .iter()
                    .any(|s| matches!(s, Stmt::Let(..) | Stmt::LetTuple(..)))
                {
                    b.splice(i..=i, taken);
                    continue;
                }
                b[i] = Stmt::If(Expr::Lit(Lit::Bool(true)), taken, vec![]);
            }
            i += 1;
        }
    });
}

fn drop_noops(b: &mut Block) {
    ir::for_each_block(b, &mut |b| {
        b.retain(|s| !matches!(s, Stmt::Expr(Expr::Lit(_) | Expr::Local(_) | Expr::Path(_))));
    });
}

/// Drops what is left of drop glue that only frees memory: tests with nothing
/// to run, the flags they read, and a choice between equal values.
fn drop_idle(locals: &[Local], b: &mut Block) {
    let same_arms = |of: &Expr, arms: &[Arm]| {
        matches!(of, Expr::Local(_))
            && arms.windows(2).all(|w| w[0].body == w[1].body)
            && arms.iter().all(|a| {
                let mut bound = false;
                a.pat
                    .visit_binds(&mut |l| bound |= a.body.iter().any(|s| occurs(s, l)));
                a.guard.is_none() && !bound
            })
    };
    loop {
        let uses = ir::use_counts(b);
        let mut changed = false;
        ir::for_each_block(b, &mut |b| {
            let before = b.len();
            b.retain(|s| match s {
                Stmt::If(c, then, els) => !(then.is_empty() && els.is_empty() && is_pure(c)),
                Stmt::Match(of, arms) => {
                    let idle = |a: &Arm| a.guard.is_none() && a.body.is_empty();
                    !(matches!(of, Expr::Local(_)) && arms.iter().all(idle))
                }
                Stmt::Set(l, e) | Stmt::Let(l, _, e) => {
                    locals[*l].origin != Origin::Temp
                        || uses.contains_key(l)
                        || !matches!(e, Expr::Lit(_) | Expr::Local(_))
                }
                _ => true,
            });
            changed |= b.len() != before;
        });
        ir::rewrite_block(b, &mut |e| {
            if let Expr::Match(of, arms) = e
                && same_arms(of, arms)
                && let Some([Stmt::Tail(value)]) = arms.first().map(|a| a.body.as_slice())
            {
                *e = value.clone();
                changed = true;
            }
        });
        if !changed {
            return;
        }
    }
}

/// A trailing `if` or `match` statement whose branches end in values is the
/// block's value: `match (x) { .. => v }` rather than `match (x) { .. };`.
/// Where a branch falls off its end, the block has no value.
fn promote_tails(b: &mut Block) {
    fn falls_off(b: &Block) -> bool {
        match b.last() {
            Some(Stmt::Tail(_)) => false,
            Some(Stmt::If(_, x, y)) => falls_off(x) || falls_off(y),
            Some(Stmt::Match(_, arms)) => arms.iter().any(|a| falls_off(&a.body)),
            // A hole with no type stands for any value.
            Some(Stmt::Expr(Expr::Hole(_, None, _))) => false,
            _ => !ir::diverges(b),
        }
    }
    fn ends_in_value(s: Option<&Stmt>) -> bool {
        match s {
            Some(Stmt::Tail(_)) => true,
            Some(Stmt::If(_, x, y)) => ends_in_value(x.last()) || ends_in_value(y.last()),
            Some(Stmt::Match(_, arms)) => arms.iter().any(|a| ends_in_value(a.body.last())),
            _ => false,
        }
    }
    for inner in b.last_mut().map(Stmt::blocks_mut).unwrap_or_default() {
        promote_tails(inner);
    }
    let last = b.last();
    if !matches!(last, Some(Stmt::If(..) | Stmt::Match(..))) || !ends_in_value(last) || falls_off(b)
    {
        return;
    }
    let tail = match b.pop() {
        Some(Stmt::If(c, x, y)) => Expr::If(Box::new(c), x, y),
        Some(Stmt::Match(c, arms)) => Expr::Match(Box::new(c), arms),
        _ => unreachable!(),
    };
    b.push(Stmt::Tail(tail));
}

/// Whether `f` ends the name of `rstd.next_back`, with or without type
/// arguments.
fn is_next_back(f: &str) -> bool {
    f.split('<').next() == Some(crate::std_table::NEXT_BACK)
}

fn is_next_front(e: &Expr) -> bool {
    matches!(e, Expr::Invoke(f, _) if matches!(&**f, Expr::TypeArgs(f, _)
        if matches!(&**f, Expr::Path(p) if p.last().is_some_and(|f| f == crate::std_table::NEXT_FRONT))))
}

/// A list iterator advanced by hand (`it.next()` outside a `for`) is
/// consumed with `shift`, so a local holding one copies the list it starts
/// from: Rust's iterator borrows the slice, it does not drain it. A `&mut`
/// to an iterator is no iterator of its own.
fn own_hand_advanced(locals: &[Local], b: &mut Block) {
    let mut lists = BTreeSet::new();
    ir::block_exprs_mut(b, &mut |e| {
        e.visit(&mut |e| {
            let advanced = match e {
                Expr::Op(Op::Next, r) => match r.as_slice() {
                    [Expr::Local(it), Expr::Method(_, m, _)] if m == "shift" => Some(*it),
                    [Expr::Local(it), by_hand] if is_next_front(by_hand) => Some(*it),
                    _ => None,
                },
                Expr::Call(f, args) if f.last().is_some_and(|f| is_next_back(f)) => {
                    match args.as_slice() {
                        [Expr::Local(it)] => Some(*it),
                        _ => None,
                    }
                }
                _ => None,
            };
            lists.extend(advanced.filter(|it| !locals[*it].lent));
        });
    });
    if lists.is_empty() {
        return;
    }
    let borrowed = |e: &Expr| {
        let e = match e {
            Expr::Op(Op::IntoIter, r) if r.len() == 1 => &r[0],
            e => e,
        };
        // A function of the crate's may give a list its argument holds.
        let local =
            |f: &[String]| !matches!(f, [root, rstd, ..] if root == "root" && rstd == "rstd");
        matches!(
            e,
            Expr::Local(_) | Expr::Field(..) | Expr::Index(..) | Expr::Invoke(..)
        ) || matches!(e, Expr::Call(f, _) if local(f) && f[0] != "baml")
    };
    ir::for_each_block(b, &mut |b| {
        for s in b.iter_mut() {
            if let Stmt::Set(l, e) | Stmt::Let(l, _, e) = s
                && lists.contains(l)
                && borrowed(e)
            {
                *e = e.clone().method("concat", vec![Expr::Array(vec![])]);
            }
        }
    });
}

/// Puts a list adapter held in a local into the `Op::Pulled` that is its only
/// use, so that its closures run for no element past the last one asked for.
fn inline_pulled(locals: &[Local], b: &mut Block) {
    let uses = ir::use_counts(b);
    let defs = ir::def_counts(b);
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Stmt::Let(l, _, e) | Stmt::Set(l, e) = &b[i]
                && uses.get(l) == Some(&1)
                && defs.get(l) == Some(&1)
                && matches!(e, Expr::Method(_, f, _)
                    if matches!(f.as_str(), "map" | "filter" | "filter_map"))
            {
                let (l, e) = (*l, e.clone());
                let mut reads = BTreeSet::new();
                e.visit(&mut |x| {
                    if let Expr::Local(x) = x {
                        reads.insert(*x);
                    }
                });
                if pull_from(locals, &mut b[i + 1..], l, &e, &reads) {
                    b.remove(i);
                    continue;
                }
            }
            i += 1;
        }
    });
}

/// Puts `new` for `l` into the `Op::Pulled` in `b` that reads it, if it runs
/// once and nothing before it changes what `new` reads.
fn pull_from(
    locals: &[Local],
    b: &mut [Stmt],
    l: LocalId,
    new: &Expr,
    reads: &BTreeSet<LocalId>,
) -> bool {
    /// The adapters applied to `e` in turn, down to what they start from.
    fn start(e: &mut Expr) -> &mut Expr {
        match e {
            Expr::Method(list, ..) => start(list),
            e => e,
        }
    }
    fn put(e: &mut Expr, l: LocalId, new: &Expr) -> bool {
        if let Expr::Op(Op::Pulled, of) = e
            && let of = start(&mut of[0])
            && *of == Expr::Local(l)
        {
            *of = new.clone();
            return true;
        }
        match e {
            Expr::Lambda(..) | Expr::Block(_) => false,
            Expr::If(of, ..) | Expr::Match(of, _) | Expr::Catch(of, ..) => put(of, l, new),
            e => {
                let mut found = false;
                e.children_mut(&mut |e| found = found || put(e, l, new));
                found
            }
        }
    }
    for s in b {
        let mut found = false;
        s.header_exprs_mut(&mut |e| found = found || put(e, l, new));
        if !found && matches!(s, Stmt::If(..) | Stmt::Match(..)) {
            found = s
                .blocks_mut()
                .into_iter()
                .any(|b| pull_from(locals, b, l, new, reads));
        }
        if found {
            return true;
        }
        let mut changed = may_change(locals, s);
        s.visit_defs(&mut |l| {
            changed.insert(l);
        });
        if !changed.is_disjoint(reads) {
            return false;
        }
    }
    false
}

/// Resolves the markers the lowering left.
pub(crate) fn finalize(b: &mut Block) {
    ir::rewrite_block(b, &mut |e| {
        let new = match e {
            Expr::Op(Op::IntoIter | Op::Try | Op::FromResidual, r) if r.len() == 1 => {
                Some(r[0].clone())
            }
            Expr::Op(Op::IndexOf, r) if r.len() == 2 => Some(index(r[0].clone(), r[1].clone())),
            Expr::Op(Op::SliceMut | Op::StoreItem, r) if r.len() == 3 => r.pop(),
            Expr::Op(Op::AssertFailed, _) => Some(Expr::call(
                "baml.sys.panic",
                vec![Expr::str("assertion failed")],
            )),
            Expr::Op(Op::IterMut, r) if r.len() == 1 => r.pop(),
            Expr::Op(Op::Pulled, r) if let [list, Expr::Lit(Lit::Int(n))] = r.as_slice() => {
                let closures = usize::try_from(*n).unwrap_or_default();
                Some(crate::iter::pull(list.clone(), closures))
            }
            Expr::Op(Op::ResultOnly, r) if r.len() == 2 => {
                let hole = r.pop();
                if crate::writes::drop_news(&mut r[0]) {
                    r.pop()
                } else {
                    hole
                }
            }
            Expr::Op(Op::StrIndex, r) if r.len() == 2 => str_index(&r[0], &r[1]),
            Expr::Op(Op::Drain, r) if r.len() == 2 => Some(drain(r[0].clone(), r[1].clone())),
            Expr::Op(Op::Get, r) if r.len() == 2 => get_range(&r[0], &r[1], "list_get", "length"),
            Expr::Op(Op::StrGet, r) if r.len() == 2 => {
                get_range(&r[0], &r[1], "str_get", "byte_length")
            }
            Expr::Op(Op::Next | Op::IntoIter, r) if r.len() == 2 => Some(r[1].clone()),
            // BAML has no element type to give an empty list here.
            Expr::Binary(op @ ("==" | "!="), x, y) if is_empty_list(x) || is_empty_list(y) => {
                let list = if is_empty_list(x) { y } else { x };
                let len = list.as_ref().clone().method("length", vec![]);
                Some(Expr::bin(op, len, Expr::int(0)))
            }
            Expr::Op(Op::Format, r) if r.len() == 2 => decode_format(&r[0], &r[1]),
            Expr::Invoke(f, args) if matches!(args.as_slice(), [Expr::Op(Op::Untuple, _)]) => {
                let Expr::Op(_, inner) = &args[0] else {
                    unreachable!()
                };
                match &inner[0] {
                    Expr::Tuple(xs) => Some(Expr::Invoke(f.clone(), xs.clone())),
                    Expr::Lit(Lit::Null) => Some(Expr::Invoke(f.clone(), vec![])),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(n) = new {
            *e = n;
        }
    });
    // Arguments of a format left undecoded.
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Op(Op::FmtArg(shown), r) = e {
            let hole = || Expr::Hole("`Display` of a float".into(), Some(B::String), None);
            *e = bare_arg(std::mem::take(r), *shown).unwrap_or_else(hole);
        }
    });
    // A range a `for` loop iterates is a list of its values; other ranges
    // left after slicing are `Range` values.
    ir::for_each_block(b, &mut |b| {
        for s in b.iter_mut() {
            if let Stmt::For(_, Expr::Op(Op::Range(big), r), _) = s
                && r.len() == 2
            {
                let f = if *big { "big_range_list" } else { "range_list" };
                let list = Expr::Call(vec!["root".into(), "rstd".into(), f.into()], r.clone());
                if let Stmt::For(_, e, _) = s {
                    *e = list;
                }
            }
        }
    });
    ir::rewrite_block(b, &mut |e| {
        if let Expr::Op(Op::Range(big), r) = e
            && r.len() == 2
        {
            let t = if *big { B::BigInt } else { B::Int };
            *e = Expr::Construct(
                B::Apply("root.rstd.Range".into(), vec![t]),
                vec![("start".into(), r[0].clone()), ("end".into(), r[1].clone())],
            );
        }
    });
}

/// `e` as a `t`, where BAML can't tell that it is one.
fn typed(t: B, e: Expr) -> Expr {
    let f = Expr::Path(vec!["root".into(), "rstd".into(), "typed".into()]);
    Expr::Invoke(Box::new(Expr::TypeArgs(Box::new(f), vec![t])), vec![e])
}

/// BAML accepts a loop over a hole only when its type is a list, and one over
/// a list of tuples gives it the union of their types.
fn type_iterated(locals: &[Local], b: &mut Block) {
    // The loop's local was bound to what `next` gave.
    let item = |l: LocalId| match &locals[l].ty {
        B::Optional(t) => match &**t {
            B::Apply(some, ts) if some == "Some" => ts[0].clone(),
            t => t.clone(),
        },
        t => t.clone(),
    };
    ir::for_each_block(b, &mut |b| {
        for s in b {
            match s {
                Stmt::For(l, Expr::Hole(_, ty, _), _) => *ty = Some(B::Array(Box::new(item(*l)))),
                Stmt::For(l, list @ Expr::Array(_), _) => {
                    let t = B::Array(Box::new(item(*l)));
                    if matches!(&t, B::Array(t) if matches!(**t, B::Tuple(_)))
                        && infers_narrower(&t, list)
                    {
                        *list = typed(t, std::mem::replace(list, Expr::null()));
                    }
                }
                _ => {}
            }
        }
    });
}

/// `Result` unwraps left on values, as matches.
fn unwraps(locals: &mut Vec<Local>, b: &mut Block) {
    ir::rewrite_block(b, &mut |e| {
        let Expr::Unwrap {
            value,
            ok,
            error,
            err,
        } = e
        else {
            return;
        };
        if let Expr::Construct(B::Apply(c, _), fs) = &**value
            && c == if *err { "Err" } else { "Ok" }
        {
            *e = fs[0].1.clone();
            return;
        }
        let (class, field, ty) = if *err {
            ("Err", "error", error)
        } else {
            ("Ok", "value", ok)
        };
        let msg = crate::results::failed_unwrap(*err);
        let ty = B::Apply(class.into(), vec![ty.clone()]);
        locals.push(Local::new(Some(field.into()), ty.clone(), Origin::Binder));
        let bind = locals.len() - 1;
        let arms = vec![
            Arm {
                pat: Pattern::Bind(bind, Some(ty)),
                guard: None,
                body: vec![Stmt::Tail(Expr::Local(bind).field(field))],
            },
            Arm {
                pat: Pattern::Wild,
                guard: None,
                body: vec![Stmt::Tail(Expr::call(
                    "baml.sys.panic",
                    vec![Expr::str(msg)],
                ))],
            },
        ];
        *e = Expr::Match(
            Box::new(std::mem::replace(&mut **value, Expr::null())),
            arms,
        );
    });
}

/// `&s[i]` for a range `i` of byte offsets.
fn str_index(s: &Expr, i: &Expr) -> Option<Expr> {
    let (start, end) = match i {
        Expr::Op(Op::Range(_), r) => (r[0].clone(), r[1].clone()),
        Expr::Op(Op::RangeFrom, r) => (r[0].clone(), big(s.clone().method("byte_length", vec![]))),
        Expr::Lit(Lit::Null) => return Some(s.clone()),
        _ => return None,
    };
    Some(Expr::call(
        "root.rstd.str_slice",
        vec![s.clone(), start, end],
    ))
}

/// `v.get(i)` for a range `i`, through the support function `get`, where `len`
/// is the method that gives the end of `v`.
fn get_range(v: &Expr, i: &Expr, get: &str, len: &str) -> Option<Expr> {
    let (start, end) = match i {
        Expr::Op(Op::Range(_), r) => (r[0].clone(), r[1].clone()),
        Expr::Op(Op::RangeFrom, r) => (r[0].clone(), big(v.clone().method(len, vec![]))),
        _ => return None,
    };
    let get = vec!["root".into(), "rstd".into(), get.into()];
    Some(Expr::Call(get, vec![v.clone(), start, end]))
}

/// `v[i]`, or the items of `v` in `i` when that is a range, which has to be
/// within `v`.
fn index(v: Expr, i: Expr) -> Expr {
    match i {
        Expr::Op(Op::Range(_), r) => {
            let args = std::iter::once(v).chain(r.into_iter().map(small));
            Expr::call("root.rstd.list_slice", args.collect())
        }
        Expr::Op(Op::RangeFrom, mut r) => {
            Expr::call("root.rstd.list_slice_from", vec![v, small(r.remove(0))])
        }
        // `RangeFull`, which carries nothing.
        Expr::Lit(Lit::Null) => v,
        i => Expr::Index(Box::new(v), Box::new(small(i))),
    }
}

/// `v.drain(i)`.
fn drain(v: Expr, i: Expr) -> Expr {
    match i {
        Expr::Op(Op::Range(_), r) => {
            let args = std::iter::once(v).chain(r.into_iter().map(small));
            Expr::call("root.rstd.list_drain", args.collect())
        }
        Expr::Op(Op::RangeFrom, mut r) => {
            Expr::call("root.rstd.list_drain_from", vec![v, small(r.remove(0))])
        }
        // `RangeFull`, which carries nothing.
        Expr::Lit(Lit::Null) => Expr::call("root.rstd.list_drain_from", vec![v, Expr::int(0)]),
        i => {
            let (start, end) = (i.clone().field("start"), i.field("end"));
            Expr::call("root.rstd.list_drain", vec![v, small(start), small(end)])
        }
    }
}

/// Applies `f` to every local index in `b`: reads, definitions, binders and lambda parameters.
pub(crate) fn remap_locals(b: &mut [Stmt], f: &dyn Fn(LocalId) -> LocalId) {
    fn pat(p: &mut Pattern, f: &dyn Fn(LocalId) -> LocalId) {
        match p {
            Pattern::Bind(l, _) => *l = f(*l),
            Pattern::Or(ps) => ps.iter_mut().for_each(|p| pat(p, f)),
            _ => {}
        }
    }
    fn stmts(b: &mut [Stmt], f: &dyn Fn(LocalId) -> LocalId) {
        for s in b.iter_mut() {
            match s {
                Stmt::Set(l, _) | Stmt::Let(l, _, _) | Stmt::For(l, _, _) => *l = f(*l),
                Stmt::LetTuple(ls, _) => ls.iter_mut().for_each(|l| *l = f(*l)),
                Stmt::Match(_, arms) => arms.iter_mut().for_each(|a: &mut Arm| pat(&mut a.pat, f)),
                _ => {}
            }
            for inner in s.blocks_mut() {
                stmts(inner, f);
            }
        }
    }
    stmts(b, f);
    ir::rewrite_block(b, &mut |e| match e {
        Expr::Local(l) => *l = f(*l),
        Expr::Lambda(ps, _, body) => {
            for p in ps {
                *p = f(*p);
            }
            stmts(body, f);
        }
        Expr::Catch(_, e, body) => {
            *e = f(*e);
            stmts(body, f);
        }
        Expr::Block(body) => stmts(body, f),
        Expr::Match(_, arms) => arms.iter_mut().for_each(|a| {
            pat(&mut a.pat, f);
            stmts(&mut a.body, f);
        }),
        Expr::If(_, x, y) => {
            stmts(x, f);
            stmts(y, f);
        }
        _ => {}
    });
}

/// Replaces local `from` with `to` everywhere in `b`.
pub(crate) fn rename_local(b: &mut Block, from: LocalId, to: LocalId) {
    remap_locals(b, &|l| if l == from { to } else { l });
}
