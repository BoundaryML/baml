//! The smallest end-to-end check: packs `tests/fixtures/skeleton.baml` with
//! `baml pack --native --shared` and drives the library through its C
//! functions, from a Rust host loading it with `dlopen`.
//!
//! Needs, built beforehand (see `tests/run-skeleton.sh`): `baml-cli`,
//! `libbex2_boundary.a` (`--features library`) and the `libstd_*.a`
//! archives. Paths come from `BAML_CLI`, `BAML_BOUNDARY_LIB` and
//! `BAML_NATIVE_STD_LIB_DIR`, defaulting to `target/debug`.
//!
//! Stress modes are environment switches read when the library starts:
//! `BAML_GC_STRESS=1` (a collection at every allocation; the program must be
//! compiled with `BAML_NATIVE_CHECKED=1` so every allocation takes the slow
//! path) and `BAML_MIGRATE_STRESS=1` with `BAML_WORKERS>1` (every wake goes
//! through the global queue, so tasks move between workers).
//! Where the runtime cannot switch tasks (targets other than aarch64 and
//! x86-64 System V) only the tests whose functions never wait run.
#![cfg(all(unix, not(target_env = "musl")))]
// Some helpers serve only the tests that need task switching.
#![cfg_attr(
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))),
    allow(dead_code)
)]
#![allow(
    clippy::wildcard_imports,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::undocumented_unsafe_blocks,
    clippy::too_many_lines,
    unsafe_code
)]

mod common;
mod tmpdirs;

use std::time::{Duration, Instant};

use common::*;

/// Every round trip of the skeleton, through `call` or `call_sync`.
fn round_trips(s: &Session, sync: bool) {
    let run = |name: &str, args: Vec<u8>| -> (u32, Vec<u8>) {
        if sync {
            let (rc, r, b) = s.sync(name, &args);
            assert_eq!(rc, OK, "{name}");
            (r.status, b)
        } else {
            s.call_async(name, &args)
        }
    };
    assert_eq!(run("AddOne", arg(i64b(41))), (RETURNED, i64b(42)));
    assert_eq!(
        run("Greet", arg(strb("Ada"))),
        (RETURNED, strb("hello Ada"))
    );
    assert_eq!(
        run("MakeOuter", cat(&[arg(strb("z")), arg(i64b(3))])),
        (RETURNED, outer("z", "in", 3, &["a", "z"]))
    );
    let o = outer("q", "lbl", -7, &["x", "y", "z"]);
    assert_eq!(run("EchoOuter", arg(o.clone())), (RETURNED, o));
    let mut list = 4u32.to_le_bytes().to_vec();
    for i in [1i64, 2, 3, 4] {
        list.extend(i64b(i));
    }
    assert_eq!(run("SumList", arg(list)), (RETURNED, i64b(10)));
    let mut m = 2u32.to_le_bytes().to_vec();
    m.extend(cat(&[strb("a"), i64b(2), strb("b"), i64b(5)]));
    let mut want = 2u32.to_le_bytes().to_vec();
    want.extend(cat(&[strb("a"), i64b(4), strb("b"), i64b(10)]));
    assert_eq!(run("Doubles", arg(m)), (RETURNED, want));
    assert_eq!(
        run("MaybeLen", arg(cat(&[vec![1], strb("abcd")]))),
        (RETURNED, cat(&[vec![1], i64b(4)]))
    );
    assert_eq!(run("MaybeLen", arg(vec![0])), (RETURNED, vec![0]));
    // Union `int | string`: member index, then the member's typed form.
    assert_eq!(
        run("Pick", arg(cat(&[vec![2], i64b(9)]))),
        (RETURNED, cat(&[0u32.to_le_bytes().to_vec(), i64b(9)]))
    );
    assert_eq!(
        run(
            "Pick",
            arg(cat(&[vec![16], 1u32.to_le_bytes().to_vec(), strb("s")]))
        ),
        (RETURNED, cat(&[1u32.to_le_bytes().to_vec(), strb("s")]))
    );
}

#[test]
fn init_describe_digest_shutdown() {
    let _g = serial();
    {
        let s = Session::start();
        assert_eq!(s.describe["format"], 5);
        assert!(s.ids.contains_key("AddOne"));
        let mut d = [0u8; 32];
        assert_eq!(unsafe { (s.api.digest)(d.as_mut_ptr(), 32) }, 32);
        assert_ne!(d, [0u8; 32]);
        // A second init while running.
        let rc = unsafe {
            (s.api.init)(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, ALREADY);
    }
    // Init again after shutdown.
    let s = Session::start();
    assert_eq!(s.sync("AddOne", &arg(i64b(1))).2, i64b(2));
}

#[test]
fn sync_round_trips() {
    let _g = serial();
    let s = Session::start();
    round_trips(&s, true);
}

#[test]
fn async_round_trips() {
    let _g = serial();
    let s = Session::start();
    round_trips(&s, false);
}

#[test]
fn throws_and_panics() {
    let _g = serial();
    let s = Session::start();
    for sync in [true, false] {
        let (status, bytes) = if sync {
            let (_, r, b) = s.sync("Thrower", &arg(i64b(7)));
            (r.status, b)
        } else {
            s.call_async("Thrower", &arg(i64b(7)))
        };
        assert_eq!(status, THREW);
        // Listed instance (tag 10, the throws type lists it):
        // `Boom { code: 7, why: "bad" }`, type id then the fields typed.
        let boom = s.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["qualified_name"] == "Boom")
            .unwrap()["id"]
            .as_u64()
            .unwrap() as u32;
        let mut want = vec![10];
        want.extend(boom.to_le_bytes());
        want.extend(cat(&[i64b(7), strb("bad")]));
        assert!(
            bytes.starts_with(&want),
            "sync={sync}: got {bytes:?}, want prefix {want:?}"
        );
        let trace_bytes = &bytes[want.len()..];
        let frames = u32::from_le_bytes(trace_bytes[..4].try_into().unwrap());
        assert!(frames >= 1, "sync={sync}: expected stack trace frames");

        let (status, bytes) = if sync {
            let (_, r, b) = s.sync("Panicker", &arg(i64b(1)));
            (r.status, b)
        } else {
            s.call_async("Panicker", &arg(i64b(1)))
        };
        assert_eq!(status, PANICKED);
        let div_zero = s.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["qualified_name"] == "baml.panics.DivisionByZero")
            .unwrap()["id"]
            .as_u64()
            .unwrap() as u32;
        // `baml.panics.DivisionByZero { dividend: int | bigint }` with `dividend = 1`
        // (union member 0 = int, 1i64).
        let mut want = vec![10];
        want.extend(div_zero.to_le_bytes());
        want.extend(0u32.to_le_bytes());
        want.extend(i64b(1));
        assert!(
            bytes.starts_with(&want),
            "sync={sync}: got {bytes:?}, want prefix {want:?}"
        );
        let trace_bytes = &bytes[want.len()..];
        let frames = u32::from_le_bytes(trace_bytes[..4].try_into().unwrap());
        assert!(frames >= 1, "sync={sync}: expected stack trace frames");
    }
}

