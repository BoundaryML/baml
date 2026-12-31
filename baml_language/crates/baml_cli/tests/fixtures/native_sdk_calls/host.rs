//! Every call feature of the native back end against a real library:
//! callbacks (sync and async, in tasks, after the call returned, re-entrant,
//! failing, cancelled), function values, handles, methods, host values,
//! unions that name their member, deadlines, panics, and the counts at the
//! end. One `label: ok` line per check; `label: FAIL ...` otherwise.
#![allow(clippy::print_stdout, clippy::unwrap_used)]

use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc, Barrier, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use baml_sdk::{baml::time::Duration as BamlDuration, baml_bridge as rt, *};
// The SDK has a root `Into` trait (the BAML interface): std's stays the
// one `.into()` means.
#[allow(unused_imports)]
use std::convert::Into;

static FAILED: AtomicUsize = AtomicUsize::new(0);

fn check(label: &str, ok: bool, detail: impl std::fmt::Debug) {
    if ok {
        println!("{label}: ok");
    } else {
        FAILED.fetch_add(1, Ordering::Relaxed);
        println!("{label}: FAIL {detail:?}");
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ValueError(String);
impl std::fmt::Display for ValueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for ValueError {}

fn stats() -> rt::serde_json::Value {
    rt::serde_json::from_str(&library_handle().unwrap().stats()).unwrap()
}

/// A deadline's error: today's Cancelled panic and message.
fn is_deadline<E: std::fmt::Debug, T: std::fmt::Debug>(r: &Result<T, rt::Error<E>>) -> bool {
    matches!(r, Err(rt::Error::Panic { class_name, message, .. })
        if class_name.as_deref() == Some("baml.panics.Cancelled") && message == "operation cancelled")
}

fn panic_class<E: std::fmt::Debug, T: std::fmt::Debug>(
    r: &Result<T, rt::Error<E>>,
) -> Option<String> {
    match r {
        Err(rt::Error::Panic { class_name, .. }) => class_name.clone(),
        _ => None,
    }
}

/// Waits (up to `secs`) until `done` holds.
fn wait_until(secs: u64, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        let _ = futures::executor::block_on(collect());
        std::thread::sleep(Duration::from_millis(20));
    }
    done()
}

fn sync_cases() {
    check(
        "sync callback",
        futures::executor::block_on(apply(|x: i64| x * 2, 21)).ok() == Some(42),
        (),
    );
    check(
        "sync string callback",
        futures::executor::block_on(apply_str(|x: i64| format!("got {x}"), 5))
            .ok()
            .as_deref()
            == Some("got 5"),
        (),
    );
    check(
        "two-argument callback",
        futures::executor::block_on(apply_two(|x: i64, s: String| format!("{s}:{x}"), 7, "n"))
            .ok()
            .as_deref()
            == Some("n:7"),
        (),
    );
    let older = futures::executor::block_on(apply_person(
        |p: Person| {
            p.set_age(p.age().unwrap() + 1).unwrap();
            p
        },
        &Person::new("Ada", 36).unwrap(),
    ));
    check(
        "class callback",
        older
            .as_ref()
            .is_ok_and(|p| p.age().ok() == Some(37) && p.name().ok().as_deref() == Some("Ada")),
        &older,
    );
    check(
        "enum callback",
        futures::executor::block_on(apply_mood(
            |m: Mood| {
                if m == Mood::Happy {
                    Mood::Sad
                } else {
                    Mood::Happy
                }
            },
            Mood::Happy,
        ))
        .ok()
            == Some(Mood::Sad),
        (),
    );
    let flip = |v: IntOrString| match v {
        IntOrString::Int(i) => IntOrString::String(i.to_string()),
        IntOrString::String(s) => IntOrString::Int(s.len() as i64),
    };
    check(
        "union callback",
        futures::executor::block_on(apply_union(flip, 12)).ok() == Some(IntOrString::String("12".into()))
            && futures::executor::block_on(apply_union(flip, "abc".to_string())).ok() == Some(IntOrString::Int(3)),
        (),
    );
    let counts = futures::executor::block_on(apply_lists(
        |xs: ListRef<i64>| {
            let n = xs.len().unwrap();
            let elems = xs.slice(0, n).unwrap();
            let sum: i64 = elems.iter().sum();
            MapRef::<String, i64>::new([("n", n as i64), ("sum", sum)]).unwrap()
        },
        &ListRef::<i64>::new([1, 2, 3]).unwrap(),
    ));
    check(
        "list and map callback",
        counts
            .as_ref()
            .is_ok_and(|m| m.get("n").ok() == Some(Some(3)) && m.get("sum").ok() == Some(Some(6))),
        &counts,
    );
    check(
        "optional callback",
        futures::executor::block_on(apply_opt(|x: Option<i64>| x.map(|v| v.to_string()), None)).ok() == Some(None)
            && futures::executor::block_on(apply_opt(|x: Option<i64>| x.map(|v| v.to_string()), Some(4))).ok()
                == Some(Some("4".into())),
        (),
    );
    let seen = Arc::new(AtomicUsize::new(0));
    let s2 = Arc::clone(&seen);
    check(
        "void callback",
        futures::executor::block_on(apply_void(
            move |x: i64| {
                s2.fetch_add(x as usize, Ordering::SeqCst);
            },
            9,
        ))
        .ok()
            == Some(9)
            && seen.load(Ordering::SeqCst) == 9,
        (),
    );
    check(
        "throws-never callback",
        futures::executor::block_on(apply_never(|x: i64| x + 1, 1)).ok() == Some(2),
        (),
    );
    check(
        "1000 callbacks in one call",
        futures::executor::block_on(call_many(|i: i64| i, 1000)).ok() == Some(499_500),
        (),
    );
    check(
        "callback from a spawned task",
        futures::executor::block_on(call_in_task(|x: i64| x * 3, 5)).ok() == Some(15),
        (),
    );
    // A coroutine closure on the sync path runs on the calling thread.
    check(
        "async closure on the sync path",
        futures::executor::block_on(apply(|x: i64| async move { x + 100 }, 1)).ok() == Some(101),
        (),
    );
    // Re-entry: the callback calls BAML again, 40 deep.
    fn deep(n: i64) -> std::pin::Pin<Box<dyn std::future::Future<Output = i64> + Send>> {
        Box::pin(async move {
            if n == 0 {
                return 0;
            }
            apply(|x: i64| async move { deep(x - 1).await + 1 }, n)
                .await
                .unwrap()
        })
    }
    check(
        "re-entrant async 40 deep",
        futures::executor::block_on(deep(40)) == 40,
        (),
    );

    // The call returned; the task it left runs the callback later.
    let fired = Arc::new(AtomicBool::new(false));
    let f2 = Arc::clone(&fired);
    let r = futures::executor::block_on(call_later(
        move |ms: i64| {
            f2.store(true, Ordering::SeqCst);
            ms
        },
        30,
    ));
    check(
        "callback after the call returned",
        r.ok() == Some(0) && wait_until(10, || fired.load(Ordering::SeqCst)),
        (),
    );
}

fn error_cases() {
    // A typed throw: the declared error class, as BAML sees it.
    let r = futures::executor::block_on(call_typed(
        |_x: i64| -> Result<i64, MyError> { Err(MyError::new(7, "bad").unwrap()) },
        1,
    ));
    check(
        "typed throw",
        matches!(&r, Err(rt::Error::Thrown { value, .. }) if value.code().ok() == Some(7)),
        &r,
    );
    check(
        "BAML catches the typed throw",
        futures::executor::block_on(call_catch(
            |x: i64| -> Result<i64, MyError> { Err(MyError::new(x, "m").unwrap()) },
            9,
        ))
        .ok()
        .as_deref()
            == Some("caught 9"),
        (),
    );
    // A host error: BAML catches it as HostCallable.
    let r = futures::executor::block_on(call_catch_host(
        |_x: i64| -> Result<i64, ValueError> { Err(ValueError("boom".into())) },
        1,
    ));
    let want = format!("caught {}: boom", std::any::type_name::<ValueError>());
    check(
        "BAML catches a host error as HostCallable",
        r.as_deref().ok() == Some(want.as_str()),
        &r,
    );
    // Uncaught, the caller gets its own error back.
    let raised = ValueError("mine".into());
    let raised2 = raised.clone();
    let r = futures::executor::block_on(pass_host_error(
        move |_x: i64| -> Result<i64, ValueError> { Err(raised2.clone()) },
        1,
    ));
    check(
        "host error comes back as the same error",
        matches!(&r, Err(rt::Error::Thrown { value, .. })
            if value.downcast_ref::<ValueError>() == Some(&raised) && value.message == "mine"),
        &r,
    );
    // A callback written without `throws`: the closure decides the error.
    let r = futures::executor::block_on(rethrow(
        |_x: i64| -> Result<i64, MyError> { Err(MyError::new(3, "x").unwrap()) },
        1,
    ));
    check(
        "effect throws a class",
        matches!(&r, Err(rt::Error::Thrown { value, .. }) if value.code().ok() == Some(3)),
        &r,
    );
    let r = futures::executor::block_on(rethrow(
        |_x: i64| -> Result<i64, ValueError> { Err(ValueError("v".into())) },
        1,
    ));
    check(
        "effect throws a host error",
        matches!(&r, Err(rt::Error::Thrown { value, .. }) if value.downcast_ref::<ValueError>().is_some()),
        &r,
    );
    let r = futures::executor::block_on(rethrow(|x: i64| x + 1, 1));
    check("effect infallible", r.ok() == Some(2), ());
    // A thrown value holding a handle: the typed error keeps it when the
    // dynamic copy is dropped, and the other way round.
    let kept = match futures::executor::block_on(throw_hasher("a".to_string())) {
        Err(rt::Error::Thrown { value, thrown, .. }) => {
            drop(thrown);
            Some(value)
        }
        _ => None,
    };
    let fed_a = futures::executor::block_on(make_hasher())
        .and_then(|fresh| futures::executor::block_on(hash_after(&fresh, "ab".to_string())))
        .ok();
    check(
        "thrown handle kept by the typed error",
        kept.as_ref()
            .is_some_and(|v| {
                v.h()
                    .ok()
                    .and_then(|h| futures::executor::block_on(hash_after(&h, "b".to_string())).ok())
                    == fed_a
            }),
        kept.is_some(),
    );
    let before = stats()["handles"].as_i64();
    let kept = match futures::executor::block_on(throw_hasher("c".to_string())) {
        Err(rt::Error::Thrown { value, thrown, .. }) => {
            drop(value);
            Some(thrown)
        }
        _ => None,
    };
    let held = stats()["handles"].as_i64();
    drop(kept);
    let after = stats()["handles"].as_i64();
    check(
        "thrown handle kept by the dynamic copy",
        held.zip(before).is_some_and(|(h, b)| h >= b + 1) && after == before,
        (before, held, after),
    );
    // A callback that panics: `SdkPanic`, as today's back end.
    let r = futures::executor::block_on(apply(|_x: i64| -> i64 { panic!("callback panicked") }, 1));
    check(
        "panicking callback",
        panic_class(&r).as_deref() == Some("baml.panics.SdkPanic")
            && matches!(&r, Err(rt::Error::Panic { message, .. })
                if message.ends_with("host callable panicked during invocation: panicked with message \"callback panicked\"")),
        &r,
    );
    let r = futures::executor::block_on(apply(
        |x: i64| async move {
            if x > 0 {
                panic!("future panicked");
            }
            x
        },
        1,
    ));
    check(
        "panicking callback future",
        panic_class(&r).as_deref() == Some("baml.panics.SdkPanic"),
        &r,
    );
    // A runtime panic keeps its class, and its message is today's.
    let r = futures::executor::block_on(divide(1, 0));
    check(
        "panic with a class",
        panic_class(&r).as_deref() == Some("baml.panics.DivisionByZero")
            && matches!(&r, Err(rt::Error::Panic { message, .. }) if message == "<baml.panics.DivisionByZero>"),
        &r,
    );
    // An index out of range and a missing map key are panics of their
    // `baml.panics` classes, with their fields, as today.
    let r = futures::executor::block_on(index_of(&ListRef::<i64>::new([1, 2]).unwrap(), 5));
    check(
        "index out of range is a panic with a class",
        panic_class(&r).as_deref() == Some("baml.panics.IndexOutOfBounds")
            && matches!(&r, Err(rt::Error::Panic { message, thrown, .. })
            if message == "<baml.panics.IndexOutOfBounds>"
                && *thrown.value() == rt::Value::Instance {
                    class: "baml.panics.IndexOutOfBounds".into(),
                    fields: vec![("index".into(), rt::Value::Int(5)), ("length".into(), rt::Value::Int(2))],
                }),
        &r,
    );
    let r = futures::executor::block_on(value_at(&MapRef::<String, i64>::empty().unwrap(), "zz"));
    check(
        "missing map key is a panic with a class",
        panic_class(&r).as_deref() == Some("baml.panics.MapKeyNotFound")
            && matches!(&r, Err(rt::Error::Panic { message, thrown, .. })
            if message == "<baml.panics.MapKeyNotFound>"
                && *thrown.value() == rt::Value::Instance {
                    class: "baml.panics.MapKeyNotFound".into(),
                    fields: vec![("key".into(), rt::Value::String("zz".into()))],
                }),
        &r,
    );
    // A class of the program's own thrown through a callback where it is
    // not declared: named as today, under `user.`.
    let r = futures::executor::block_on(nested_divide(
        |x: i64| async move {
            call_typed(
                |y: i64| -> Result<i64, MyError> { Err(MyError::new(y, "inner").unwrap()) },
                x,
            )
            .await
        },
        4,
    ));
    check(
        "undeclared class keeps its qualified name",
        matches!(&r, Err(rt::Error::Runtime { class_name, message, .. })
            if class_name.as_deref() == Some("user.MyError") && message == "inner"),
        &r,
    );
    // A nested call's deadline passed through: the Cancelled panic, as today.
    let r = futures::executor::block_on(nested_divide(
        |x: i64| async move { nap_with_options(x, BamlOptions::new().timeout_ms(10)).await },
        2000,
    ));
    check(
        "nested deadline leaves the call as Cancelled",
        is_deadline(&r),
        &r,
    );
    // A BAML panic in a nested call, forwarded by the callback, stays a
    // panic (reply status 3).
    let r = futures::executor::block_on(nested_divide(
        |x: i64| async move { divide(x, 0).await },
        1,
    ));
    check(
        "nested panic leaves the call as that panic",
        panic_class(&r).as_deref() == Some("baml.panics.DivisionByZero"),
        &r,
    );
}

fn ab(e: ErrAOrErrB) -> ErrAOrErrB {
    match e {
        ErrAOrErrB::ErrA(a) => ErrAOrErrB::ErrA(a),
        ErrAOrErrB::ErrB(b) => ErrAOrErrB::ErrB(b),
    }
}

fn num(e: FloatOrInt) -> FloatOrInt {
    match e {
        FloatOrInt::Int(i) => FloatOrInt::Int(i),
        FloatOrInt::Float(f) => FloatOrInt::Float(f),
    }
}

fn thrown<E: std::fmt::Debug>(r: Result<i64, rt::Error<E>>) -> Result<i64, E> {
    match r {
        Ok(v) => Ok(v),
        Err(rt::Error::Thrown { value, .. }) => Err(*value),
        Err(e) => panic!("not a throw: {e:?}"),
    }
}

/// An error from a nested call (`inner_*` throws `ErrB | ErrA`, `int |
/// float`) let through a callback whose declared throws lists the members
/// in the other order, has one member, is another union, is the caller's
/// effect, or is `HostCallable`: BAML catches the member it was.
fn forward_cases() {
    for (w, want_ab, want_num) in [(0, "ErrA 11", "int 7"), (1, "ErrB bee", "float 2.5")] {
        let r = futures::executor::block_on(outer_ab(
            |x: i64| async move { thrown(inner_ab(x).await).map_err(ab) },
            w,
        ));
        check(
            &format!("forwarded union, other order, {want_ab}"),
            r.as_deref().ok() == Some(want_ab),
            &r,
        );
        let r = futures::executor::block_on(outer_num(
            |x: i64| async move { thrown(inner_num(x).await).map_err(num) },
            w,
        ));
        check(
            &format!("forwarded int | float as float | int, {want_num}"),
            r.as_deref().ok() == Some(want_num),
            &r,
        );
        let r =
            futures::executor::block_on(outer_any(|x: i64| async move { inner_ab(x).await }, w));
        check(
            &format!("forwarded Error at an effect site, {want_ab}"),
            r.as_deref().ok() == Some(want_ab),
            &r,
        );
        let r =
            futures::executor::block_on(outer_any(|x: i64| async move { inner_num(x).await }, w));
        check(
            &format!("forwarded Error at an effect site, {want_num}"),
            r.as_deref().ok() == Some(want_num),
            &r,
        );
        let r =
            futures::executor::block_on(outer_host(|x: i64| async move { inner_ab(x).await }, w));
        check(
            &format!("forwarded throw outside a HostCallable site is a contract violation (w={w})"),
            panic_class(&r).as_deref() == Some("baml.panics.HostContractViolation"),
            &r,
        );
    }
    let r = futures::executor::block_on(outer_a(
        |x: i64| async move {
            match thrown(inner_ab(x).await) {
                Ok(v) => Ok(v),
                Err(ErrAOrErrB::ErrA(a)) => Err(a),
                Err(other) => panic!("{other:?}"),
            }
        },
        0,
    ));
    check(
        "forwarded member at a one-member site",
        r.as_deref().ok() == Some("ErrA 11"),
        &r,
    );
    let r = futures::executor::block_on(outer_ac(
        |x: i64| async move {
            match thrown(inner_ab(x).await) {
                Ok(v) => Ok(v),
                Err(ErrAOrErrB::ErrA(a)) => Err(ErrAOrErrC::ErrA(a)),
                Err(other) => panic!("{other:?}"),
            }
        },
        0,
    ));
    check(
        "forwarded member at another union's site",
        r.as_deref().ok() == Some("ErrA 11"),
        &r,
    );
}

fn function_value_cases() {
    let add = futures::executor::block_on(make_adder(10)).unwrap();
    check(
        "function value sync",
        add.call_sync((5,)).ok() == Some(15),
        (),
    );
    check(
        "function value reused",
        add.call_sync((7,)).ok() == Some(17),
        (),
    );
    let greet = futures::executor::block_on(make_greeter("hi")).unwrap();
    check(
        "function value two args",
        greet.call_sync(("Ada".into(), 2)).ok().as_deref() == Some("hi Ada;hi Ada;"),
        (),
    );
    check(
        "function value sent back",
        futures::executor::block_on(use_adder(add.clone(), 1)).ok() == Some(11),
        (),
    );
    let napper = futures::executor::block_on(make_napper()).unwrap();
    let r = napper.call_sync_with_options((2000,), BamlOptions::new().timeout_ms(50));
    check("function value with a deadline", is_deadline(&r), &r);
}

fn handle_cases() {
    let d = futures::executor::block_on(make_duration(5)).unwrap();
    check(
        "handle sent back",
        futures::executor::block_on(nap_for(&d)).ok().as_deref() == Some("slept"),
        (),
    );
    check(
        "handle read",
        futures::executor::block_on(duration_ms(&d)).ok() == Some(5.into()),
        (),
    );
    // Handles inside function types: a callback gets one, and returns one.
    let r = futures::executor::block_on(apply_duration(
        |d: BamlDuration, k: i64| async move {
            let ms: i64 = duration_ms(&d).await.unwrap().try_into().unwrap();
            ms * 1000 + k
        },
        8,
    ));
    check(
        "callback gets a handle then an int",
        r.ok() == Some(8009),
        (),
    );
    let r = futures::executor::block_on(make_duration_cb(
        |ms: i64| async move { make_duration(ms * 2).await.unwrap() },
        21,
    ));
    check("callback returns a handle", r.ok() == Some(42.into()), ());
    let stretch = futures::executor::block_on(make_stretcher()).unwrap();
    let r = stretch.call_sync((d.clone(), 3));
    check(
        "function value takes and returns a handle",
        r.as_ref()
            .is_ok_and(|d| futures::executor::block_on(duration_ms(d)).ok() == Some(8.into())),
        &r,
    );
    // A function value holding a host function.
    let h = futures::executor::block_on(make_holder(|x: i64| x * 100)).unwrap();
    let r = h.call_sync((3,));
    check(
        "function value holding a callback",
        r.as_ref().ok() == Some(&300),
        &r,
    );
    identity_cases();
    function_field_cases();
    interface_method_cases();
}

/// Methods of interface implementations, plain where BAML's `obj.method()`
/// reaches them (`review/interface-methods.md`).
fn interface_method_cases() {
    let dog = futures::executor::block_on(make_dog("rex".to_string())).unwrap();
    let own = futures::executor::block_on(dog.speak());
    check(
        "interface methods: the own method keeps the plain name",
        own.as_deref().ok() == Some("own rex"),
        &own,
    );
    let greet = futures::executor::block_on(dog.greet("ann".to_string()));
    check(
        "interface methods: a default method is plain",
        greet.as_deref().is_ok_and(|g| g.starts_with("hello ann")),
        &greet,
    );
    let cyborg = futures::executor::block_on(make_cyborg(7)).unwrap();
    let greet = futures::executor::block_on(cyborg.greet("bo".to_string()));
    check(
        "interface methods: an implementation's own method is plain",
        greet.as_deref().ok() == Some("cyborg greets bo"),
        &greet,
    );
    let crate_ = futures::executor::block_on(make_crate_int(5)).unwrap();
    let into = futures::executor::block_on((&crate_).into());
    check(
        "interface methods: a generic implementor's method",
        into.as_ref().ok() == Some(&5),
        &into,
    );
    // Through the interface's trait (BAML's `upcast<I>()`): every method,
    // with the interface's signature.
    let views = (
        futures::executor::block_on(Animal::speak(&dog)),
        futures::executor::block_on(Animal::speak(&cyborg)),
        futures::executor::block_on(Robot::speak(&cyborg)),
        futures::executor::block_on(Animal::speak(&crate_)),
    );
    check(
        "interface methods: trait views where the plain name is the own method or ambiguous",
        views.0.as_deref().ok() == Some("woof rex")
            && views.1.as_deref().ok() == Some("animal 7")
            && views.2.as_deref().ok() == Some("beep 7")
            && views.3.as_deref().ok() == Some("crate"),
        &views,
    );
    let num = futures::executor::block_on(make_num(5)).unwrap();
    let intos = (
        futures::executor::block_on(<Num as baml_sdk::Into<String>>::into(&num)),
        futures::executor::block_on(<Num as baml_sdk::Into<i64>>::into(&num)),
    );
    check(
        "interface methods: one interface at two arguments, through both traits",
        intos.0.as_deref().ok() == Some("n=5") && intos.1.as_ref().ok() == Some(&50),
        &intos,
    );
    // Host code over the trait: one generic function, two implementors.
    fn speak_twice<A: Animal>(a: &A) -> Option<String> {
        let one = futures::executor::block_on(a.speak()).ok()?;
        Some(format!("{one}/{}", futures::executor::block_on(a.greet("z".to_string())).ok()?))
    }
    let generic = (speak_twice(&cyborg), speak_twice(&crate_));
    check(
        "interface methods: a generic host function over Animal",
        generic.0.as_deref() == Some("animal 7/cyborg greets z")
            && generic.1.as_deref().is_some_and(|g| g.starts_with("crate/hello z")),
        &generic,
    );
    // csv.Reader is an Iterator: `next()` from the host.
    let reader = futures::executor::block_on(csv_reader("a,b\n1,2\n".to_string())).unwrap();
    let first = futures::executor::block_on(reader.next());
    let second = futures::executor::block_on(reader.next());
    check(
        "interface methods: csv.Reader.next yields its record, then Done",
        format!("{first:?}").contains("Record") && format!("{second:?}").contains("Done"),
        (&first, &second),
    );
    // TcpStream: `write` (Write's default) and `read` (Read), plain.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let echo = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        let (mut socket, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4];
        socket.read_exact(&mut buf).unwrap();
        socket.write_all(&buf).unwrap();
    });
    let stream = futures::executor::block_on(tcp_open(addr)).unwrap();
    let wrote = futures::executor::block_on(stream.write("ping".to_string()));
    let read = futures::executor::block_on(stream.read(4));
    echo.join().unwrap();
    check(
        "interface methods: TcpStream.write and read",
        wrote.as_ref().ok() == Some(&4) && read.as_ref().ok() == Some(&Some(b"ping".to_vec())),
        (&wrote, &read),
    );
}

