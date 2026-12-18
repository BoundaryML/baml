//! `compare_bytes` on the bytes of two slices, which is what rustc makes of a
//! byte string in a pattern (`match bytes { b"secs" => .. }`):
//!
//! ```text
//! a = &raw const (*left)
//! p = cast<*const u8>(move a)
//! b = &raw const (*right)
//! q = cast<*const u8>(move b)
//! order = compare_bytes(move p, move q, n)
//! ```
//!
//! The pointers serve only that call, so here it takes the slices themselves,
//! which is what `rstd.compare_bytes` takes.

use charon_lib::ast::llbc_ast::{Block, ExprBody, Statement, StatementKind as K};
use charon_lib::ast::{
    Body, BodyVisitable, CastKind, FnOperand, FnPtrKind, FunDeclId, IntegerTy, LocalId, Operand,
    Place, PlaceKind, ProjectionElem, Rvalue, ScalarTy, TranslatedCrate, Ty, TyKind, UIntTy, UnOp,
};
use std::collections::{BTreeMap, BTreeSet};

/// The name rustc gives the intrinsic.
pub(crate) const COMPARE_BYTES: &str = "compare_bytes";

pub(crate) fn restore(k: &mut TranslatedCrate) {
    let compare: BTreeSet<FunDeclId> = k
        .fun_decls
        .iter()
        .filter(|d| matches!(&d.body, Body::Intrinsic { name, .. } if name == COMPARE_BYTES))
        .map(|d| d.def_id)
        .collect();
    if compare.is_empty() {
        return;
    }
    for d in k.fun_decls.iter_mut() {
        if let Body::Structured(body) = &mut d.body {
            restore_in(body, &compare);
        }
    }
}

fn restore_in(body: &mut ExprBody, compare: &BTreeSet<FunDeclId>) {
    let mut mentions: BTreeMap<LocalId, usize> = BTreeMap::new();
    body.body.dyn_visit_in_body(|p: &Place| {
        if let Some(l) = p.local_id() {
            *mentions.entry(l).or_default() += 1;
        }
    });
    let mut unused = vec![];
    body.body.dyn_visit_in_body_mut(|b: &mut Block| {
        for at in 0..b.statements.len() {
            let K::Call { call, .. } = &b.statements[at].kind else {
                continue;
            };
            let is_compare = matches!(&call.func, FnOperand::Regular(f)
                if matches!(&*f.kind, FnPtrKind::Fun(id) if compare.contains(id)));
            let [left, right, _] = call.args.as_slice() else {
                continue;
            };
            if !is_compare {
                continue;
            }
            let before = &b.statements[..at];
            let (Some(left), Some(right)) = (
                pointed(before, left, &mentions),
                pointed(before, right, &mentions),
            ) else {
                continue;
            };
            let K::Call { call, .. } = &mut b.statements[at].kind else {
                unreachable!()
            };
            for (arg, of) in call.args.iter_mut().zip([&left, &right]) {
                *arg = Operand::Read(of.slice.clone());
            }
            for of in [left, right] {
                for (set, local) in of.steps {
                    b.statements[set].kind = K::Nop;
                    unused.push(local);
                }
            }
        }
    });
    // Nothing declares a raw pointer that the function no longer has.
    for local in unused {
        body.locals.locals[local].ty = Ty::mk_unit();
    }
}

/// The slice a pointer to bytes is of.
struct Pointed {
    slice: Place,
    /// The statements that make the pointer, and the locals they set.
    steps: Vec<(usize, LocalId)>,
}

/// What `pointer`, an argument of `compare_bytes`, points into, when the
/// statements `before` the call make it from a reference to a slice of bytes
/// and nothing else uses it.
fn pointed(
    before: &[Statement],
    pointer: &Operand,
    mentions: &BTreeMap<LocalId, usize>,
) -> Option<Pointed> {
    let Operand::Move(p) = pointer else {
        return None;
    };
    let mut local = p.as_local()?;
    let mut steps = vec![];
    loop {
        // Its definition and its one use.
        if mentions.get(&local) != Some(&2) {
            return None;
        }
        let set = before
            .iter()
            .rposition(|s| matches!(&s.kind, K::Assign(to, _) if to.as_local() == Some(local)))?;
        steps.push((set, local));
        let K::Assign(_, value) = &before[set].kind else {
            unreachable!()
        };
        match &**value {
            Rvalue::UnaryOp(UnOp::Cast(CastKind::RawPtr(..)), Operand::Move(from)) => {
                local = from.as_local()?;
            }
            Rvalue::RawPtr { place, .. } => {
                let PlaceKind::Projection(of) = &place.kind else {
                    return None;
                };
                let (slice, ProjectionElem::Deref) = &**of else {
                    return None;
                };
                let byte = TyKind::Scalar(ScalarTy::Integer(IntegerTy::Unsigned(UIntTy::U8)));
                let bytes = match slice.ty.kind() {
                    TyKind::Ref(_, t, _) => t
                        .as_array_or_slice()
                        .is_some_and(|item| *item.kind() == byte),
                    _ => false,
                };
                return bytes.then(|| Pointed {
                    slice: slice.clone(),
                    steps,
                });
            }
            _ => return None,
        }
    }
}