#[test]
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn a_function_that_waits() {
    let _g = serial();
    let s = Session::start();
    let t = Instant::now();
    assert_eq!(
        s.call_async("Sleeper", &arg(i64b(50))),
        (RETURNED, i64b(50))
    );
    assert!(t.elapsed() >= Duration::from_millis(50));
    // Several at once overlap: 8 sleeps of 200 ms finish well under 8 x 200 ms.
    let t = Instant::now();
    let ids: Vec<u64> = (0..8)
        .map(|_| s.start_call("Sleeper", &arg(i64b(200))))
        .collect();
    for _ in &ids {
        let (ev, bytes) = s.next_event(Duration::from_secs(30)).unwrap();
        assert_eq!((ev.status, bytes), (RETURNED, i64b(200)));
    }
    assert!(
        t.elapsed() < Duration::from_millis(1200),
        "{:?}",
        t.elapsed()
    );
    // Through call_sync: the call waits on a worker while this thread blocks.
    let (rc, r, b) = s.sync("Sleeper", &arg(i64b(20)));
    assert_eq!((rc, r.status, b), (OK, RETURNED, i64b(20)));
    // Cancel ends a waiting call with Cancelled.
    let id = s.start_call("Sleeper", &arg(i64b(10_000)));
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(unsafe { (s.api.cancel)(id) }, OK);
    let (ev, _) = s
        .next_event(Duration::from_secs(5))
        .expect("cancelled event");
    assert_eq!((ev.call, ev.status), (id, CANCELLED));
}

#[test]
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn host_callback() {
    let _g = serial();
    let s = Session::start();
    // `CallBack(f, x)` returns `f(x) + 1`; the host's `f` doubles.
    let args = cat(&[
        arg(cat(&[vec![1], 77u64.to_le_bytes().to_vec()])),
        arg(i64b(20)),
    ]);
    // Async: a HOST_CALL event, answered with host_reply.
    let id = s.start_call("CallBack", &args);
    let (ev, bytes) = s.next_event(Duration::from_secs(10)).expect("host call");
    assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 77));
    assert_eq!(
        bytes,
        cat(&[1u32.to_le_bytes().to_vec(), vec![2], i64b(20)])
    );
    let reply = cat(&[vec![2], i64b(40)]);
    assert_eq!(
        unsafe { (s.api.host_reply)(ev.reply, 0, reply.as_ptr(), reply.len()) },
        OK
    );
    let (ev, bytes) = s.next_event(Duration::from_secs(10)).expect("finished");
    assert_eq!(
        (ev.kind, ev.status, bytes),
        (EVENT_FINISHED, RETURNED, i64b(41))
    );
    // Sync: call_sync returns HOST_CALL; reply_sync answers and returns the result.
    let (rc, r, bytes) = s.sync("CallBack", &args);
    assert_eq!((rc, r.host_fn), (HOST_CALL, 77));
    assert_eq!(
        bytes,
        cat(&[1u32.to_le_bytes().to_vec(), vec![2], i64b(20)])
    );
    let mut out = vec![0u8; 256];
    let mut r2 = LibResult::default();
    let reply = cat(&[vec![2], i64b(5)]);
    let rc = unsafe {
        (s.api.reply_sync)(
            r.reply,
            0,
            reply.as_ptr(),
            reply.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut r2,
        )
    };
    assert_eq!((rc, r2.status), (OK, RETURNED));
    assert_eq!(&out[..r2.len as usize], &i64b(6)[..]);
}

#[test]
fn many_calls_from_many_threads() {
    let _g = serial();
    let s = Session::start();
    std::thread::scope(|sc| {
        for t in 0..8i64 {
            let s = &s;
            sc.spawn(move || {
                for i in 0..200i64 {
                    let n = t * 1000 + i;
                    let (rc, r, b) = s.sync("AddOne", &arg(i64b(n)));
                    assert_eq!((rc, r.status, b), (OK, RETURNED, i64b(n + 1)));
                    let o = outer(&format!("n{n}"), "l", n, &["t"]);
                    let (_, r, b) = s.sync("EchoOuter", &arg(o.clone()));
                    assert_eq!((r.status, b), (RETURNED, o));
                }
            });
        }
    });
}
