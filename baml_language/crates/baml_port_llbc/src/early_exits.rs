//! `if c { return x; } rest` as the source has it. Charon gives it as a
//! switch with `rest` in the branch that goes on and nothing in the other,
//! with `return x` after the switch. Both ways end the function, so the two
//! can trade places.
//!
//! When only some arms of a `match` return, Charon also copies what follows
//! the `match` into every arm that goes on. The copies become one again.
//!
//! When a loop returns from its body, Charon puts what follows the loop in
//! the arm that ends it, and the `return` after the loop. Those trade places
//! too.

use std::cmp::Ordering;

use charon_lib::{
    ast::{
        BranchId, FileId, SpanData, TranslatedCrate,
        llbc_ast::{Block, Statement, StatementKind as K},
    },
    ids::IndexVec,
};

use crate::lower::llbc_diverges;

pub(crate) fn restore(k: &mut TranslatedCrate) {
    crate::visit::each_body_mut(k, |_| true, |body| block(&mut body.body, None));
}

/// `after`: what runs after `b`, when that only leaves the function or the
/// loop.
fn block(b: &mut Block, after: Option<&[Statement]>) {
    let mut i = 0;
    while i < b.statements.len() {
        // Only these two rearrange what follows them; splitting a long run of
        // plain statements at each one would move it again and again.
        if !matches!(b.statements[i].kind, K::Switch { .. } | K::Loop(_)) {
            i += 1;
            continue;
        }
        let tail = b.statements.split_off(i + 1);
        let s = &mut b.statements[i];
        let rest = match &mut s.kind {
            K::Switch { branches, .. } => {
                let mut rest = tail;
                let mut both = branches.iter_mut();
                if let (Some(x), Some(y), None) = (both.next(), both.next(), both.next()) {
                    let (exit, on) = if first(&x.statements).is_none() {
                        (x, y)
                    } else {
                        (y, x)
                    };
                    if let Some(after) = after
                        && !llbc_diverges(&rest)
                    {
                        let mut whole = rest.clone();
                        whole.extend(after.iter().cloned());
                        if exits_first(&exit.statements, &whole, &on.statements) {
                            rest = whole;
                        }
                    }
                    if exits_first(&exit.statements, &rest, &on.statements) {
                        exit.statements.append(&mut rest);
                        rest = std::mem::take(&mut on.statements);
                    } else if let Some(next) = leaving(&rest, after) {
                        lift_rest(branches, &mut rest, next);
                    } else if rest.is_empty() {
                        // Nothing follows: the arm that fails leaves by itself.
                        lift_rest(branches, &mut rest, vec![]);
                    }
                }
                let next = leaving(&rest, after);
                for branch in branches.iter_mut() {
                    block(branch, next.as_deref());
                }
                share(branches, &mut rest, next.as_deref());
                rest
            }
            K::Loop(inner) => {
                let next = leaving(&tail, after)
                    .filter(|next| llbc_diverges(next))
                    .or_else(|| {
                        (llbc_diverges(&tail) && breaks(inner, 0) == 1).then(|| tail.clone())
                    });
                let last = next.and_then(|next| take_last_arm(inner, &next));
                let again = Statement::new(s.span, K::Continue(0));
                block(inner, Some(&[again]));
                last.unwrap_or(tail)
            }
            _ => unreachable!("only a switch or a loop gets here"),
        };
        b.statements.extend(rest);
        i += 1;
    }
}

/// For the switch of a `?`, puts the arm that goes on in front of `rest`, when
/// that only leaves by way of `next`. The other arm then leaves on its own.
fn lift_rest(
    branches: &mut IndexVec<BranchId, Block>,
    rest: &mut Vec<Statement>,
    next: Vec<Statement>,
) {
    let mut both = branches.iter_mut();
    let (Some(x), Some(y), None) = (both.next(), both.next(), both.next()) else {
        return;
    };
    let (fail, on) = if is_failed_try(x, y) {
        (x, y)
    } else if is_failed_try(y, x) {
        (y, x)
    } else {
        return;
    };
    if !exits(fail) {
        if !llbc_diverges(&next) {
            return;
        }
        fail.statements.extend(next);
    }
    if llbc_diverges(&on.statements) {
        rest.clear();
    }
    rest.splice(0..0, std::mem::take(&mut on.statements));
}