/// Function-typed fields of a class that crosses by its fields: each is a
/// `BamlFunction` handle, called from Rust and sent back as itself.
fn function_field_cases() {
    // A function value inside a value is issued under the field's declared
    // type: the host calls it, and sends the instance back.
    let c = futures::executor::block_on(make_callbacks(3, true)).unwrap();
    let scaled = c.scale().unwrap().call_sync((7,));
    check(
        "a function field called from Rust",
        c.label().ok().as_deref() == Some("times 3") && scaled.as_ref().ok() == Some(&21),
        &scaled,
    );
    let described = c.describe().unwrap().as_ref().map(|f| f.call_sync((5,)));
    check(
        "an optional function field called from Rust",
        matches!(&described, Some(Ok(s)) if s == "x=5"),
        &described,
    );
    let back = futures::executor::block_on(use_callbacks(&c, 4));
    check("a class with function fields sent back", back.as_ref().ok() == Some(&12), &back);
    let without = futures::executor::block_on(make_callbacks(2, false)).unwrap();
    check(
        "an absent optional function field",
        without.describe().unwrap().is_none()
            && futures::executor::block_on(use_callbacks(&without, 5)).ok() == Some(10),
        &without,
    );
    // A class the host builds with its own closure: BAML calls it.
    let host_made = Callbacks::new("host", rt::BamlFunction::host(|x: i64| x * 10), None).unwrap();
    let r = futures::executor::block_on(use_callbacks(&host_made, 5));
    check("a host closure inside a class, called by BAML", r.as_ref().ok() == Some(&50), &r);
    drop((c, without, host_made));
    // A csv.Reader made with an `on_skip` host closure, used afterwards:
    // the ragged record is skipped and the closure sees its error.
    let skips = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = std::sync::Arc::clone(&skips);
    let options = baml::csv::ReaderOptions::new(
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        Some(baml::csv::SkipOrThrow::Skip),
        Some(rt::BamlFunction::host(move |_e: baml::csv::Error| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        })),
        None,
        None,
    )
    .unwrap();
    let reader = futures::executor::block_on(csv_reader_with("a,b\n1,2\n3\n4,5\n".to_string(), &options)).unwrap();
    let rows: Vec<String> = (0..3).map(|_| format!("{:?}", futures::executor::block_on(reader.next()))).collect();
    check(
        "csv.Reader with an on_skip closure skips the ragged record and reports it",
        rows[0].contains("Record")
            && rows[1].contains("Record")
            && rows[2].contains("Done")
            && skips.load(std::sync::atomic::Ordering::SeqCst) == 1,
        (&rows, skips.load(std::sync::atomic::Ordering::SeqCst)),
    );
    let first_skipped = futures::executor::block_on(reader.skipped());
    let first_count = futures::executor::block_on(reader.skipped_count());
    // `baml.csv.Reader` crosses by its fields, `_on_skip` (an optional
    // function) included, and its methods (including `rust function`s) work natively.
    let reader = futures::executor::block_on(csv_reader("a,b\n1,2\n".to_string())).unwrap();
    let headers = futures::executor::block_on(reader.headers());
    check(
        "csv.Reader.headers",
        matches!(&headers, Ok(Some(h)) if h.slice(0, 10).ok().as_deref() == Some(&["a".to_string(), "b".to_string()])),
        &headers,
    );
    let skipped = futures::executor::block_on(reader.skipped());
    check(
        "csv.Reader.skipped (a rust function)",
        first_skipped.as_ref().is_ok_and(|v| v.len().ok() == Some(1))
            && skipped.as_ref().is_ok_and(|v| v.len().ok() == Some(0)),
        (&first_skipped, &skipped),
    );
    let count = futures::executor::block_on(reader.skipped_count());
    check(
        "csv.Reader.skipped_count (a rust function)",
        first_count.as_ref().ok() == Some(&1) && count.as_ref().ok() == Some(&0),
        (&first_count, &count),
    );
}

