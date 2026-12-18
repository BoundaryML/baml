//! tokio's public API mapped to BAML's own tasks, as `std_table` maps std.
//!
//! tokio is never translated, at any depth: its runtime is BAML's scheduler.
//! What of it has an entry here is foreign to the port, as an item of std is,
//! and a call of it is lowered here. The rest of tokio is a leaf: it stays in
//! Rust behind bindings, like any crate the user keeps there. [`maps`] is that
//! one rule, asked before the boundary is sought, and [`call`] reads the same
//! [`TABLE`], so the two cannot disagree.
//!
//! The design, which each kind of entry is a case of:
//!
//! - A future is one value in BAML whatever made it: a `rstd.Future<T>`
//!   (see `futures`), or the `rstd.Task<T>` a `JoinHandle<T>` is, which
//!   `futures::given` turns into one. That holds for an `async` block of
//!   ported code, for a future an entry here gives (`sleep`, `timeout`), and
//!   for one of code that stays in Rust: an `async fn` kept there is bound as
//!   an `async` native function that drives its future to the end on a tokio
//!   runtime of the shim, and its call in BAML is
//!   `rstd.future(() -> { binding(args) })` (see `boundary::Awaited`).
//! - An entry names a callee by its key (see `names`) and says [`How`] the
//!   call lowers. A generic `async` call (`spawn(f)`, `timeout(d, f)`,
//!   `block_on(f)`) is [`How::Support`] or [`How::Run`]: each argument is
//!   lowered by its type alone. A future becomes a `rstd.Future<O>` and a
//!   closure called once a `rstd.Future<R>` that runs it; each such `O` or
//!   `R`, in argument order, is a type argument of the support function. So
//!   `spawn_blocking(f)` and `spawn(f)` are one function of
//!   `support/tokio.baml`, and no entry needs to know where a future is from.
//! - A runtime, its builder and its handles hold nothing ([`How::Empty`],
//!   [`How::Same`]): `block_on` runs the future in the task that calls it.
//!   That is also all `#[tokio::main]` and `#[tokio::test]` expand to.
//!
//! Not built: `select!`. Its expansion polls its branches inside one
//! `poll_fn`, whose closure matches on a tuple of the branches' futures and
//! a mask of those disabled. It is to be recognized by that shape, an
//! `async` block whose only await is of a `poll_fn` whose closure holds the
//! `tokio::macros::support` calls, and lowered to `baml.future.race` over one
//! task per branch, each giving the index of its branch with its output.

