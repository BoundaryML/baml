//! Charon reads control flow with `--no-code-duplication`: code that several
//! branches reach comes once, after a `loop { ...; break }` that the branches
//! `break` out of to get to it. Copying such code into each branch instead
//! can grow a body exponentially, as with the many `?`s of a large
//! `#[derive(Deserialize)]`.
//!
//! Most of those loops go again here, so that the code has the shape
//! Charon's other mode gives it where that does not grow exponentially:
//! - code that only leaves, such as the `return` that every early `return`
//!   reaches, is copied to each `break` to it;
//! - other code after the loop joins the ways that `break` to it, where
//!   moving the code after a branching into the one way that reaches it is
//!   enough for that;
//! - otherwise code without branches that ends by leaving is copied to each
//!   `break` to it.
//!
//! A loop for code with branches that more than one way reaches stays a loop.

use crate::early_exits::{breaks, goes_on, map_jumps, only_leaves};
use crate::lower::llbc_diverges;
use charon_lib::ast::llbc_ast::{Block, Statement, StatementKind as K};
use charon_lib::ast::{Body, BodyVisitable, LocalId, Operand, Rvalue, TranslatedCrate};
use std::collections::{HashMap, HashSet};

pub(crate) fn unwrap(k: &mut TranslatedCrate) {
    for d in k.fun_decls.iter_mut() {
        if let Body::Structured(body) = &mut d.body {
            unwrap_in(&mut body.body);
        }
    }
}

pub(crate) fn unwrap_in(b: &mut Block) {
    without_unwinds(b);
    without_unread_stores(b);
    block(&mut b.statements);
}

/// Empties the blocks that run when a statement panics. BAML does not unwind,
/// so the port never takes them, and their jumps would only hold loops here.
fn without_unwinds(b: &mut Block) {
    b.dyn_visit_in_body_mut(|k: &mut K| match k {
        K::Call { on_unwind, .. }
        | K::Drop { on_unwind, .. }
        | K::Assert { on_unwind, .. }
        | K::Panic { on_unwind, .. } => on_unwind.statements.clear(),
        _ => {}
    });
}

/// Drops the stores of constants into locals that nothing reads, such as the
/// drop flags that `--resugar-drops` no longer reads. They would keep code
/// that only leaves from being seen as such.
fn without_unread_stores(b: &mut Block) {
    fn store(s: &Statement) -> Option<LocalId> {
        match &s.kind {
            K::Assign(p, rv) if matches!(&**rv, Rvalue::Use(Operand::Const(_), _)) => {
                p.as_local().filter(|l| l.index() != 0)
            }
            _ => None,
        }
    }
    // How often each local is named other than where it is stored or marked.
    let mut unread: HashMap<LocalId, usize> = HashMap::new();
    b.dyn_visit_in_body(|l: &LocalId| *unread.entry(*l).or_default() += 1);
    b.dyn_visit_in_body(|s: &Statement| {
        let l = match &s.kind {
            K::StorageLive(l) | K::StorageDead(l) => Some(*l),
            _ => store(s),
        };
        if let Some(n) = l.and_then(|l| unread.get_mut(&l)) {
            *n -= 1;
        }
    });
    let unread: HashSet<LocalId> = unread
        .into_iter()
        .filter(|(_, n)| *n == 0)
        .map(|(l, _)| l)
        .collect();
    b.dyn_visit_in_body_mut(|b: &mut Block| {
        b.statements
            .retain(|s| !store(s).is_some_and(|l| unread.contains(&l)));
    });
}