/// One BAML object is one reference on the host: every crossing of it
/// carries the same handle id while the host holds it, two references are
/// equal exactly when they are one object, they hash alike, and each one
/// received is one count the library gets back once.
fn identity_cases() {
    let h = futures::executor::block_on(make_hasher()).unwrap();
    let back = futures::executor::block_on(same_hasher(&h)).unwrap();
    check("identity: an object passed back is equal", back == h, (&back, &h));
    let set: std::collections::HashSet<baml::hash::DefaultHasher> =
        [h.clone(), back.clone()].into_iter().collect();
    check("identity: one object hashes alike", set.len() == 1, set.len());
    let other = futures::executor::block_on(make_hasher()).unwrap();
    check("identity: two objects are two references", other != h, (&other, &h));
    // The same object crossing ten more times is one handle in the library;
    // each reference received gives its count back when dropped.
    let before = stats()["handles"].as_i64();
    let copies: Vec<_> = (0..10).map(|_| futures::executor::block_on(same_hasher(&h)).unwrap()).collect();
    let held = stats()["handles"].as_i64();
    let all_equal = copies.iter().all(|c| *c == h);
    drop(copies);
    let after = stats()["handles"].as_i64();
    check(
        "identity: one object crossing again is one handle, counted per reference",
        all_equal && held == before && after == before,
        (before, held, after),
    );
    // A late callback handed one object 50 times: every reference is equal,
    // and dropping them all gives every count back.
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_in = std::sync::Arc::clone(&seen);
    let sink = futures::executor::block_on(make_hasher_sink(move |x: baml::hash::DefaultHasher| -> i64 {
        seen_in.lock().unwrap().push(x);
        1
    }))
    .unwrap();
    let before = stats()["handles"].as_i64();
    let r = sink.call_sync((h.clone(), 50));
    let received = std::mem::take(&mut *seen.lock().unwrap());
    let equal = received.len() == 50 && received.iter().all(|x| *x == h);
    drop(received);
    let after = stats()["handles"].as_i64();
    check(
        "identity: a late callback's 50 references to one object, all given back",
        r.as_ref().ok() == Some(&50) && equal && after == before,
        (&r, before, after),
    );
    drop(sink);
    // Soak: 2,000 objects, each crossing four times, all dropped.
    let before = stats()["handles"].as_i64();
    for _ in 0..2_000 {
        let fresh = futures::executor::block_on(make_hasher()).unwrap();
        let a = futures::executor::block_on(same_hasher(&fresh)).unwrap();
        let b = futures::executor::block_on(same_hasher(&a)).unwrap();
        let c = futures::executor::block_on(same_hasher(&b)).unwrap();
        assert!(a == fresh && b == fresh && c == fresh);
    }
    let after = stats()["handles"].as_i64();
    check("identity: soak leaves no handle behind", after == before, (before, after));
    drop((h, back, other));
}