/// Whether both arms start at the end of one expression, as those of a `?` do,
/// and `fail` is the one that returns: what it does first has the span of the
/// `?` alone, or, if that tells nothing, only `on` goes on to later statements.
fn is_failed_try(fail: &Block, on: &Block) -> bool {
    let (Some(at), Some(also)) = (first(&fail.statements), first(&on.statements)) else {
        return false;
    };
    let start = |s: SpanData| (s.beg.line, s.beg.col);
    if at.file_id != also.file_id || end(at) != end(also) {
        return false;
    }
    match start(at).cmp(&start(also)) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => last_in(fail, at.file_id, None) < last_in(on, at.file_id, None),
    }
}

/// The statements of the arm that ends the loop `b` when they come after the
/// loop in the source, for the caller to put there. `next`: what runs after
/// the loop, which every other way out of it now does itself.
fn take_last_arm(b: &mut Block, next: &[Statement]) -> Option<Vec<Statement>> {
    let path = last_arm(b, b, next)?;
    map_jumps(&mut b.statements, 0, &mut |s, depth| match s.kind {
        K::Break(d) if d == depth => {
            let mut next = next.to_vec();
            map_jumps(&mut next, 0, &mut |mut s, inner| {
                if let K::Break(d) | K::Continue(d) = &mut s.kind
                    && *d >= inner
                {
                    *d += depth + 1;
                }
                vec![s]
            });
            next
        }
        _ => vec![s],
    });
    let mut arm = b;
    for (i, branch) in path {
        let K::Switch { branches, .. } = &mut arm.statements[i].kind else {
            unreachable!("found as a switch")
        };
        arm = &mut branches[branch];
    }
    let mut last = arm.clone();
    arm.statements = vec![Statement::new(last.span, K::Break(0))];
    // One loop fewer is around them.
    map_jumps(&mut last.statements, 0, &mut |mut s, depth| {
        if let K::Break(d) | K::Continue(d) = &mut s.kind
            && *d > depth
        {
            *d -= 1;
        }
        vec![s]
    });
    Some(last.statements)
}

/// Where in `b`, a part of the body of the loop `whole`, the arm
/// [`take_last_arm`] takes is: the switch and branch at each level.
fn last_arm(b: &Block, whole: &Block, next: &[Statement]) -> Option<Vec<(usize, BranchId)>> {
    let comes_last = |arm: &Block| {
        first(&arm.statements).is_some_and(|s| {
            let start = Some((s.beg.line, s.beg.col));
            let last = last_in(whole, s.file_id, Some(arm));
            last.is_some()
                && last < start
                && (only_leaves(next) || last_of(next, s.file_id, None) < start)
        })
    };
    b.statements.iter().enumerate().find_map(|(i, s)| {
        let K::Switch { branches, .. } = &s.kind else {
            return None;
        };
        // What a `?` matches on and its arms end at the same place.
        let matched = b.statements[..i].iter().rev().find_map(acting);
        let fails = |arm: &Block| {
            let at = first(&arm.statements).map(end);
            at.is_some() && at == matched.map(end)
        };
        branches.iter_enumerated().find_map(|(id, arm)| {
            let ends_loop = exits(arm) && !only_leaves(&arm.statements) && !goes_on(arm, 0);
            let mut path = if ends_loop && comes_last(arm) && !fails(arm) {
                vec![]
            } else {
                last_arm(arm, whole, next)?
            };
            path.insert(0, (i, id));
            Some(path)
        })
    })
}

/// How often `b`, `depth` loops inside one, ends that loop.
pub(crate) fn breaks(b: &Block, depth: usize) -> usize {
    let nested = |s: &Statement| match &s.kind {
        K::Break(d) => usize::from(*d == depth),
        K::Loop(b) => breaks(b, depth + 1),
        K::Switch { branches, .. } => branches.iter().map(|b| breaks(b, depth)).sum(),
        _ => 0,
    };
    b.statements.iter().map(nested).sum()
}

