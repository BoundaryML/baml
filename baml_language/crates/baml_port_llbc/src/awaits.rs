//! `async` blocks and functions, as closures that are called once.
//!
//! The Charon fork gives the body of a coroutine as it was written, with the
//! loop rustc makes of each `.await`:
//!
//! ```text
//! awaitee = into_future(future)
//! loop {
//!     polled = poll(Pin::new_unchecked(&mut awaitee), get_context(task_context))
//!     match polled { Ready => { break }, Pending => {} }
//!     task_context = yield(())
//! }
//! result = (polled as Ready).0
//! ```
//!
//! A task in BAML is a green thread, so one that waits needs no state machine.
//! Here an `.await` becomes `result = poll(move awaitee)`: a call of `poll`
//! with the future alone stands for running it to its end. As nothing else in
//! a body can name the task context, the coroutine is then the closure
//! `() -> Output`.

use crate::cx::Cx;
use charon_lib::ast::llbc_ast::{Block, Statement, StatementKind as K};
use charon_lib::ast::{
    Body, BodyVisitable, ClosureInfo, ClosureKind, ConstantExprKind, CoroutineInfo, CoroutineKind,
    FieldId, FnOperand, FnPtrKind, FunDeclId, FunSig, LocalId, Operand, Place, PlaceKind,
    ProjectionElem, RegionBinder, Rvalue, SwitchScrutinee, TranslatedCrate, Ty, TypeDeclId,
    TypeSource, VariantId, WithRetag,
};
use std::collections::{BTreeMap, BTreeSet};

/// The functions of `core` that an `.await` calls besides `poll`.
struct Glue {
    get_context: BTreeSet<FunDeclId>,
    into_future: BTreeSet<FunDeclId>,
}

pub(crate) fn run_through(k: &mut TranslatedCrate) {
    let coroutines: Vec<(TypeDeclId, CoroutineInfo)> = k
        .type_decls
        .iter()
        .filter_map(|d| match &d.src {
            TypeSource::Coroutine { info } if info.kind == CoroutineKind::Async => {
                Some((d.def_id, info.clone()))
            }
            _ => None,
        })
        .collect();
    if coroutines.is_empty() {
        return;
    }
    let glue = {
        let cx = Cx::new(k);
        let named = |is: fn(&str) -> bool| {
            let all = k.fun_decls.iter().filter(|d| !d.item_meta.is_local);
            all.map(|d| d.def_id)
                .filter(|f| is(&cx.item_key(*f)))
                .collect()
        };
        Glue {
            get_context: named(|key| key == "core::future::get_context"),
            into_future: named(|key| key.ends_with("::into_future")),
        }
    };
    for (id, info) in coroutines {
        let Some(resume) = k.fun_decls.get_mut(info.resume.id) else {
            continue;
        };
        if let Body::Structured(body) = &mut resume.body {
            crate::forward_breaks::unwrap_in(&mut body.body);
            let mut awaited = BTreeMap::new();
            body.body.dyn_visit_in_body_mut(|b: &mut Block| {
                while let Some(found) = Await::find(b, &glue) {
                    let result = body.locals.new_var(None, found.output.clone());
                    // Rustc names it, not the source.
                    body.locals.locals[found.awaitee].name = None;
                    awaited.insert(found.polled, (result.clone(), found.awaitee));
                    found.run(b, result);
                }
            });
            read_results(&mut body.body, &awaited);
            let context = LocalId::new(2);
            body.locals.locals[context].ty = Ty::mk_unit();
            body.locals.locals[context].name = None;
            let state = body.locals.locals[LocalId::new(1)].ty.clone();
            let output = body.locals.locals[LocalId::ZERO].ty.clone();
            resume.signature.inputs = vec![state, Ty::mk_unit()];
            resume.signature.output = output;
        }
        let mut signature: FunSig = (*resume.signature).clone();
        signature.inputs.clear();
        k.type_decls[id].src = TypeSource::Closure {
            info: ClosureInfo {
                kind: ClosureKind::FnOnce,
                closure_body: info.resume,
                fn_once_impl: RegionBinder::empty(info.trait_impl),
                fn_mut_impl: None,
                fn_impl: None,
                signature: RegionBinder::empty(signature),
            },
        };
    }
}

/// An `.await` in a block.
struct Await {
    /// The statements that make what `poll` takes start here.
    start: usize,
    poll: usize,
    /// The `match` on what it gives.
    branch: usize,
    awaitee: LocalId,
    polled: LocalId,
    output: Ty,
}