fn method_cases() {
    let c = futures::executor::block_on(Counter::zero()).unwrap();
    check("static method", c.n().ok() == Some(0), &c);
    let c = futures::executor::block_on(c.bump(5)).unwrap();
    check("instance method", c.n().ok() == Some(5), &c);
    check(
        "instance method with a callback",
        futures::executor::block_on(c.visit(|n: i64| n * 2)).ok() == Some(10),
        (),
    );
}

fn host_value_cases() {
    let v = rt::HostValue::new(String::from("mine"));
    let back = futures::executor::block_on(echo_host_value(v.clone())).unwrap();
    check(
        "host value round trip",
        back == v && back.downcast_ref::<String>().map(String::as_str) == Some("mine"),
        (),
    );
    let both = futures::executor::block_on(twice_host_value(v.clone())).unwrap();
    check(
        "host values in a list",
        both.len().ok() == Some(2) && both.slice(0, 2).unwrap().iter().all(|x| *x == v),
        (),
    );
    let r = futures::executor::block_on(host_value_through_callback(|x: rt::HostValue| x, v.clone()));
    check(
        "host value through a callback",
        r.ok() == Some(v.clone()),
        (),
    );
    futures::executor::block_on(collect()).unwrap();
    check(
        "host value after a collection",
        futures::executor::block_on(echo_host_value(back.clone())).ok() == Some(v),
        (),
    );
}

/// `json` (`baml_bridge::Json`, `serde_json::Value`) in every position,
/// with today's integer rules (an `i64` is an `int`, a wider `u64` a
/// `bigint`, an integral float stays a float).
fn json_cases() {
    use rt::serde_json::json;
    let v = json!({
        "n": null, "b": true, "i": i64::MIN, "u": u64::MAX, "f": 2.0,
        "s": "ü", "l": [1, [2, {"x": []}]], "m": {"": {}}
    });
    let r = futures::executor::block_on(echo_json(v.clone()));
    check(
        "json argument and result",
        r.as_ref().ok() == Some(&v) && r.as_ref().is_ok_and(|g| g["f"].is_f64() && g["u"].is_u64()),
        &r,
    );
    let h = JsonHolder::new(
        v.clone(),
        &ListRef::new([v.clone(), json!(null)]).unwrap(),
        &MapRef::new([("k", v.clone())]).unwrap(),
        Some(json!(null)),
    )
    .unwrap();
    let r = futures::executor::block_on(echo_json_holder(&h));
    // `json?` holding JSON null comes back `None` (one BAML null), as today.
    check(
        "json in a class, a list, a map and an optional",
        r.as_ref().is_ok_and(|g| {
            *g == h
                && g.j().ok().as_ref() == Some(&v)
                && g.js().unwrap().slice(0, 10).ok() == Some(vec![v.clone(), json!(null)])
                && g.jm().unwrap().get("k").ok() == Some(Some(v.clone()))
                && g.o().ok() == Some(None)
        }),
        &r,
    );
    // A non-null `json?` field crosses as one optional (the library's
    // describe nests it, its layout has one presence byte).
    let h = JsonHolder::new(
        json!(1),
        &ListRef::empty().unwrap(),
        &MapRef::empty().unwrap(),
        Some(v.clone()),
    )
    .unwrap();
    let r = futures::executor::block_on(echo_json_holder(&h));
    check(
        "json? field holding a value",
        r.as_ref().is_ok_and(|g| *g == h && g.o().ok() == Some(Some(v.clone()))),
        &r,
    );
    let h = JsonHolder::new(
        json!(null),
        &ListRef::empty().unwrap(),
        &MapRef::empty().unwrap(),
        None,
    )
    .unwrap();
    let r = futures::executor::block_on(echo_json_holder(&h));
    check(
        "json? field holding null",
        r.as_ref().is_ok_and(|g| *g == h && g.o().ok() == Some(None)),
        &r,
    );
    let sent = v.clone();
    let r = futures::executor::block_on(json_via(
        move |x: rt::Json| {
            assert_eq!(x, sent);
            json!([x, u64::MAX])
        },
        v.clone(),
    ));
    check(
        "json through a callback",
        r.as_ref().ok() == Some(&json!([v.clone(), u64::MAX])),
        &r,
    );
    // A callback result too deep to send fails the call as today: the SDK's
    // own failure, `baml.panics.SdkPanic`, with today's message.
    let deep = (0..300).fold(json!(1), |inner, _| rt::Json::Array(vec![inner]));
    let r = futures::executor::block_on(json_via(move |_: rt::Json| deep.clone(), json!(null)));
    check(
        "a callback result too deep to send is an SdkPanic",
        matches!(&r, Err(rt::Error::Panic { class_name, message, .. })
            if class_name.as_deref() == Some("baml.panics.SdkPanic")
                && message == "VM internal error: bridge failure: the callback's result cannot be sent: the value nests deeper than 256 levels"),
        &r,
    );
    let r = futures::executor::block_on(json_kind(json!({"a": [1]})));
    check(
        "json sent by the host narrows in BAML",
        r.as_deref().ok() == Some("object"),
        &r,
    );
    let r = futures::executor::block_on(json_thrown(v.clone()));
    check(
        "json thrown",
        matches!(&r, Err(rt::Error::Thrown { value, .. }) if **value == v),
        &r,
    );
}