/// The last place in the file `id` where a statement in `b` outside `arm`
/// starts. A `return` counts for nothing, since Charon puts it at the
/// function's end.
fn last_in(b: &Block, id: FileId, arm: Option<&Block>) -> Option<(u32, u32)> {
    if arm.is_some_and(|arm| std::ptr::eq(b, arm)) {
        return None;
    }
    last_of(&b.statements, id, arm)
}

/// [`last_in`] for statements in sequence.
fn last_of(stmts: &[Statement], id: FileId, arm: Option<&Block>) -> Option<(u32, u32)> {
    let last = |s: &Statement| {
        let own = acting(s)
            .filter(|at| at.file_id == id && !matches!(s.kind, K::Return))
            .map(|at| (at.beg.line, at.beg.col));
        let inner = match &s.kind {
            K::Loop(b) => last_in(b, id, arm),
            K::Switch { branches, .. } => branches.iter().filter_map(|b| last_in(b, id, arm)).max(),
            _ => None,
        };
        inner.max(own)
    };
    stmts.iter().filter_map(last).max()
}

/// Whether `b`, `depth` loops inside one, goes on with that loop.
pub(crate) fn goes_on(b: &Block, depth: usize) -> bool {
    b.statements.iter().any(|s| match &s.kind {
        K::Continue(d) => *d == depth,
        K::Loop(b) => goes_on(b, depth + 1),
        K::Switch { branches, .. } => branches.iter().any(|b| goes_on(b, depth)),
        _ => false,
    })
}

/// Replaces each `break` and `continue` in `b` by what `f` makes of it and
/// the number of loops around it.
pub(crate) fn map_jumps(
    stmts: &mut Vec<Statement>,
    depth: usize,
    f: &mut impl FnMut(Statement, usize) -> Vec<Statement>,
) {
    for mut s in std::mem::take(stmts) {
        match &mut s.kind {
            K::Break(_) | K::Continue(_) => {
                stmts.extend(f(s, depth));
                continue;
            }
            K::Loop(b) => map_jumps(&mut b.statements, depth + 1, f),
            K::Switch { branches, .. } => {
                branches
                    .iter_mut()
                    .for_each(|b| map_jumps(&mut b.statements, depth, f));
            }
            _ => {}
        }
        stmts.push(s);
    }
}

/// `rest` then `after`, when all they do is leave the function or the loop.
fn leaving(rest: &[Statement], after: Option<&[Statement]>) -> Option<Vec<Statement>> {
    if !only_leaves(rest) {
        return None;
    }
    if llbc_diverges(rest) {
        return Some(rest.to_vec());
    }
    Some([rest, after?].concat())
}

