//! `for x in xs.iter_mut()` over items BAML copies, such as numbers: what the
//! loop writes to `x` is stored in the list by its index.

use crate::ir::{self, Block, Expr, Lit, Local, LocalId, Op, Origin, Stmt};
use crate::lower::{range_start, small};
use baml_codegen::Ty as B;

/// Where a loop's items are kept: the list, and the index of the first.
struct Items {
    list: Expr,
    start: Option<Expr>,
}

/// What `e`, the operand of an `Op::IterMut`, goes over: the list to iterate,
/// and where its items are.
fn items(e: &Expr) -> (Expr, Items) {
    match e {
        Expr::Op(Op::SliceMut, r) => {
            let part = Expr::Op(Op::IndexOf, vec![r[0].clone(), r[1].clone()]);
            let start = Some(small(range_start(&r[1])));
            let list = r[0].clone();
            (part, Items { list, start })
        }
        list => {
            let list = list.clone();
            (list.clone(), Items { list, start: None })
        }
    }
}

/// The lists `over`, the iterable of a loop, goes through whose items are the
/// copies `iter_mut` gives, each with its place in the loop's pair, if `over`
/// makes pairs. `before` is the statement before the loop, which may make the
/// iterator.
fn iterated(over: &mut Expr, before: Option<&mut Stmt>) -> Vec<(Items, Option<usize>)> {
    fn list(e: &mut Expr) -> Option<Items> {
        let Expr::Op(Op::IterMut, of) = e else {
            return None;
        };
        let (list, items) = items(&of[0]);
        *e = list;
        Some(items)
    }
    if let Expr::Invoke(f, args) = over
        && let Expr::TypeArgs(f, _) = &**f
        && let Expr::Path(p) = &**f
    {
        let first = match p.last().map(String::as_str) {
            // The index comes before the item.
            Some("enumerate") => 1,
            Some("zip" | "zip_iter") => 0,
            Some("pull") => {
                let source = match (&args[0], before) {
                    (Expr::Local(l), Some(Stmt::Set(x, e) | Stmt::Let(x, _, e))) if l == x => e,
                    _ => &mut args[0],
                };
                return pulled(source).into_iter().collect();
            }
            _ => return vec![],
        };
        let lists = args.iter_mut().enumerate();
        return lists
            .filter_map(|(i, e)| Some((list(e)?, Some(first + i))))
            .collect();
    }
    list(over).map(|items| (items, None)).into_iter().collect()
}

/// The list that `source`, an iterator of the crate's own, goes through by
/// `iter_mut`, whose items are the second of the pairs it gives.
fn pulled(source: &mut Expr) -> Option<(Items, Option<usize>)> {
    let mut found = None;
    source.rewrite(&mut |e| {
        if let Expr::Op(Op::IterMut, of) = e {
            let (list, items) = items(&of[0]);
            *e = list;
            found = Some((items, Some(1)));
        }
    });
    found
}

/// Has the writes of `body` to the item `x` store it at `at` in the list too.
/// With a `slot`, the item is that one of the pair `x`.
fn store(body: &mut Block, x: LocalId, slot: Option<usize>, list: &Expr, at: &Expr) -> bool {
    let part = |i: usize| Expr::Local(x).field(i.to_string());
    let item = slot.map_or(Expr::Local(x), part);
    let mut found = false;
    ir::for_each_block(body, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            if let Stmt::Expr(Expr::Op(Op::StoreItem, w)) = &b[i]
                && w[0] == item
            {
                let new = w[1].clone();
                let new = match slot {
                    Some(0) => Expr::Tuple(vec![new, part(1)]),
                    Some(_) => Expr::Tuple(vec![part(0), new]),
                    None => new,
                };
                let place = Expr::Index(Box::new(list.clone()), Box::new(at.clone()));
                b[i] = Stmt::Set(x, new);
                b.insert(i + 1, Stmt::Assign(place, item.clone()));
                found = true;
            }
            i += 1;
        }
    });
    found
}

/// Has `xs[a..][..n]` be `xs[a..a + n]`, and `xs[a..][i]` be `xs[a + i]`.
fn join_parts(e: &mut Expr) {
    let Expr::Op(Op::SliceMut | Op::IndexOf, r) = e else {
        return;
    };
    let Expr::Op(Op::SliceMut, part) = &r[0] else {
        return;
    };
    let Expr::Op(Op::RangeFrom, from) = &part[1] else {
        return;
    };
    let moved = |at: &Expr| {
        if small(at.clone()) == Expr::int(0) {
            from[0].clone()
        } else {
            Expr::bin("+", from[0].clone(), at.clone())
        }
    };
    let at = match &r[1] {
        Expr::Op(op @ (Op::Range(_) | Op::RangeFrom), ends) => {
            Expr::Op(*op, ends.iter().map(moved).collect())
        }
        Expr::Op(..) | Expr::Lit(Lit::Null) => return,
        at => moved(at),
    };
    (r[0], r[1]) = (part[0].clone(), at);
}

pub(crate) fn apply(locals: &mut Vec<Local>, b: &mut Block) {
    ir::rewrite_block(b, &mut join_parts);
    ir::for_each_block(b, &mut |b| {
        let mut i = 0;
        while i < b.len() {
            let (before, rest) = b.split_at_mut(i);
            let Stmt::For(var, over, body) = &mut rest[0] else {
                i += 1;
                continue;
            };
            let var = *var;
            let lists = iterated(over, before.last_mut());
            if lists.is_empty() {
                i += 1;
                continue;
            }
            let mut n = Local::new(Some("at".into()), B::Int, Origin::User);
            n.shadows = false;
            locals.push(n);
            let at = locals.len() - 1;
            let mut found = false;
            for (items, slot) in lists {
                let place = match items.start {
                    Some(start) => Expr::bin("+", start, Expr::Local(at)),
                    None => Expr::Local(at),
                };
                found |= store(body, var, slot, &items.list, &place);
            }
            if found {
                let one = Expr::Lit(Lit::Int(1));
                let next = Expr::bin("+", Expr::Local(at), one);
                body.insert(0, Stmt::Set(at, next));
                b.insert(i, Stmt::Set(at, Expr::int(-1)));
                i += 1;
            }
            i += 1;
        }
    });
}