/// Generic functions and methods: the SDK instantiates each with its Rust
/// type arguments (once per library generation) and calls the derived
/// function.
fn generic_cases() {
    let r = futures::executor::block_on(g_identity(5i64));
    check("generic: identity<int>", r.as_ref().ok() == Some(&5), &r);
    let my_err = MyError::new(1, "m").unwrap();
    let r = futures::executor::block_on(g_identity(my_err.clone()));
    check(
        "generic: identity<class>",
        r.as_ref().ok() == Some(&my_err),
        &r,
    );
    let r = futures::executor::block_on(g_first(ListRef::<String>::new(["a", "b"]).unwrap()));
    check(
        "generic: first<string> (T in a list)",
        r.as_deref().ok() == Some("a"),
        &r,
    );
    let r = futures::executor::block_on(g_none::<i64>());
    check(
        "generic: T only in the result",
        r.as_ref().ok() == Some(&None),
        &r,
    );
    let r = futures::executor::block_on(g_wrap(ListRef::<i64>::new([1i64, 2]).unwrap()));
    check(
        "generic: a generic class as the result",
        r.as_ref()
            .is_ok_and(|b| b.value().unwrap().slice(0, 10).ok() == Some(vec![1, 2])),
        &r,
    );
    let inner_box = GBox::new("in".to_string()).unwrap();
    let outer_box = GBox::new(inner_box.clone()).unwrap();
    let r = futures::executor::block_on(g_unwrap(outer_box));
    check(
        "generic: a generic class as an argument and a type argument",
        r.as_ref().ok() == Some(&inner_box) && r.as_ref().unwrap().value().ok().as_deref() == Some("in"),
        &r,
    );
    let r = futures::executor::block_on(g_swap(GPair::new(1i64, true).unwrap()));
    check(
        "generic: two type parameters",
        r.as_ref()
            .is_ok_and(|p| p.first().ok() == Some(true) && p.second().ok() == Some(1)),
        &r,
    );
    let r = futures::executor::block_on(g_apply(|x: i64| format!("<{x}>"), 3i64));
    check(
        "generic: T and U in a function type (callback)",
        r.as_deref().ok() == Some("<3>"),
        &r,
    );
    let m = MapRef::<String, f64>::new([("a", 1.5f64), ("b", 2.5)]).unwrap();
    let r = futures::executor::block_on(g_values(m));
    check(
        "generic: T in a map",
        r.as_ref()
            .is_ok_and(|xs| xs.slice(0, 10).ok() == Some(vec![1.5, 2.5])),
        &r,
    );
    let r = (futures::executor::block_on(g_or(None, 9i64)), futures::executor::block_on(g_or(Some(4i64), 9)));
    check(
        "generic: T in an optional",
        matches!(&r, (Ok(9), Ok(4))),
        &r,
    );
    // `T?` with `T = int?` is one optional (one presence byte), as the
    // library lays it out: `Some(None)` is null.
    let r = (
        futures::executor::block_on(g_or(Some(Some(5i64)), Some(9))),
        futures::executor::block_on(g_or(None::<Option<i64>>, Some(9))),
        futures::executor::block_on(g_or(Some(None::<i64>), Some(9))),
    );
    check(
        "generic: T? with a nullable T is one optional",
        matches!(&r, (Ok(Some(5)), Ok(Some(9)), Ok(Some(9)))),
        &r,
    );
    let r = (
        futures::executor::block_on(g_opt_box(GOpt::new(Some(Some(3i64))).unwrap())),
        futures::executor::block_on(g_opt_box(GOpt::new(Some(None::<i64>)).unwrap())),
        futures::executor::block_on(g_opt_box(GOpt::<Option<i64>>::new(None).unwrap())),
    );
    check(
        "generic: a class field T? with T = int?",
        matches!(&r, (Ok(a), Ok(b), Ok(c)) if a.v().ok() == Some(Some(Some(3))) && b.v().ok() == Some(None) && c.v().ok() == Some(None)),
        &r,
    );
    let r = (
        futures::executor::block_on(g_opt_box(GOpt::new(Some(rt::serde_json::json!({"a": [1]}))).unwrap())),
        futures::executor::block_on(g_opt_box(GOpt::<rt::Json>::new(None).unwrap())),
    );
    check(
        "generic: a class field T? with T = json",
        matches!(&r, (Ok(a), Ok(b)) if a.v().ok() == Some(Some(rt::serde_json::json!({"a": [1]}))) && b.v().ok() == Some(None)),
        &r,
    );
    let r = futures::executor::block_on(p_pinned(PText::new("a").unwrap()));
    check(
        "generic: a pinned projection's result",
        r.as_ref().ok().map(String::as_str) == Some("a"),
        &r,
    );
    // `T.Item`, typed by the `PSource` trait: `String` for `PText`.
    let r: Result<String, _> = futures::executor::block_on(p_unpinned(PText::new("a").unwrap()));
    check(
        "generic: an unpinned projection's result",
        r.as_ref().ok().map(String::as_str) == Some("a"),
        &r,
    );
    let r = futures::executor::block_on(g_either(StringOrT::<i64>::T(7)));
    check(
        "generic: T in a union",
        r.as_ref().ok() == Some(&StringOrT::T(7)),
        &r,
    );
    let r = futures::executor::block_on(g_either(StringOrT::<i64>::String("s".into())));
    check(
        "generic: the other arm of T | string",
        r.as_ref().ok() == Some(&StringOrT::String("s".into())),
        &r,
    );
    // `T | string` with T = string is one member (`string`) on the wire:
    // Bridge3 decodes `SlotString` into the `String` arm.
    let r = futures::executor::block_on(g_either(StringOrT::<String>::String("x".into())));
    check(
        "generic: T | string with T = string, sent as the string arm",
        r.as_ref().ok() == Some(&StringOrT::String("x".into())),
        &r,
    );
    let r = futures::executor::block_on(g_either(StringOrT::<String>::T("y".into())));
    check(
        "generic: T | string with T = string, sent as the T arm",
        r.as_ref().ok() == Some(&StringOrT::String("y".into())),
        &r,
    );
    // T = int? makes the union nullable: `int` is its member, null the
    // arm's own `None`.
    let r = futures::executor::block_on(g_either(StringOrT::<Option<i64>>::T(Some(3))));
    check(
        "generic: T | string with T = int?, present",
        r.as_ref().ok() == Some(&StringOrT::T(Some(3))),
        &r,
    );
    let r = futures::executor::block_on(g_either(StringOrT::<Option<i64>>::T(None)));
    check(
        "generic: T | string with T = int?, null",
        r.as_ref().ok() == Some(&StringOrT::T(None)),
        &r,
    );
    let r = futures::executor::block_on(g_either(StringOrT::<Option<i64>>::String("z".into())));
    check(
        "generic: T | string with T = int?, the string arm",
        r.as_ref().ok() == Some(&StringOrT::String("z".into())),
        &r,
    );
    // In Bridge3 Format v7, an arm instantiated as `json` round-trips cleanly.
    let r = futures::executor::block_on(g_either(StringOrT::<rt::Json>::T(rt::serde_json::json!(1))));
    check(
        "generic: an arm instantiated as json round-trips",
        r.as_ref().ok() == Some(&StringOrT::T(rt::serde_json::json!(1))),
        &r,
    );
    let r = futures::executor::block_on(g_throw("boom".to_string()));
    check(
        "generic: a thrown T",
        matches!(&r, Err(rt::Error::Thrown { value, .. }) if **value == "boom"),
        &r,
    );
    let s = GStack::new(&ListRef::<i64>::new([1i64, 2, 3]).unwrap()).unwrap();
    let r = futures::executor::block_on(s.top());
    check(
        "generic: method of a generic class",
        r.as_ref().ok() == Some(&Some(3)),
        &r,
    );
    let r = futures::executor::block_on(s.map_to(|x: i64| x * 10));
    check(
        "generic: method with its own type parameter",
        r.as_ref()
            .is_ok_and(|xs| xs.slice(0, 10).ok() == Some(vec![10, 20, 30])),
        &r,
    );
    let r = futures::executor::block_on(g_slow_with_options("late".to_string(), 2000, BamlOptions::new().timeout_ms(50)));
    check(
        "generic: deadline on a derived function",
        is_deadline(&r),
        &r,
    );
    // One instantiation from many threads at once.
    let handles: Vec<_> = (0..8i64)
        .map(|t| {
            std::thread::spawn(move || {
                (0..300).all(|i| futures::executor::block_on(g_identity(t * 1000 + i)).ok() == Some(t * 1000 + i))
            })
        })
        .collect();
    check(
        "generic: 8 threads x 300 calls",
        handles.into_iter().all(|h| h.join().unwrap()),
        (),
    );
}

async fn generic_async_cases(label: impl Fn(&str) -> String) {
    let r = g_slow("waited".to_string(), 5).await;
    check(
        &label("generic async: a derived function that waits"),
        r.as_deref().ok() == Some("waited"),
        &r,
    );
    let r = g_apply(|x: i64| async move { x + 1 }, 41i64).await;
    check(
        &label("generic async: an async callback of T and U"),
        r.as_ref().ok() == Some(&42),
        &r,
    );
}

fn is_cancelled<T: std::fmt::Debug, E: std::fmt::Debug>(r: &Result<T, rt::Error<E>>) -> bool {
    panic_class(r).as_deref() == Some("baml.panics.Cancelled")
}