/// Moves the statements that at least two ways through the switch end with in
/// front of `rest`, which follows it, when every other way exits. `next`:
/// what runs after the switch, when that only exits.
fn share(
    branches: &mut IndexVec<BranchId, Block>,
    rest: &mut Vec<Statement>,
    next: Option<&[Statement]>,
) {
    let mut closed = branches.clone();
    if let Some(next) = next {
        closed.iter_mut().for_each(|b| close(b, next));
    }
    let ends: Vec<Vec<&Block>> = closed.iter().map(ends).collect();
    let mut found: Vec<&[Statement]> = vec![];
    for (i, a) in ends.iter().enumerate() {
        for b in &ends[i + 1..] {
            for (x, y) in a.iter().flat_map(|x| b.iter().map(move |y| (x, y))) {
                let common = common_end(&x.statements, &y.statements);
                if !only_leaves(common) {
                    found.push(common);
                }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.len()));
    let ends_or_exits = |b: &Block, f: &[Statement]| ends_with(b, f) || exits(b);
    let Some(shared) = found
        .into_iter()
        .find(|f| closed.iter().all(|b| ends_or_exits(b, f)))
        .map(<[Statement]>::to_vec)
    else {
        return;
    };
    closed.iter_mut().for_each(|b| strip(b, &shared));
    *branches = closed;
    if llbc_diverges(&shared) {
        rest.clear();
    }
    rest.splice(0..0, shared);
}

fn exits(b: &Block) -> bool {
    llbc_diverges(&b.statements)
}

/// The branches of the switch `b` ends with.
fn last_switch(b: &Block) -> Option<&IndexVec<BranchId, Block>> {
    match b.statements.last().map(|s| &s.kind) {
        Some(K::Switch { branches, .. }) => Some(branches),
        _ => None,
    }
}

fn last_switch_mut(b: &mut Block) -> Option<&mut IndexVec<BranchId, Block>> {
    match b.statements.last_mut().map(|s| &mut s.kind) {
        Some(K::Switch { branches, .. }) => Some(branches),
        _ => None,
    }
}

/// Has every way through `b` exit on its own, by `next` if it goes on.
fn close(b: &mut Block, next: &[Statement]) {
    if exits(b) {
        return;
    }
    match last_switch_mut(b) {
        Some(branches) => branches.iter_mut().for_each(|b| close(b, next)),
        None => b.statements.extend(next.iter().cloned()),
    }
}

/// Whether `stmts` does nothing but leave the function or a loop.
pub(crate) fn only_leaves(stmts: &[Statement]) -> bool {
    stmts
        .iter()
        .all(|s| matches!(s.kind, K::Return | K::Break(_) | K::Continue(_)) || acting(s).is_none())
}

/// The longest run of statements both end with. Statements are equal only
/// when they come from the same place in the source.
fn common_end<'a>(a: &'a [Statement], b: &[Statement]) -> &'a [Statement] {
    let pairs = a.iter().rev().zip(b.iter().rev());
    &a[a.len() - pairs.take_while(|(x, y)| x == y).count()..]
}

/// `b`, and the branches of the switch it ends with.
fn ends(b: &Block) -> Vec<&Block> {
    let inner = last_switch(b).into_iter().flatten().flat_map(ends);
    std::iter::once(b).chain(inner).collect()
}

/// Whether every way through `b` ends with `shared` or exits, and some way
/// ends with it.
fn ends_with(b: &Block, shared: &[Statement]) -> bool {
    b.statements.ends_with(shared)
        || last_switch(b).is_some_and(|branches| {
            let ends: Vec<bool> = branches.iter().map(|b| ends_with(b, shared)).collect();
            ends.contains(&true) && ends.iter().zip(branches).all(|(e, b)| *e || exits(b))
        })
}

/// Takes `shared` off every way through `b` that ends with it.
fn strip(b: &mut Block, shared: &[Statement]) {
    if b.statements.ends_with(shared) {
        b.statements.truncate(b.statements.len() - shared.len());
    } else if ends_with(b, shared)
        && let Some(branches) = last_switch_mut(b)
    {
        branches.iter_mut().for_each(|b| strip(b, shared));
    }
}

/// Whether all of `after`, which only the branch `empty` reaches, comes before
/// the other branch `on` in the source.
fn exits_first(empty: &[Statement], after: &[Statement], on: &[Statement]) -> bool {
    let (Some(exit), Some(rest)) = (first(after), first(on)) else {
        return false;
    };
    // The arms of a `?`, which end at the same place.
    if end(exit) == end(rest) {
        return false;
    }
    let start = Some((rest.beg.line, rest.beg.col));
    let last = last_of(after, rest.file_id, None);
    first(empty).is_none()
        && llbc_diverges(after)
        && llbc_diverges(on)
        && last.is_some()
        && last < start
}

/// Where the first statement that does something is.
fn first(stmts: &[Statement]) -> Option<SpanData> {
    stmts.iter().find_map(acting)
}

fn end(s: SpanData) -> (u32, u32) {
    (s.end.line, s.end.col)
}

fn acting(s: &Statement) -> Option<SpanData> {
    let acts = !matches!(
        s.kind,
        K::StorageLive(_) | K::StorageDead(_) | K::Drop { .. } | K::Nop
    );
    acts.then(|| s.span.data())
}
