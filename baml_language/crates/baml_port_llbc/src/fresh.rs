//! Drops copies of values nothing else holds. Rust copies a `Copy` value
//! each time it is moved, and BAML needs only the copy that parts it from
//! the object it came from.

use std::collections::BTreeMap;

use crate::ir::{self, Block, Expr, LocalId, Stmt};

/// How much of a value nothing else holds.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Own {
    Nothing,
    /// The list itself, but maybe not its items.
    List,
    All,
}

struct Fresh {
    /// What the locals in scope own, of those that are read once, without a
    /// loop or a lambda in between.
    locals: BTreeMap<LocalId, Own>,
    reads: BTreeMap<LocalId, usize>,
    defs: BTreeMap<LocalId, usize>,
}

pub(crate) fn drop_fresh_copies(b: &mut Block) {
    let mut reads: BTreeMap<LocalId, usize> = BTreeMap::new();
    let mut named_twice: BTreeMap<LocalId, usize> = BTreeMap::new();
    ir::block_visit(b, &mut |e| match e {
        Expr::Local(l) => *reads.entry(*l).or_default() += 1,
        Expr::Method(..) if let Some((Expr::Local(l), Own::List)) = copied(e) => {
            *named_twice.entry(*l).or_default() += 1;
        }
        _ => {}
    });
    for (l, n) in named_twice {
        *reads.entry(l).or_default() -= n;
    }
    let defs = ir::def_counts(b);
    let mut fresh = Fresh {
        locals: BTreeMap::new(),
        reads,
        defs,
    };
    fresh.block(b);
}

/// What `e` is a copy of, and how deep a copy.
fn copied(e: &Expr) -> Option<(&Expr, Own)> {
    match e {
        Expr::Call(f, args) if f.join(".") == "baml.deep_copy" => {
            args.first().map(|of| (of, Own::All))
        }
        // `v.slice(0, v.length())`.
        Expr::Method(v, slice, args) if slice == "slice" => match args.as_slice() {
            [start, Expr::Method(of, length, _)]
                if *start == Expr::int(0) && length == "length" && of == v =>
            {
                Some((v, Own::List))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Whether `e` is a list made for whoever asked for it.
fn makes_list(e: &Expr) -> bool {
    match e {
        Expr::Array(_) => true,
        Expr::Method(_, m, _) => matches!(m.as_str(), "slice" | "concat"),
        Expr::Call(f, _) => matches!(
            f.join(".").as_str(),
            "root.rstd.list_slice" | "root.rstd.list_slice_from"
        ),
        _ => false,
    }
}

impl Fresh {
    fn owned(&self, e: &Expr) -> Own {
        match e {
            Expr::Local(l) => self.locals.get(l).copied().unwrap_or(Own::Nothing),
            Expr::Field(of, _) if self.owned(of) == Own::All => Own::All,
            e if makes_list(e) => Own::List,
            e => copied(e).map_or(Own::Nothing, |(_, depth)| depth),
        }
    }

    fn bind(&mut self, l: LocalId, own: Own) {
        let once = |of: &BTreeMap<LocalId, usize>| of.get(&l).is_none_or(|n| *n <= 1);
        if own > Own::Nothing && once(&self.reads) && once(&self.defs) {
            self.locals.insert(l, own);
        }
    }

    /// `b`, which may run more or less often than the code around it.
    fn repeated(&mut self, b: &mut Block) {
        let outer = std::mem::take(&mut self.locals);
        self.block(b);
        self.locals = outer;
    }

    fn arms(&mut self, scrutinee: &mut Expr, arms: &mut [ir::Arm]) {
        let own = self.owned(scrutinee);
        for arm in arms {
            arm.pat.visit_binds(&mut |l| self.bind(l, own));
            if let Some(guard) = &mut arm.guard {
                self.expr(guard);
            }
            self.block(&mut arm.body);
        }
    }

    fn block(&mut self, b: &mut Block) {
        for s in b {
            match s {
                Stmt::Let(l, _, e) | Stmt::Set(l, e) => {
                    self.expr(e);
                    let own = self.owned(e);
                    self.bind(*l, own);
                }
                Stmt::Match(e, arms) => {
                    self.expr(e);
                    self.arms(e, arms);
                }
                Stmt::If(cond, then, els) => {
                    self.expr(cond);
                    self.block(then);
                    self.block(els);
                }
                Stmt::Loop(body) => self.repeated(body),
                Stmt::While(cond, body) => {
                    let outer = std::mem::take(&mut self.locals);
                    self.expr(cond);
                    self.locals = outer;
                    self.repeated(body);
                }
                Stmt::For(_, list, body) => {
                    self.expr(list);
                    self.repeated(body);
                }
                s => s.header_exprs_mut(&mut |e| self.expr(e)),
            }
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        match e {
            Expr::Lambda(_, _, body) => self.repeated(body),
            Expr::Block(body) => self.block(body),
            Expr::Catch(tried, _, body) => {
                self.expr(tried);
                self.block(body);
            }
            Expr::If(cond, then, els) => {
                self.expr(cond);
                self.block(then);
                self.block(els);
            }
            Expr::Match(scrutinee, arms) => {
                self.expr(scrutinee);
                self.arms(scrutinee, arms);
            }
            _ => e.children_mut(&mut |c| self.expr(c)),
        }
        if let Some((original, depth)) = copied(e)
            && self.owned(original) >= depth
        {
            *e = original.clone();
        }
    }
}