/// Cancel tokens (`baml.spawn.CancelToken`, exported by the library) passed
/// with a call: `BamlOptions::new().cancel(token)` or the token itself as
/// the options, as today.
fn cancel_cases() {
    use baml::spawn::CancelToken;
    let fresh = || futures::executor::block_on(CancelToken::new()).unwrap();
    // Already fired: the call ends Cancelled before it runs, even one that
    // never waits.
    let t = fresh();
    futures::executor::block_on(t.cancel()).unwrap();
    let r = futures::executor::block_on(quick_with_options(1, &t));
    check(
        "cancel: a token fired before the call",
        is_cancelled(&r),
        &r,
    );
    let r = futures::executor::block_on(t.is_cancelled());
    check(
        "cancel: is_cancelled reads it",
        r.as_ref().ok() == Some(&true),
        &r,
    );
    // Fired during a wait, from another thread, through the token's own
    // method.
    let t = fresh();
    let started = Instant::now();
    let r = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            futures::executor::block_on(t.cancel()).unwrap();
        });
        futures::executor::block_on(nap_with_options(60_000, BamlOptions::new().cancel(t.clone())))
    });
    check(
        "cancel: a token fired during a wait, from another thread",
        is_cancelled(&r) && started.elapsed() < Duration::from_secs(5),
        (&r, started.elapsed()),
    );
    // Fired while a callback runs: the call ends Cancelled.
    let t = fresh();
    let r = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            futures::executor::block_on(t.cancel()).unwrap();
        });
        futures::executor::block_on(apply_with_options(
            |x: i64| {
                std::thread::sleep(Duration::from_millis(300));
                x
            },
            1,
            &t,
        ))
    });
    check(
        "cancel: a token fired during a callback",
        is_cancelled(&r),
        &r,
    );
    // Fired by BAML code, on the token the call carries.
    let t = fresh();
    let r = futures::executor::block_on(cancel_own_with_options(&t, 60_000, &t));
    check("cancel: a token fired by BAML code", is_cancelled(&r), &r);
    // One token shared by several calls: firing it cancels them all.
    let t = fresh();
    let rt_ = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let rs = rt_.block_on(async {
        let calls = (0..3).map(|_| nap_with_options(60_000, &t));
        let fire = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            t.cancel().await.unwrap();
        };
        let (rs, ()) = tokio::join!(futures::future::join_all(calls), fire);
        rs
    });
    check(
        "cancel: a token shared by three calls",
        rs.iter().all(is_cancelled),
        &rs,
    );
    // Two tokens on one call: either fires it. Through `any` (today's
    // surface), and as two tokens in the options of a function value call.
    let (a, b) = (fresh(), fresh());
    let both = futures::executor::block_on(CancelToken::any(&ListRef::new([a.clone(), b.clone()]).unwrap())).unwrap();
    let r = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            futures::executor::block_on(b.cancel()).unwrap();
        });
        futures::executor::block_on(nap_with_options(60_000, &both))
    });
    check(
        "cancel: a composite token (any) fired by one source",
        is_cancelled(&r),
        &r,
    );
    check(
        "cancel: the other source stays unfired",
        futures::executor::block_on(a.is_cancelled()).ok() == Some(false),
        (),
    );
    let (a, b) = (fresh(), fresh());
    let napper = futures::executor::block_on(make_napper()).unwrap();
    let r = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            futures::executor::block_on(b.cancel()).unwrap();
        });
        napper.call_sync_with_options((60_000,), rt::CallOptions::new().cancel(&a).cancel(&b))
    });
    check(
        "cancel: a call with two tokens, the second fires",
        is_cancelled(&r),
        &r,
    );
    // A call cancelled by itself (its future dropped, its deadline) never
    // fires its token, which stays usable.
    let t = fresh();
    let r = rt_.block_on(async {
        tokio::time::timeout(Duration::from_millis(50), nap_with_options(60_000, &t)).await
    });
    let r2 = futures::executor::block_on(nap_with_options(60_000, BamlOptions::new().cancel(t.clone()).timeout_ms(50)));
    let r3 = futures::executor::block_on(nap_with_options(5, &t));
    check(
        "cancel: a call cancelled by itself leaves its token untouched",
        r.is_err()
            && is_deadline(&r2)
            && futures::executor::block_on(t.is_cancelled()).ok() == Some(false)
            && r3.as_ref().ok() == Some(&5),
        (&r2, &r3),
    );
}

fn union_cases() {
    let ints_map = MapRef::<String, i64>::new([("a", 1i64)]).unwrap();
    let strs_map = MapRef::<String, String>::new([("a", "x")]).unwrap();
    for (label, value) in [
        ("empty int list", IntListOrStringList::IntList(ListRef::empty().unwrap())),
        ("empty string list", IntListOrStringList::StringList(ListRef::empty().unwrap())),
        ("int list", IntListOrStringList::IntList(ListRef::new([1i64, 2]).unwrap())),
        (
            "string list",
            IntListOrStringList::StringList(ListRef::new(["a"]).unwrap()),
        ),
    ] {
        let r = futures::executor::block_on(pick_lists(value.clone()));
        check(
            &format!("{label} keeps its member"),
            r.as_ref().ok() == Some(&value),
            &r,
        );
        let items = futures::executor::block_on(pick_list_items(
            &ListRef::new([value.clone(), value.clone()]).unwrap(),
        ));
        check(
            &format!("{label} keeps its member as a list element"),
            items
                .as_ref()
                .is_ok_and(|v| v.len().ok() == Some(2) && v.slice(0, 2).unwrap().iter().all(|x| *x == value)),
            &items,
        );
    }
    for (label, value) in [
        (
            "empty string map",
            StringToIntMapOrStringToStringMap::StringToStringMap(MapRef::empty().unwrap()),
        ),
        (
            "empty int map",
            StringToIntMapOrStringToStringMap::StringToIntMap(MapRef::empty().unwrap()),
        ),
        (
            "int map",
            StringToIntMapOrStringToStringMap::StringToIntMap(ints_map.clone()),
        ),
        (
            "string map",
            StringToIntMapOrStringToStringMap::StringToStringMap(strs_map.clone()),
        ),
    ] {
        let r = futures::executor::block_on(pick_maps(value.clone()));
        check(
            &format!("{label} keeps its member"),
            r.as_ref().ok() == Some(&value),
            &r,
        );
    }
    let boxed = ListsBox::new(
        IntListOrStringList::IntList(ListRef::empty().unwrap()),
        StringToIntMapOrStringToStringMap::StringToStringMap(MapRef::empty().unwrap()),
    )
    .unwrap();
    let r = futures::executor::block_on(pick_box(&boxed));
    check(
        "empty containers keep their members in a class field",
        r.as_ref().ok() == Some(&boxed),
        &r,
    );
    let pair = TupleRef::<(String, i64)>::new(("a", 1)).unwrap();
    check(
        "same-length tuples",
        futures::executor::block_on(pick_tuples(IntStringTupleOrStringIntTuple::StringIntTuple(
            pair.clone(),
        )))
        .ok()
            == Some(IntStringTupleOrStringIntTuple::StringIntTuple(pair)),
        (),
    );
    // A callback's result names its member too.
    let empty_ints = ListRef::<i64>::empty().unwrap();
    let empty_ints_cb = empty_ints.clone();
    let r = futures::executor::block_on(lists_cb(move || IntListOrStringList::IntList(empty_ints_cb.clone())));
    check(
        "empty list from a callback keeps its member",
        r.as_ref().ok() == Some(&IntListOrStringList::IntList(empty_ints.clone())),
        &r,
    );
    // A function value's argument names its member too.
    let echo = futures::executor::block_on(make_list_echo()).unwrap();
    let r = echo.call_sync((IntListOrStringList::IntList(empty_ints.clone()),));
    check(
        "empty list through a function value keeps its member",
        r.as_ref().ok() == Some(&IntListOrStringList::IntList(empty_ints)),
        &r,
    );
    // A callback's argument names its member (the library to host).
    let r = futures::executor::block_on(pass_empty_ints(|x: IntListOrStringList| match x {
        IntListOrStringList::IntList(v) => format!("ints {}", v.len().unwrap()),
        IntListOrStringList::StringList(v) => format!("strings {}", v.len().unwrap()),
    }));
    check(
        "empty list as a callback argument keeps its member",
        r.as_deref().ok() == Some("ints 0"),
        &r,
    );
    let r = futures::executor::block_on(pass_empty_int_map(|x: StringToIntMapOrStringToStringMap| match x {
        StringToIntMapOrStringToStringMap::StringToIntMap(m) => format!("ints {}", m.len().unwrap()),
        StringToIntMapOrStringToStringMap::StringToStringMap(m) => format!("strings {}", m.len().unwrap()),
    }));
    check(
        "empty map as a callback argument keeps its member",
        r.as_deref().ok() == Some("ints 0"),
        &r,
    );
    // The other member of the same union.
    let empty_strs = ListRef::<String>::empty().unwrap();
    let r = futures::executor::block_on(pick_lists(IntListOrStringList::StringList(empty_strs.clone())));
    check(
        "empty string list keeps its member",
        r.as_ref().ok() == Some(&IntListOrStringList::StringList(empty_strs)),
        &r,
    );
}

fn deadline_cases() {
    let start = Instant::now();
    let r = futures::executor::block_on(nap_with_options(5000, BamlOptions::new().timeout_ms(50)));
    check(
        "deadline ends a waiting call",
        is_deadline(&r) && start.elapsed() < Duration::from_secs(3),
        (&r, start.elapsed()),
    );
    let r = futures::executor::block_on(apply_with_options(
        |_x: i64| -> i64 { panic!("must not run") },
        1,
        BamlOptions::new().timeout_ms(0),
    ));
    check("zero deadline does not run", is_deadline(&r), &r);
    let r = futures::executor::block_on(echo_int_with_options(1, BamlOptions::new().timeout_ms(2_147_483_648)));
    check(
        "deadline over the limit refused",
        matches!(r, Err(rt::Error::Sdk(_))),
        &r,
    );
    check(
        "computing call with a deadline keeps its value",
        futures::executor::block_on(echo_int_with_options(3, BamlOptions::new().timeout_ms(1))).ok() == Some(3),
        (),
    );
    // A deadline while a callback runs: the call ends, the reply is dropped.
    let start = Instant::now();
    let r = futures::executor::block_on(apply_with_options(
        |x: i64| {
            std::thread::sleep(Duration::from_millis(300));
            x
        },
        1,
        BamlOptions::new().timeout_ms(50),
    ));
    check(
        "deadline during a sync callback",
        is_deadline(&r),
        (&r, start.elapsed()),
    );
}

