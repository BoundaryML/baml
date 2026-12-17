//! Threads, locks, channels and work-stealing deques, as the classes of
//! `support/threads.baml`. A thread is a task.

use crate::cx::{Cx, Support};
use crate::ir::{Expr, Stmt};
use crate::lower::Lower;
use crate::std_table::{Mapped, result_tys, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{DynPredicate, Ty, TyKind, TypeVarId};

/// The class for a std type or one of `crossbeam_deque`.
pub(crate) fn class(key: &str) -> Option<&'static str> {
    Some(match key {
        "std::sync::poison::mutex::Mutex" | "std::sync::poison::rwlock::RwLock" => "Lock",
        "std::sync::poison::mutex::MutexGuard"
        | "std::sync::poison::rwlock::RwLockReadGuard"
        | "std::sync::poison::rwlock::RwLockWriteGuard" => "Guard",
        "std::sync::poison::PoisonError" => "PoisonError",
        "std::thread::join_handle::JoinHandle" | "std::thread::scoped::ScopedJoinHandle" => {
            "JoinHandle"
        }
        "std::thread::scoped::Scope" => "Scope",
        "std::sync::mpsc::Sender" => "Sender",
        "std::sync::mpsc::Receiver" => "Receiver",
        "std::sync::mpsc::SendError" => "SendError",
        "std::sync::mpsc::RecvError" => "RecvError",
        _ => return None,
    })
}

/// Whether `p` is `dyn Any`, a value of which BAML knows the type.
pub(crate) fn is_any(cx: &Cx, p: &DynPredicate) -> bool {
    let mut clauses = p.binder.params.trait_clauses.iter();
    clauses.any(|c| cx.item_key(c.trait_.skip_binder.id) == "core::any::Any")
}

/// The type argument `i` of `t`, or of what it refers to.
fn arg(t: &Ty, i: usize) -> Option<&Ty> {
    match t.kind() {
        TyKind::Ref(_, t, _) => arg(t, i),
        TyKind::Adt(r) => r.generics.types.get(TypeVarId::new(i)),
        _ => None,
    }
}

/// `Ok(value)`, as a `dest`.
pub(crate) fn ok(l: &Lower, value: Expr, dest: &Ty) -> Expr {
    let (t, _) = result_tys(l, dest);
    Expr::Construct(
        B::Apply("Ok".into(), vec![t]),
        vec![("value".into(), value)],
    )
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let method = |args: &mut Vec<Expr>, name: &str| {
        let rest = args.split_off(1);
        take(args, 0).method(name, rest)
    };
    let class = tys.first().and_then(|t| match l.cx.quiet(|| l.ty(t)) {
        B::Apply(path, _) => Some(path),
        _ => None,
    });
    let is = |name: &str| {
        class
            .as_ref()
            .is_some_and(|c| *c == format!("root.rstd.{name}"))
    };
    let e = match key {
        "Mutex::new" | "RwLock::new" => {
            l.cx.need(Support::Threads);
            let t = l.ty(arg(dest, 0)?);
            rstd(l, "lock", vec![t], std::mem::take(args))
        }
        "Mutex::lock" | "RwLock::write" if is("Lock") => {
            let guard = method(args, "write");
            ok(l, guard, dest)
        }
        "RwLock::read" if is("Lock") => {
            let guard = method(args, "read");
            ok(l, guard, dest)
        }
        "Mutex::into_inner" | "RwLock::into_inner" if is("Lock") => {
            ok(l, take(args, 0).field("value"), dest)
        }
        "Weak::upgrade" if !l.cx.needs_some(arg(dest, 0)?) => {
            let t = l.ty(dest);
            rstd(l, "typed", vec![t], std::mem::take(args))
        }
        _ if is("Guard") && key.ends_with("::deref") => {
            return Some(Mapped::Alias(take(args, 0).field("of").field("value")));
        }
        _ if is("Guard") && key.ends_with("::deref_mut") => {
            let held = take(args, 0).field("of").field("value");
            return Some(Mapped::Place(vec![], held));
        }
        "std::thread::functions::spawn" => {
            l.cx.need(Support::Threads);
            let t = l.ty(arg(dest, 0)?);
            let f = l.called_once(take(args, 0), &tys[0]);
            rstd(l, "thread_spawn", vec![t], vec![f])
        }
        "std::thread::scoped::scope" => {
            l.cx.need(Support::Threads);
            let t = l.ty(dest);
            rstd(l, "thread_scope", vec![t], std::mem::take(args))
        }
        "Scope::spawn" if matches!(l.ty(&tys[0]), B::Named(c) if c == "root.rstd.Scope") => {
            let f = l.called_once(take(args, 1), &tys[1]);
            take(args, 0).method("start", vec![f])
        }
        "JoinHandle::join" | "ScopedJoinHandle::join" if is("JoinHandle") => {
            result_tys(l, dest);
            method(args, "join")
        }
        "std::thread::functions::sleep" => {
            let sleep = Expr::call("baml.sys.sleep", std::mem::take(args));
            return Some(Mapped::Stmts(vec![Stmt::Expr(sleep)]));
        }
        "std::thread::functions::yield_now" => {
            let none = Expr::call("baml.time.Duration.from_nanoseconds", vec![Expr::int(0)]);
            let sleep = Expr::call("baml.sys.sleep", vec![none]);
            return Some(Mapped::Stmts(vec![Stmt::Expr(sleep)]));
        }
        // A task that panics runs no drops, which is where one could ask.
        "std::thread::functions::panicking" => Expr::Lit(crate::ir::Lit::Bool(false)),
        "std::sync::mpsc::channel" => {
            l.cx.need(Support::Threads);
            let TyKind::Adt(pair) = dest.kind() else {
                return None;
            };
            let t = l.ty(arg(pair.generics.types.iter().next()?, 0)?);
            rstd(l, "channel", vec![t], vec![])
        }
        "Clone for Sender::clone" if is("Sender") => method(args, "another"),
        "Sender::send" if is("Sender") => {
            result_tys(l, dest);
            method(args, "send")
        }
        "Receiver::recv" if is("Receiver") => {
            result_tys(l, dest);
            method(args, "recv")
        }
        "Receiver::iter" | "IntoIterator for Receiver::into_iter" if is("Receiver") => {
            method(args, "iter")
        }
        _ => return None,
    };
    Some(Mapped::Expr(e))
}