fn block(stmts: &mut Vec<Statement>) {
    for s in stmts.iter_mut() {
        match &mut s.kind {
            K::Loop(b) => block(&mut b.statements),
            K::Switch { branches, .. } => {
                branches.iter_mut().for_each(|b| block(&mut b.statements));
            }
            _ => {}
        }
    }
    // What follows a statement that never goes on, as unwinding code did,
    // never runs.
    if let Some(end) = stmts
        .iter()
        .position(|s| llbc_diverges(std::slice::from_ref(s)))
    {
        stmts.truncate(end + 1);
    }
    let mut i = 0;
    while i < stmts.len() {
        if let K::Loop(body) = &stmts[i].kind
            && !goes_on(body, 0)
            && llbc_diverges(&body.statements)
            && let Some(flat) = without_loop(&body.statements, &stmts[i + 1..])
        {
            let dead = llbc_diverges(&flat);
            let n = flat.len();
            stmts.splice(i..=i, flat);
            if dead {
                stmts.truncate(i + n);
            }
            // What is in place of the loop is looked at again.
            continue;
        }
        i += 1;
    }
}

fn branchless(stmts: &[Statement]) -> bool {
    !stmts
        .iter()
        .any(|s| matches!(s.kind, K::Switch { .. } | K::Loop(_)))
}

/// The statements of the loop `body`, which never goes on with itself, with
/// the loop gone; `tail` is what runs after the loop. As Charon does, a
/// `tail` that only leaves is copied to each way, other code joins the ways
/// where it can, and code without branches that ends by leaving is copied
/// where it cannot.
fn without_loop(body: &[Statement], tail: &[Statement]) -> Option<Vec<Statement>> {
    if !only_leaves(tail)
        && let Some(mut stmts) = fall_through(body.to_vec())
    {
        one_loop_fewer(&mut stmts);
        return Some(stmts);
    }
    if !(branchless(tail) && llbc_diverges(tail)) {
        return None;
    }
    let mut stmts = body.to_vec();
    map_jumps(&mut stmts, 0, &mut |mut s, depth| {
        match &mut s.kind {
            K::Break(d) if *d == depth => {
                let mut copy = tail.to_vec();
                shift_out(&mut copy, depth);
                return copy;
            }
            K::Break(d) | K::Continue(d) if *d > depth => *d -= 1,
            _ => {}
        }
        vec![s]
    });
    Some(stmts)
}

/// `stmts`, the body of a loop that never goes on with itself, with every
/// `break` of that loop dropped: a way that ended with one ends with the
/// body instead. `None` when that would take a copy of code with branches, or
/// a `break` comes from a loop inside.
fn fall_through(mut stmts: Vec<Statement>) -> Option<Vec<Statement>> {
    let mut i = 0;
    while i < stmts.len() {
        match &mut stmts[i].kind {
            K::Break(0) => {
                stmts.truncate(i);
                return Some(stmts);
            }
            K::Loop(inner) if breaks(inner, 1) > 0 => return None,
            K::Switch { branches, .. } if branches.iter().any(|b| breaks(b, 0) > 0) => {
                let rest = stmts.split_off(i + 1);
                let K::Switch { branches, .. } = &mut stmts[i].kind else {
                    unreachable!("matched as a switch")
                };
                let reaching = branches
                    .iter()
                    .filter(|b| !llbc_diverges(&b.statements))
                    .count();
                if reaching > 1 && !branchless(&rest) {
                    return None;
                }
                for b in branches.iter_mut() {
                    let mut ways = std::mem::take(&mut b.statements);
                    if !llbc_diverges(&ways) {
                        ways.extend(rest.iter().cloned());
                    }
                    b.statements = fall_through(ways)?;
                }
                return Some(stmts);
            }
            _ => i += 1,
        }
    }
    Some(stmts)
}

/// Jumps in `stmts`, which come from outside, put inside `depth` loops.
fn shift_out(stmts: &mut Vec<Statement>, depth: usize) {
    map_jumps(stmts, 0, &mut |mut s, inner| {
        if let K::Break(d) | K::Continue(d) = &mut s.kind
            && *d >= inner
        {
            *d += depth;
        }
        vec![s]
    });
}

/// Jumps out of a loop that is now gone.
fn one_loop_fewer(stmts: &mut Vec<Statement>) {
    map_jumps(stmts, 0, &mut |mut s, depth| {
        if let K::Break(d) | K::Continue(d) = &mut s.kind
            && *d > depth
        {
            *d -= 1;
        }
        vec![s]
    });
}