/// Runs `f` on its own thread; `None` when it has not finished after
/// `secs` (the thread is left behind: a hang fails the check, not the run).
fn within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(secs)).ok()
}

/// A future ready after `ms`, timed by a plain thread (no runtime).
struct ThreadSleep {
    done: Arc<AtomicBool>,
    waker: Arc<Mutex<Option<Waker>>>,
    started: bool,
    ms: u64,
}

fn thread_sleep(ms: u64) -> ThreadSleep {
    ThreadSleep {
        done: Arc::new(AtomicBool::new(false)),
        waker: Arc::new(Mutex::new(None)),
        started: false,
        ms,
    }
}

impl Future for ThreadSleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        if !self.started {
            self.started = true;
            let (done, waker, ms) = (Arc::clone(&self.done), Arc::clone(&self.waker), self.ms);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                done.store(true, Ordering::SeqCst);
                if let Some(w) = waker.lock().unwrap().take() {
                    w.wake();
                }
            });
        }
        if self.done.load(Ordering::SeqCst) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// A future that wakes itself and returns `Pending`: `left` more times
/// (for ever when `None`), then `value`.
struct SelfWaking {
    left: Option<u64>,
    value: i64,
}

impl Future for SelfWaking {
    type Output = i64;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<i64> {
        match self.left {
            Some(0) => return Poll::Ready(self.value),
            Some(n) => self.left = Some(n - 1),
            None => {}
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

/// Counts its drops.
struct CountDrop(Arc<AtomicUsize>);
impl Drop for CountDrop {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn sync_host_values_released() {
    let dropped = Arc::new(AtomicUsize::new(0));
    let mut sent = true;
    for _ in 0..20 {
        let v = rt::HostValue::new(CountDrop(Arc::clone(&dropped)));
        sent &= futures::executor::block_on(echo_host_value(v.clone())).map(|x| x == v).ok() == Some(true);
    }
    check(
        "host values of sync calls only are let go",
        sent && wait_until(10, || dropped.load(Ordering::SeqCst) == 20),
        (dropped.load(Ordering::SeqCst), rt::held()),
    );
}

/// A value whose `Drop` panics.
struct PanicOnDrop;
impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            panic!("a Drop that panics");
        }
    }
}

/// Concurrency and lifetime cases: host calls of tasks a call left
/// running, late callbacks off the event thread, host values resent while
/// a result waits, deadlines on the sync path, user `Drop`s that panic,
/// nested sync calls, concurrent handle drops.
fn lifetime_cases() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    // A result holding a host value, received before the value's drop
    // notice, decoded after the same value was sent again.
    let v = rt::HostValue::new(String::from("payload"));
    let mut first = Box::pin(echo_host_value(v.clone()));
    let waker = futures::task::noop_waker();
    let mut cx = Context::from_waker(&waker);
    let started = first.as_mut().poll(&mut cx).is_pending();
    std::thread::sleep(Duration::from_millis(200));
    for _ in 0..5 {
        let _ = futures::executor::block_on(collect());
        std::thread::sleep(Duration::from_millis(50));
    }
    let again = futures::executor::block_on(echo_host_value(v.clone()));
    let decoded = match first.as_mut().poll(&mut cx) {
        Poll::Ready(r) => Some(r.map(|x| x == v).map_err(|e| e.to_string())),
        Poll::Pending => None,
    };
    check(
        "host value result decoded after the value was sent again",
        started && again.map(|x| x == v).ok() == Some(true) && decoded == Some(Ok(true)),
        decoded,
    );
    drop(first);

    // One host value sent by many concurrent calls while BAML collects:
    // every result decodes to it (a drop notice racing a decode).
    let v = rt::HostValue::new(42u64);
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&stop);
    let collector = std::thread::spawn(move || {
        while !s2.load(Ordering::SeqCst) {
            let _ = futures::executor::block_on(collect());
        }
    });
    let (mut total, mut bad) = (0usize, Vec::new());
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) {
        let results = rt.block_on(futures::future::join_all((0..200).map(|i| {
            let v = v.clone();
            async move {
                if i % 2 == 0 {
                    echo_host_value(v.clone()).await.map(|x| x == v)
                } else {
                    host_value_through_callback(|x: rt::HostValue| async move { x }, v.clone())
                        .await
                        .map(|x| x == v)
                }
            }
        })));
        for r in results {
            total += 1;
            if !matches!(r, Ok(true)) && bad.len() < 3 {
                bad.push(r.map_err(|e| e.to_string()));
            }
        }
    }
    stop.store(true, Ordering::SeqCst);
    collector.join().unwrap();
    check(
        "one host value in concurrent calls while BAML collects",
        bad.is_empty(),
        (total, bad),
    );

    // Clones of one handle dropped on many threads at once: counted once.
    let before = rt::held().handles;
    let rounds = 5000;
    let start = Arc::new(Barrier::new(9));
    let end = Arc::new(Barrier::new(9));
    let senders: Vec<_> = (0..8)
        .map(|_| {
            let (tx, rx) = std::sync::mpsc::channel::<BamlDuration>();
            let (start, end) = (Arc::clone(&start), Arc::clone(&end));
            std::thread::spawn(move || {
                for clone in rx {
                    start.wait();
                    drop(clone);
                    end.wait();
                }
            });
            tx
        })
        .collect();
    for _ in 0..rounds {
        let d = futures::executor::block_on(make_duration(1)).unwrap();
        for tx in &senders {
            tx.send(d.clone()).unwrap();
        }
        start.wait();
        drop(d);
        end.wait();
    }
    drop(senders);
    check(
        "concurrent drops of one handle's clones counted once",
        rt::held().handles == before,
        (before, rt::held().handles),
    );
    // A sync call's async callback joins a channel with a nested sync call
    // whose own async callback waits: the outer wake comes while the
    // nested call waits on the same thread.
    let r = within(10, || {
        futures::executor::block_on(apply(
            |x: i64| async move {
                let (tx, rx) = futures::channel::oneshot::channel::<i64>();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(50));
                    let _ = tx.send(5);
                });
                let nested = apply(
                    |y: i64| async move {
                        thread_sleep(200).await;
                        y
                    },
                    1,
                );
                let (a, b) = futures::join!(rx, nested);
                x + a.unwrap() + b.unwrap()
            },
            100,
        ))
        .ok()
    });
    check(
        "nested sync calls with async callbacks",
        r == Some(Some(106)),
        r,
    );

    // A sync call whose async callback never finishes ends at its deadline.
    let r = within(10, || {
        let start = Instant::now();
        let r = futures::executor::block_on(apply_with_options(
            |_x: i64| async move { std::future::pending::<i64>().await },
            1,
            BamlOptions::new().timeout_ms(300),
        ));
        (is_deadline(&r), start.elapsed())
    });
    check(
        "deadline of a sync call whose async callback never finishes",
        matches!(r, Some((true, t)) if t < Duration::from_secs(2)),
        r,
    );

    // A callback future that wakes itself for ever: the sync call still
    // ends at its deadline.
    let r = within(10, || {
        let start = Instant::now();
        let r = futures::executor::block_on(apply_with_options(
            |_x: i64| SelfWaking {
                left: None,
                value: 0,
            },
            1,
            BamlOptions::new().timeout_ms(300),
        ));
        (is_deadline(&r), start.elapsed())
    });
    check(
        "deadline of a sync call whose async callback wakes itself for ever",
        matches!(r, Some((true, t)) if t < Duration::from_secs(2)),
        r,
    );
    // One that wakes itself a few thousand times, then finishes before the
    // deadline: its value, not Cancelled.
    let r = within(10, || {
        futures::executor::block_on(apply_with_options(
            |x: i64| SelfWaking {
                left: Some(5000),
                value: x + 1,
            },
            41,
            BamlOptions::new().timeout_ms(5000),
        ))
        .map_err(|e| e.to_string())
    });
    check(
        "self-waking callback that finishes keeps its value",
        r == Some(Ok(42)),
        r,
    );

    // A spawned task's async callback still running when the call returns
    // is answered; the task goes on and calls `g`.
    let got = Arc::new(AtomicI64::new(-1));
    let g_got = Arc::clone(&got);
    let r = rt.block_on(spawn_then_return(
        |x: i64| async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            x + 1
        },
        move |v: i64| {
            g_got.store(v, Ordering::SeqCst);
            v
        },
        7,
        20,
    ));
    check(
        "callback of a spawned task running when the call returns",
        r.ok() == Some(0) && wait_until(10, || got.load(Ordering::SeqCst) == 8),
        got.load(Ordering::SeqCst),
    );

    // A late sync callback that blocks runs off the event thread: async
    // calls meanwhile are not held up.
    let started = Arc::new(AtomicBool::new(false));
    let s2 = Arc::clone(&started);
    let thread_name = Arc::new(Mutex::new(String::new()));
    let n2 = Arc::clone(&thread_name);
    let worst = rt.block_on(async {
        let _ = call_later(
            move |ms: i64| {
                *n2.lock().unwrap() = std::thread::current().name().unwrap_or("").to_string();
                s2.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1500));
                ms
            },
            10,
        )
        .await;
        while !started.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let mut worst = Duration::ZERO;
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(1000) {
            let c = Instant::now();
            let _ = tokio::time::timeout(Duration::from_secs(3), echo_int(1)).await;
            worst = worst.max(c.elapsed());
        }
        worst
    });
    check(
        "a blocking late callback holds up no async call",
        worst < Duration::from_millis(500) && *thread_name.lock().unwrap() != "baml-native-events",
        (worst, thread_name.lock().unwrap().clone()),
    );

    // Two blocking late callbacks run side by side.
    let done = Arc::new(AtomicUsize::new(0));
    let start = Instant::now();
    for _ in 0..2 {
        let d = Arc::clone(&done);
        let _ = futures::executor::block_on(call_later(
            move |ms: i64| {
                std::thread::sleep(Duration::from_millis(800));
                d.fetch_add(1, Ordering::SeqCst);
                ms
            },
            10,
        ));
    }
    let both = wait_until(10, || done.load(Ordering::SeqCst) == 2);
    check(
        "blocking late callbacks do not wait for each other",
        both && start.elapsed() < Duration::from_millis(1500),
        start.elapsed(),
    );

    // A late sync callback that waits for an async BAML call.
    let nested = Arc::new(AtomicI64::new(-1));
    let n2 = Arc::clone(&nested);
    let _ = rt.block_on(call_later(
        move |ms: i64| {
            let v = futures::executor::block_on(echo_int(ms * 2)).unwrap();
            n2.store(v, Ordering::SeqCst);
            v
        },
        10,
    ));
    let later =
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(3), echo_int(5)).await });
    check(
        "a late callback awaits BAML",
        wait_until(10, || nested.load(Ordering::SeqCst) == 20) && matches!(later, Ok(Ok(5))),
        (nested.load(Ordering::SeqCst), later),
    );

    // A capture and a host value whose `Drop` panics, let go by BAML: later
    // async calls still work.
    let guard = PanicOnDrop;
    let r = futures::executor::block_on(apply(
        move |x: i64| {
            let _ = &guard;
            x + 1
        },
        1,
    ));
    let hv = rt::HostValue::new(PanicOnDrop);
    let echoed = futures::executor::block_on(echo_host_value(hv.clone())).map(|x| x == hv);
    drop(hv);
    for _ in 0..10 {
        let _ = futures::executor::block_on(collect());
        std::thread::sleep(Duration::from_millis(20));
    }
    let later =
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(3), echo_int(5)).await });
    check(
        "a Drop that panics stops nothing",
        r.ok() == Some(2) && echoed.ok() == Some(true) && matches!(later, Ok(Ok(5))),
        later,
    );
}