use crate::cx::{Cx, Foreign, Support};
use crate::ir::Expr;
use crate::lower::Lower;
use crate::std_table::{Mapped, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{FnPtr, ItemId, Name, PathElem, Ty, TyKind};

/// The one crate besides std whose API the port has a table for.
pub(crate) const CRATE: &str = "tokio";

/// How the call of an entry lowers.
#[derive(Clone, Copy)]
enum How {
    /// It gives its first argument: a step of a builder, a clone of a handle.
    Same,
    /// It gives a value that holds nothing, in an `Ok` where it can fail.
    Empty,
    /// It runs the future that is this argument to its end.
    Run(usize),
    /// A function of `support/tokio.baml`, called with the arguments from
    /// `skip` on, and with the outputs of those that are futures or closures
    /// as its type arguments.
    Support { name: &'static str, skip: usize },
    /// A method of the support class that the first argument is.
    Method(&'static str),
    /// What `std_table` has for the same key: the type is std's in BAML.
    Std,
    /// A `poll` by hand of a future that BAML only awaits.
    Polled,
}

const fn support(name: &'static str, skip: usize) -> How {
    How::Support { name, skip }
}

/// The functions of tokio that BAML has a form for, by their keys.
const TABLE: &[(&str, How)] = &[
    // ---- the runtime ----
    ("Runtime::new", How::Empty),
    ("Builder::new_multi_thread", How::Empty),
    ("Builder::new_current_thread", How::Empty),
    ("Builder::enable_all", How::Same),
    ("Builder::enable_io", How::Same),
    ("Builder::enable_time", How::Same),
    ("Builder::worker_threads", How::Same),
    ("Builder::max_blocking_threads", How::Same),
    ("Builder::thread_stack_size", How::Same),
    ("Builder::thread_keep_alive", How::Same),
    ("Builder::global_queue_interval", How::Same),
    ("Builder::event_interval", How::Same),
    ("Builder::build", How::Empty),
    ("Runtime::handle", How::Same),
    ("Runtime::enter", How::Empty),
    ("Runtime::shutdown_background", How::Empty),
    ("Runtime::shutdown_timeout", How::Empty),
    ("Handle::current", How::Empty),
    ("Handle::try_current", How::Empty),
    ("Handle::enter", How::Empty),
    ("Clone for Handle::clone", How::Same),
    ("Runtime::block_on", How::Run(1)),
    ("Handle::block_on", How::Run(1)),
    // ---- tasks ----
    ("tokio::task::spawn::spawn", support("spawned", 0)),
    (
        "tokio::task::blocking::spawn_blocking",
        support("spawned", 0),
    ),
    ("tokio::task::local::spawn_local", support("spawned", 0)),
    ("Runtime::spawn", support("spawned", 1)),
    ("Runtime::spawn_blocking", support("spawned", 1)),
    ("Handle::spawn", support("spawned", 1)),
    ("Handle::spawn_blocking", support("spawned", 1)),
    ("tokio::task::yield_now::yield_now", support("yield_now", 0)),
    ("JoinHandle::abort", How::Method("abort")),
    ("JoinHandle::is_finished", How::Method("is_finished")),
    ("Future for JoinHandle::poll", How::Polled),
    ("JoinError::is_panic", How::Method("is_panic")),
    ("JoinError::is_cancelled", How::Method("is_cancelled")),
    ("Debug for JoinError::fmt", How::Std),
    ("Display for JoinError::fmt", How::Std),
    // ---- time ----
    ("tokio::time::sleep::sleep", support("sleep", 0)),
    ("tokio::time::sleep::sleep_until", support("sleep_until", 0)),
    ("tokio::time::timeout::timeout", support("timeout", 0)),
    ("tokio::time::timeout::timeout_at", support("timeout_at", 0)),
    ("Future for Sleep::poll", How::Polled),
    ("Future for Timeout::poll", How::Polled),
    ("Debug for Elapsed::fmt", How::Std),
    ("Display for Elapsed::fmt", How::Std),
    ("PartialEq for Elapsed::eq", How::Std),
    ("Instant::now", How::Std),
    ("Instant::elapsed", How::Std),
    ("Instant::duration_since", How::Std),
    ("Instant::checked_duration_since", How::Std),
    ("Instant::saturating_duration_since", How::Std),
    ("Instant::checked_add", How::Std),
    ("Instant::checked_sub", How::Std),
    ("Add for Instant::add", How::Std),
    ("Sub for Instant::sub", How::Std),
    ("Clone for Instant::clone", How::Std),
    ("PartialEq for Instant::eq", How::Std),
    ("PartialOrd for Instant::partial_cmp", How::Std),
    ("Ord for Instant::cmp", How::Std),
    ("Instant::from_std", How::Same),
    ("Instant::into_std", How::Same),
];

/// What a type of tokio is in BAML, when the table maps it.
pub(crate) fn ty(key: &str) -> Option<Foreign> {
    Some(match key {
        "tokio::runtime::runtime::Runtime"
        | "tokio::runtime::builder::Builder"
        | "tokio::runtime::handle::Handle"
        | "tokio::runtime::handle::EnterGuard" => Foreign::Is(B::Null),
        "tokio::runtime::task::join::JoinHandle" => Foreign::Tokio("Task"),
        "tokio::runtime::task::error::JoinError" => Foreign::Tokio("JoinError"),
        "tokio::time::error::Elapsed" => Foreign::Tokio("Elapsed"),
        "tokio::time::instant::Instant" => Foreign::Is(B::Named("baml.time.Instant".into())),
        // Futures, which `Cx::future` gives the type of.
        "tokio::time::sleep::Sleep" | "tokio::time::timeout::Timeout" => Foreign::Future("Future"),
        _ => return None,
    })
}

/// Whether the future type `key` is a `rstd.Task`, and no `rstd.Future`.
pub(crate) fn is_task(key: &str) -> bool {
    matches!(ty(key), Some(Foreign::Tokio("Task")))
}

fn in_tokio(name: &Name) -> bool {
    matches!(name.first(), Some(PathElem::Ident(krate, _)) if krate.as_str() == CRATE)
}

fn entry(key: &str) -> Option<How> {
    TABLE.iter().find(|(k, _)| *k == key).map(|(_, how)| *how)
}

/// Whether `id` is an item of tokio that BAML has a form for: such an item
/// is foreign, as one of std is. Any other item of tokio is a leaf's.
pub(crate) fn maps(cx: &Cx, id: ItemId) -> bool {
    let name = cx.k.item_name(id);
    if !in_tokio(name) {
        return false;
    }
    // What a function with an entry declares is of that entry: the future
    // an `async fn` gives is a type of its own, with an impl of `Future`.
    let mut outer = std::iter::successors(name.parent(), |n| n.parent());
    if outer.any(|n| entry(&crate::names::name_key(cx, n)).is_some()) {
        return true;
    }
    let mapped = |f| entry(&crate::names::fn_key(cx, f)).is_some();
    match id {
        ItemId::Fun(f) => mapped(f),
        ItemId::Type(_) => ty(&cx.item_key(id)).is_some(),
        ItemId::TraitImpl(i) => {
            let methods = cx.k.trait_impls.get(i).into_iter();
            let mut methods = methods.flat_map(|i| i.methods.iter());
            methods.any(|m| mapped(m.skip_binder.id))
        }
        _ => false,
    }
}

/// The call of `f`, a function of tokio with an entry.
pub(crate) fn call(
    l: &mut Lower,
    f: &FnPtr,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let id = crate::names::callee(l.cx, f)?;
    if !in_tokio(l.cx.k.item_name(id)) {
        return None;
    }
    let e = match entry(key)? {
        How::Same => return Some(Mapped::Alias(take(args, 0))),
        How::Empty => match dest.kind() {
            TyKind::Adt(r) if l.cx.adt(r) == crate::cx::Adt::Result => {
                crate::threads::ok(l, Expr::null(), dest)
            }
            _ => Expr::null(),
        },
        How::Run(at) => match l.cx.future(&tys[at], l.g) {
            Some(held) => crate::futures::run(l, take(args, at), held),
            None => l.cx.hole(format!("{key} of no future")),
        },
        How::Support { name, skip } => {
            l.cx.need(Support::Tokio);
            let mut outputs = vec![];
            let mut given = vec![];
            for (x, t) in args.drain(..).zip(tys).skip(skip) {
                let Some((x, output)) = future(l, x, t) else {
                    let hole =
                        l.cx.hole(format!("{key} of a closure BAML has no type for"));
                    return Some(Mapped::Expr(hole));
                };
                outputs.extend(output);
                given.push(x);
            }
            rstd(l, name, outputs, given)
        }
        How::Method(name) => {
            let rest = args.split_off(1);
            take(args, 0).method(name, rest)
        }
        How::Std => {
            let args = std::mem::take(args);
            return Some(crate::std_table::call(l, key, args, tys, dest, &[]));
        }
        How::Polled => l.cx.hole(format!("{key} by hand")),
    };
    Some(Mapped::Expr(e))
}

/// The argument `x` of type `t` as a support function takes it: a future or
/// a closure called once as a `rstd.Future`, with its output, and any other
/// as it is. `None` when BAML has no form for a future it is.
fn future(l: &mut Lower, x: Expr, t: &Ty) -> Option<(Expr, Option<B>)> {
    if let Some(held) = l.cx.future(t, l.g) {
        let x = crate::futures::given(l, x, &held);
        return Some((x, Some(held.output())));
    }
    let is_closure = matches!(l.cx.adt_of(t), Some((crate::cx::Adt::Closure, _)));
    if !is_closure && !matches!(t.kind(), TyKind::FnDef(_)) {
        return Some((x, None));
    }
    let output = l.cx.closure_output(t, l.g)?;
    let whole = l.called_once(x, t);
    Some((
        rstd(l, "future", vec![output.clone()], vec![whole]),
        Some(output),
    ))
}
