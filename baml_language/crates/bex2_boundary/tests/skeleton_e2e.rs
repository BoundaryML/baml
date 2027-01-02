//! The smallest end-to-end check: packs `tests/fixtures/skeleton.baml` with
//! `baml build --shared` and drives the library through its C functions
//! (Format v7 flat slots + live handles), from a Rust host loading it with `dlopen`.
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

fn alloc_outer(s: &Session, name: &str, label: &str, n: i64, tags: &[&str]) -> u64 {
    let inner_tid = s.type_id("Inner");
    let outer_tid = s.type_id("Outer");
    let inner_h = s.alloc(inner_tid, &args_of(&[slot_str(label), slot_int(n)]));
    let tag_slots: Vec<Vec<u8>> = tags.iter().map(|t| slot_str(t)).collect();
    let tags_h = s.alloc_typed(
        r#"{"kind":"list","of":{"kind":"string"}}"#,
        &args_of(&tag_slots),
    );
    let outer_h = s.alloc(
        outer_tid,
        &args_of(&[slot_str(name), slot_handle(inner_h), slot_handle(tags_h)]),
    );
    assert_eq!(s.release(inner_h), OK);
    assert_eq!(s.release(tags_h), OK);
    outer_h
}

fn assert_outer(s: &Session, h: u64, name: &str, label: &str, n: i64, tags: &[&str]) {
    let inner_tid = s.type_id("Inner");
    let outer_tid = s.type_id("Outer");
    assert_eq!(read_slot_str(&s.field_get(h, outer_tid, 0)), name);
    let (inner_h, inner_kind, got_inner_tid) = read_ref_handle(&s.field_get(h, outer_tid, 1));
    assert_eq!((inner_kind, got_inner_tid), (KIND_INSTANCE, inner_tid));
    assert_eq!(read_slot_str(&s.field_get(inner_h, inner_tid, 0)), label);
    assert_eq!(read_slot_int(&s.field_get(inner_h, inner_tid, 1)), n);
    assert_eq!(s.release(inner_h), OK);

    let (tags_h, tags_kind, _) = read_ref_handle(&s.field_get(h, outer_tid, 2));
    assert_eq!(tags_kind, KIND_LIST);
    assert_eq!(s.list_len(tags_h), tags.len() as u64);
    for (i, want) in tags.iter().enumerate() {
        assert_eq!(read_slot_str(&s.list_get(tags_h, i as u64)), *want);
    }
    assert_eq!(s.release(tags_h), OK);
}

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
    assert_eq!(
        run("AddOne", args_of(&[slot_int(41)])),
        (RETURNED, slot_int(42))
    );
    assert_eq!(
        run("Greet", args_of(&[slot_str("Ada")])),
        (RETURNED, slot_str("hello Ada"))
    );

    let (st, bytes) = run("MakeOuter", args_of(&[slot_str("z"), slot_int(3)]));
    assert_eq!(st, RETURNED);
    let (h, kind, tid) = read_ref_handle(&bytes);
    assert_eq!((kind, tid), (KIND_INSTANCE, s.type_id("Outer")));
    assert_outer(s, h, "z", "in", 3, &["a", "z"]);
    assert_eq!(s.release(h), OK);

    let o_h = alloc_outer(s, "q", "lbl", -7, &["x", "y", "z"]);
    let (st, bytes) = run("EchoOuter", args_of(&[slot_handle(o_h)]));
    assert_eq!(st, RETURNED);
    let (ret_h, kind, tid) = read_ref_handle(&bytes);
    assert_eq!((kind, tid), (KIND_INSTANCE, s.type_id("Outer")));
    assert_eq!(ret_h, o_h, "1:1 heap identity");
    assert_outer(s, ret_h, "q", "lbl", -7, &["x", "y", "z"]);
    assert_eq!(s.release(ret_h), OK);
    assert_eq!(s.release(o_h), OK);

    let list_h = s.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2), slot_int(3), slot_int(4)]),
    );
    assert_eq!(
        run("SumList", args_of(&[slot_handle(list_h)])),
        (RETURNED, slot_int(10))
    );
    assert_eq!(s.release(list_h), OK);

    let mut map_payload = 2u32.to_le_bytes().to_vec();
    map_payload.extend(slot_str("a"));
    map_payload.extend(slot_int(2));
    map_payload.extend(slot_str("b"));
    map_payload.extend(slot_int(5));
    let map_h = s.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &map_payload,
    );
    let (st, bytes) = run("Doubles", args_of(&[slot_handle(map_h)]));
    assert_eq!(st, RETURNED);
    let (out_map_h, out_kind, _) = read_ref_handle(&bytes);
    assert_eq!(out_kind, KIND_MAP);
    let mut want_entries = 2u32.to_le_bytes().to_vec();
    want_entries.extend(slot_str("a"));
    want_entries.extend(slot_int(4));
    want_entries.extend(slot_str("b"));
    want_entries.extend(slot_int(10));
    assert_eq!(s.map_entries(out_map_h), want_entries);
    assert_eq!(s.release(out_map_h), OK);
    assert_eq!(s.release(map_h), OK);

    assert_eq!(
        run("MaybeLen", args_of(&[slot_str("abcd")])),
        (RETURNED, slot_int(4))
    );
    assert_eq!(
        run("MaybeLen", args_of(&[slot_null()])),
        (RETURNED, slot_null())
    );
    assert_eq!(
        run("Pick", args_of(&[slot_int(9)])),
        (RETURNED, slot_int(9))
    );
    assert_eq!(
        run("Pick", args_of(&[slot_str("s")])),
        (RETURNED, slot_str("s"))
    );
}