async fn async_cases(flavour: &str) {
    let label = |s: &str| format!("{flavour}: {s}");
    generic_async_cases(|s: &str| format!("{flavour}: {s}")).await;
    check(
        &label("async call, sync callback"),
        apply(|x: i64| x + 1, 1).await.ok() == Some(2),
        (),
    );
    check(
        &label("async call, async callback"),
        apply(|x: i64| async move { x + 2 }, 1).await.ok() == Some(3),
        (),
    );
    // The async callback awaits another BAML call (re-entry).
    check(
        &label("async callback awaits BAML"),
        apply(|x: i64| async move { echo_int(x).await.unwrap() * 10 }, 4)
            .await
            .ok()
            == Some(40),
        (),
    );
    check(
        &label("callback after a nap"),
        nap_then_apply(|x: i64| x, 20).await.ok() == Some(20),
        (),
    );
    check(
        &label("callback in a spawned task"),
        call_in_task(|x: i64| async move { x * 4 }, 5).await.ok() == Some(20),
        (),
    );
    let r = pass_host_error(
        |_x: i64| async move { Err::<i64, _>(ValueError("async".into())) },
        1,
    )
    .await;
    check(
        &label("async host error"),
        matches!(&r, Err(rt::Error::Thrown { value, .. }) if value.downcast_ref::<ValueError>().is_some()),
        &r,
    );
    let add = make_adder(1).await.unwrap();
    check(
        &label("function value async"),
        add.call((41,)).await.ok() == Some(42),
        (),
    );
    let c = Counter::zero().await.unwrap().bump(3).await.unwrap();
    check(
        &label("method async"),
        c.wait_and_read(10).await.ok() == Some(3),
        (),
    );
    // The caller's only handle moves into the call, which keeps it until
    // the call ends.
    let d = make_duration(30).await.unwrap();
    let call = nap_for(d);
    check(
        &label("handle moved into a call"),
        call.await.ok().as_deref() == Some("slept"),
        (),
    );
    // A deadline while an async callback waits: the call ends, the
    // callback is dropped.
    let r = apply_with_options(
        |x: i64| async move {
            futures::future::pending::<()>().await;
            x
        },
        1,
        BamlOptions::new().timeout_ms(50),
    )
    .await;
    check(
        &label("deadline during an async callback"),
        is_deadline(&r),
        &r,
    );
}

fn main() {
    let lib = std::env::args().nth(1).unwrap();
    init_with_path(std::path::Path::new(&lib)).unwrap();
    // Every function links, an unpinned projection's result (`p_unpinned`,
    // typed `T::Item`) included.
    let errors = library_handle().unwrap().link_errors();
    check("links", errors.is_empty(), &errors);
    // First, before anything starts the event thread: host values sent by
    // sync calls only (no host functions) are let go once BAML drops them.
    sync_host_values_released();

    sync_cases();
    error_cases();
    forward_cases();
    function_value_cases();
    handle_cases();
    method_cases();
    host_value_cases();
    union_cases();
    json_cases();
    generic_cases();
    cancel_cases();
    deadline_cases();
    lifetime_cases();

    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async_cases("tokio current-thread"));
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async_cases("tokio multi-thread"));
    futures::executor::block_on(async_cases("block_on"));

    // Cancellation during a callback: the future is dropped while the
    // callback waits.
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let entered = Arc::new(AtomicBool::new(false));
            let e2 = Arc::clone(&entered);
            let r = tokio::time::timeout(
                Duration::from_millis(100),
                apply(
                    move |x: i64| {
                        let e2 = Arc::clone(&e2);
                        async move {
                            e2.store(true, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_secs(30)).await;
                            x
                        }
                    },
                    1,
                ),
            )
            .await;
            check(
                "cancelled during a callback",
                r.is_err() && entered.load(Ordering::SeqCst),
                (),
            );
        });

    // Many threads, each making sync calls whose callbacks call back in.
    let total = Arc::new(AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for t in 0..32 {
            let total = Arc::clone(&total);
            scope.spawn(move || {
                for i in 0..50 {
                    let v = futures::executor::block_on(apply(move |x: i64| x + t, i)).unwrap();
                    total.fetch_add(usize::try_from(v).unwrap(), Ordering::Relaxed);
                }
            });
        }
    });
    let want: usize = (0..32).map(|t| (0..50).map(|i| i + t).sum::<usize>()).sum();
    check(
        "32 threads of sync callbacks",
        total.load(Ordering::Relaxed) == want,
        (),
    );

    // 10,000 coroutine callbacks from 200 concurrent async calls.
    let start = Instant::now();
    let sums: Vec<_> = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let calls = (0..200).map(|_| call_many(|i: i64| async move { i }, 50));
            futures::future::join_all(calls).await
        });
    check(
        "10,000 callbacks from 200 async calls",
        sums.iter().all(|s| s.as_ref().ok() == Some(&1225)),
        start.elapsed(),
    );
    // A third of 300 async calls cancelled mid-callback.
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let calls = (0..300).map(|i| async move {
                let call = apply(
                    move |x: i64| async move {
                        tokio::time::sleep(Duration::from_millis(if i % 3 == 0 {
                            5000
                        } else {
                            5
                        }))
                        .await;
                        x
                    },
                    i,
                );
                tokio::time::timeout(Duration::from_millis(500), call).await
            });
            let results = futures::future::join_all(calls).await;
            let cancelled = results.iter().filter(|r| r.is_err()).count();
            let ok = results.iter().filter(|r| matches!(r, Ok(Ok(_)))).count();
            check(
                "a third of 300 calls cancelled mid-callback",
                cancelled == 100 && ok == 200,
                (cancelled, ok),
            );
        });

    // A long-lived callback (kept by BAML) returning 100,000 handles: the
    // library's handle count comes back down while it is still registered
    // (the one left is the function value holding it).
    let maker = futures::executor::block_on(make_hasher_maker(|_i: i64| futures::executor::block_on(make_hasher()).unwrap())).unwrap();
    let r = maker.call_sync((100_000,));
    let held_handles = stats()["handles"].as_i64();
    check(
        "100,000 handles from a long-lived callback released",
        r.ok() == Some(100_000) && held_handles == Some(1) && rt::held().host_fns >= 1,
        (held_handles, rt::held()),
    );
    drop(maker);

    // Failures nobody awaited: today's Rust back end reports nothing.
    check(
        "failure nobody awaited",
        futures::executor::block_on(fail_unawaited(3)).ok() == Some(0),
        (),
    );

    // Everything let go: host functions, host values, handles, calls.
    let settled = wait_until(20, || {
        let held = rt::held();
        let s = stats();
        held.host_fns == 0
            && held.host_values == 0
            && held.handles == 0
            && s["calls_in_flight"].as_i64() == Some(0)
            && s["handles"].as_i64() == Some(0)
    });
    check("everything released", settled, (rt::held(), stats()));
    let failed = FAILED.load(Ordering::Relaxed);
    println!("failed: {failed}");
    std::process::exit(i32::from(failed != 0));
}
