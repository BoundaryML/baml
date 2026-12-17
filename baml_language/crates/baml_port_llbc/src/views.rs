//! Parts of lists that are only measured. `&xs[a..b]` costs nothing in Rust
//! and copies its items in BAML, so what needs only the length of a part gets
//! the list and the bounds of the part instead.

use crate::ir::{self, Block, Expr, LocalId, Stmt};
use crate::passes::is_pure;
use crate::results::FnIr;
use std::collections::BTreeMap;

const SLICE: &str = "root.rstd.list_slice";
const SLICE_FROM: &str = "root.rstd.list_slice_from";
/// A function that gives a part of what it is given, and nothing else.
struct Getter {
    params: Vec<LocalId>,
    value: Expr,
}

type Getters = BTreeMap<String, Getter>;

/// The value of a function that only names or calls something.
fn only_value(b: &Block) -> Option<&Expr> {
    match b.as_slice() {
        [Stmt::Tail(e) | Stmt::Return(Some(e))] => Some(e),
        _ => None,
    }
}

fn getters(fns: &[FnIr]) -> Getters {
    let calls: BTreeMap<&str, &FnIr> = (fns.iter().filter(|f| !f.is_test && !f.fixed_sig))
        .filter(|f| matches!(only_value(&f.body), Some(Expr::Call(..))))
        .map(|f| (f.name.as_str(), f))
        .collect();
    let gives_part = |f: &FnIr| {
        let mut value = only_value(&f.body);
        // A getter may call another; more than a few is a cycle.
        for _ in 0..8 {
            let Some(Expr::Call(p, args)) = value else {
                return false;
            };
            if !args.iter().all(is_pure) {
                return false;
            }
            let name = p.join(".");
            if name == SLICE || name == SLICE_FROM {
                return true;
            }
            value = calls.get(name.as_str()).and_then(|g| only_value(&g.body));
        }
        false
    };
    (calls.values().filter(|f| gives_part(f)))
        .map(|f| {
            let value = only_value(&f.body).expect("found above").clone();
            let params = f.params.clone();
            (f.name.clone(), Getter { params, value })
        })
        .collect()
}

/// What `getter` gives for `args`.
fn given(getter: &Getter, args: &[Expr]) -> Expr {
    let mut value = getter.value.clone();
    value.rewrite(&mut |e| {
        if let Expr::Local(l) = e
            && let Some(i) = getter.params.iter().position(|p| p == l)
        {
            *e = args[i].clone();
        }
    });
    value
}

/// The length of `e`, if that is a part of a list.
fn length(e: &Expr, getters: &Getters) -> Option<Expr> {
    let Expr::Call(p, args) = e else {
        return None;
    };
    let name = p.join(".");
    let of = |e: &Expr| length(e, getters).unwrap_or_else(|| e.clone().method("length", vec![]));
    let (checked, bounds) = match (name.as_str(), args.as_slice()) {
        (SLICE, [xs, bounds @ ..]) => ("root.rstd.length_between", (xs, bounds)),
        (SLICE_FROM, [xs, bounds @ ..]) => ("root.rstd.length_from", (xs, bounds)),
        _ => {
            let getter = getters.get(&name)?;
            return args
                .iter()
                .all(is_pure)
                .then(|| length(&given(getter, args), getters))?;
        }
    };
    let (xs, bounds) = bounds;
    let args = std::iter::once(of(xs)).chain(bounds.iter().cloned());
    Some(Expr::call(checked, args.collect()))
}

pub(crate) fn apply(fns: &mut [FnIr]) {
    let getters = getters(fns);
    for f in fns {
        ir::rewrite_block(&mut f.body, &mut |e| match e {
            Expr::Method(of, m, args) if m == "length" && args.is_empty() => {
                if let Some(length) = length(of, &getters) {
                    *e = length;
                }
            }
            _ => {}
        });
    }
}