#[test]
fn init_describe_digest_shutdown() {
    let _g = serial();
    {
        let s = Session::start();
        assert_eq!(s.describe["format"], 7);
        assert!(s.ids.contains_key("AddOne"));
        let mut d = [0u8; 32];
        assert_eq!(unsafe { (s.api.digest)(d.as_mut_ptr(), 32) }, 32);
        assert_ne!(d, [0u8; 32]);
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
    let s = Session::start();
    assert_eq!(s.sync("AddOne", &args_of(&[slot_int(1)])).2, slot_int(2));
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
            let (_, r, b) = s.sync("Thrower", &args_of(&[slot_int(7)]));
            (r.status, b)
        } else {
            s.call_async("Thrower", &args_of(&[slot_int(7)]))
        };
        assert_eq!(status, THREW);
        let boom = s.type_id("Boom");
        let (err_h, err_kind, err_tid) = read_ref_handle(&bytes);
        assert_eq!((err_kind, err_tid), (KIND_INSTANCE, boom));
        assert_eq!(read_slot_int(&s.field_get(err_h, boom, 0)), 7);
        assert_eq!(read_slot_str(&s.field_get(err_h, boom, 1)), "bad");
        assert_eq!(s.release(err_h), OK);
        let trace_bytes = &bytes[14..];
        let frames = u32::from_le_bytes(trace_bytes[..4].try_into().unwrap());
        assert!(frames >= 1, "sync={sync}: expected stack trace frames");

        let (status, bytes) = if sync {
            let (_, r, b) = s.sync("Panicker", &args_of(&[slot_int(1)]));
            (r.status, b)
        } else {
            s.call_async("Panicker", &args_of(&[slot_int(1)]))
        };
        assert_eq!(status, PANICKED);
        let mut want = vec![SLOT_PANIC_RECORD];
        want.extend(strb("baml.panics.DivisionByZero"));
        want.extend(1u32.to_le_bytes());
        want.extend(strb("dividend"));
        want.extend(slot_int(1));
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
        s.call_async("Sleeper", &args_of(&[slot_int(50)])),
        (RETURNED, slot_int(50))
    );
    assert!(t.elapsed() >= Duration::from_millis(50));
    let t = Instant::now();
    let ids: Vec<u64> = (0..8)
        .map(|_| s.start_call("Sleeper", &args_of(&[slot_int(200)])))
        .collect();
    for _ in &ids {
        let (ev, bytes) = s.next_event(Duration::from_secs(30)).unwrap();
        assert_eq!((ev.status, bytes), (RETURNED, slot_int(200)));
    }
    assert!(
        t.elapsed() < Duration::from_millis(1200),
        "{:?}",
        t.elapsed()
    );
    let (rc, r, b) = s.sync("Sleeper", &args_of(&[slot_int(20)]));
    assert_eq!((rc, r.status, b), (OK, RETURNED, slot_int(20)));
    let id = s.start_call("Sleeper", &args_of(&[slot_int(10_000)]));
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
    let args = args_of(&[slot_host_fn(77), slot_int(20)]);
    let id = s.start_call("CallBack", &args);
    let (ev, bytes) = s.next_event(Duration::from_secs(10)).expect("host call");
    assert_eq!((ev.kind, ev.call, ev.host_fn), (EVENT_HOST_CALL, id, 77));
    assert_eq!(bytes, args_of(&[slot_int(20)]));
    let reply = slot_int(40);
    assert_eq!(
        unsafe { (s.api.host_reply)(ev.reply, 0, reply.as_ptr(), reply.len()) },
        OK
    );
    let (ev, bytes) = s.next_event(Duration::from_secs(10)).expect("finished");
    assert_eq!(
        (ev.kind, ev.status, bytes),
        (EVENT_FINISHED, RETURNED, slot_int(41))
    );
    let (rc, r, bytes) = s.sync("CallBack", &args);
    assert_eq!((rc, r.host_fn), (HOST_CALL, 77));
    assert_eq!(bytes, args_of(&[slot_int(20)]));
    let mut out = vec![0u8; 256];
    let mut r2 = LibResult::default();
    let reply = slot_int(5);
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
    assert_eq!(&out[..r2.len as usize], &slot_int(6)[..]);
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
                    let (rc, r, b) = s.sync("AddOne", &args_of(&[slot_int(n)]));
                    assert_eq!((rc, r.status, b), (OK, RETURNED, slot_int(n + 1)));
                    let o_h = alloc_outer(s, &format!("n{n}"), "l", n, &["t"]);
                    let (_, r, b) = s.sync("EchoOuter", &args_of(&[slot_handle(o_h)]));
                    assert_eq!(r.status, RETURNED);
                    let (ret_h, _, _) = read_ref_handle(&b);
                    assert_eq!(ret_h, o_h);
                    assert_outer(s, ret_h, &format!("n{n}"), "l", n, &["t"]);
                    assert_eq!(s.release(ret_h), OK);
                    assert_eq!(s.release(o_h), OK);
                }
            });
        }
    });
}