impl Await {
    fn find(b: &mut Block, glue: &Glue) -> Option<Await> {
        for s in &mut b.statements {
            // `F` is a future already, as `IntoFuture` is for all of them.
            if let K::Call { call, dest, .. } = &s.kind
                && called(&call.func).is_some_and(|f| glue.into_future.contains(&f))
                && let [arg] = call.args.as_slice()
                && arg.ty() == &dest.ty
            {
                let value = Rvalue::Use(arg.clone(), WithRetag::No);
                s.kind = K::Assign((**dest).clone(), Box::new(value));
            }
        }
        let calls = |s: &Statement, of: &BTreeSet<FunDeclId>| {
            matches!(&s.kind, K::Call { call, .. }
                if called(&call.func).is_some_and(|f| of.contains(&f)))
        };
        let of = &b.statements;
        let context = of.iter().position(|s| calls(s, &glue.get_context))?;
        let poll = context + 1 + {
            let mut rest = of[context + 1..].iter();
            rest.position(|s| matches!(s.kind, K::Call { .. }))?
        };
        let K::Call { call, dest, .. } = &of[poll].kind else {
            unreachable!()
        };
        let polled = dest.as_local()?;
        let branch = poll + 1 + {
            let mut rest = of[poll + 1..].iter();
            rest.position(|s| {
                matches!(&s.kind, K::Switch { data, .. }
                    if matches!(&data.scrutinee, SwitchScrutinee::Discriminant(p)
                        if p.as_local() == Some(polled)))
            })?
        };
        let (start, awaitee) = pinned(&of[..poll], call.args.first()?)?;
        let output = dest.ty.as_adt()?.generics.types.iter().next()?.clone();
        Some(Await {
            start,
            poll,
            branch,
            awaitee,
            polled,
            output,
        })
    }

    /// Makes `b` go on as if the future had been ready with `result`.
    fn run(&self, b: &mut Block, result: Place) {
        let K::Switch { data, mut branches } = b.statements.swap_remove(self.branch).kind else {
            unreachable!()
        };
        let ready = data.branches.iter().find_map(|(c, branch)| {
            matches!(c.kind(), ConstantExprKind::Discriminant(_, v) if *v == VariantId::ZERO)
                .then_some(*branch)
        });
        let ready = ready.or(data.fallback).expect("a branch for `Ready`");
        b.statements.truncate(self.poll + 1);
        let poll = &mut b.statements[self.poll];
        let K::Call { call, dest, .. } = &mut poll.kind else {
            unreachable!()
        };
        // `poll` and `pinned` agree on which local this is.
        call.args = vec![Operand::Move(Place::new(
            self.awaitee,
            pointee(call.args[0].ty()).clone(),
        ))];
        **dest = result;
        b.statements.drain(self.start..self.poll);
        b.statements.append(&mut branches[ready].statements);
    }
}

/// `T` of a `Pin<&mut T>`.
fn pointee(t: &Ty) -> &Ty {
    let pointer = t.as_adt().and_then(|r| r.generics.types.iter().next());
    let pointer = pointer.and_then(|t| t.as_ref());
    pointer.expect("`poll` takes a `Pin<&mut Self>`").1
}

fn called(f: &FnOperand) -> Option<FunDeclId> {
    match f {
        FnOperand::Regular(f) => match &*f.kind {
            FnPtrKind::Fun(f) => Some(*f),
            FnPtrKind::Trait(..) => None,
        },
        FnOperand::Dynamic(..) => None,
    }
}

/// The local that `arg`, a `Pin::new_unchecked(&mut local)`, refers to, and
/// where in `b` the first statement that only serves it is.
fn pinned(b: &[Statement], arg: &Operand) -> Option<(usize, LocalId)> {
    let mut of = place_of(arg)?.local_id()?;
    let mut end = b.len();
    loop {
        let set = b[..end].iter().rposition(|s| match &s.kind {
            K::Assign(p, _) => p.as_local() == Some(of),
            K::Call { dest, .. } => dest.as_local() == Some(of),
            _ => false,
        })?;
        match &b[set].kind {
            K::Assign(_, value) => match &**value {
                Rvalue::Ref { place, .. } => match &place.kind {
                    PlaceKind::Local(awaitee) => return Some((set, *awaitee)),
                    _ => of = place.local_id()?,
                },
                Rvalue::Use(from, _) => of = place_of(from)?.local_id()?,
                _ => return None,
            },
            K::Call { call, .. } => of = place_of(call.args.first()?)?.local_id()?,
            _ => unreachable!(),
        }
        end = set;
    }
}

fn place_of(o: &Operand) -> Option<&Place> {
    match o {
        Operand::Copy(p, _) | Operand::Move(p) | Operand::Read(p) => Some(p),
        Operand::Const(_) => None,
    }
}

/// Has what reads the value of a `Ready` read the result, and the futures,
/// which run to their end, not be dropped again.
fn read_results(b: &mut Block, awaited: &BTreeMap<LocalId, (Place, LocalId)>) {
    let futures: BTreeSet<LocalId> = awaited.values().map(|(_, f)| *f).collect();
    b.dyn_visit_in_body_mut(|s: &mut Statement| {
        if let K::Drop { place, .. } = &s.kind
            && place.as_local().is_some_and(|l| futures.contains(&l))
        {
            s.kind = K::Nop;
        }
    });
    b.dyn_visit_in_body_mut(|p: &mut Place| {
        if let PlaceKind::Projection(projection) = &p.kind
            && let (of, ProjectionElem::Field(Some(VariantId::ZERO), f)) = &**projection
            && *f == FieldId::ZERO
            && let Some((result, _)) = of.as_local().and_then(|l| awaited.get(&l))
        {
            *p = result.clone();
        }
    });
}
