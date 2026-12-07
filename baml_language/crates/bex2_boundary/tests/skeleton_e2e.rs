//! Phase 0 walking skeleton: packs `tests/fixtures/skeleton.baml` with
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
//! On targets other than aarch64 the runtime cannot switch tasks: only the
//! tests whose functions never wait run there.
#![cfg(unix)]
// Some helpers serve only the aarch64 tests.
#![cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
#![allow(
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

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use libloading::{Library, Symbol};

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct LibResult {
    call: u64,
    status: u32,
    kind: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct LibEvent {
    call: u64,
    kind: u32,
    status: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

const RETURNED: u32 = 0;
const THREW: u32 = 1;
const PANICKED: u32 = 2;
const CANCELLED: u32 = 4;
const OK: i32 = 0;
const EMPTY: i32 = 2;
const ALREADY: i32 = 3;
const HOST_CALL: i32 = 6;
const EVENT_FINISHED: u32 = 1;
const EVENT_HOST_CALL: u32 = 2;

fn workspace_target() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
}

fn env_path(var: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(var).map_or(default, PathBuf::from)
}

/// Packs the fixture once per process and loads it (never unloaded:
/// dlclose after shutdown is not supported).
fn lib() -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(|| {
        let target = workspace_target();
        let cli = env_path("BAML_CLI", target.join("baml-cli"));
        let boundary = env_path("BAML_BOUNDARY_LIB", target.join("libbex2_boundary.a"));
        let std_dir = env_path("BAML_NATIVE_STD_LIB_DIR", target);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/skeleton.baml");
        let out_dir =
            std::env::temp_dir().join(format!("bex2-boundary-skel-{}", std::process::id()));
        std::fs::create_dir_all(&out_dir).unwrap();
        let out = out_dir.join(if cfg!(target_os = "macos") {
            "libskel.dylib"
        } else {
            "libskel.so"
        });
        let st = Command::new(&cli)
            .args([
                "pack",
                "--agent-skill-check",
                "off",
                "--native",
                "--shared",
                "--file",
            ])
            .arg(&fixture)
            .arg("-o")
            .arg(&out)
            .arg("--boundary-lib")
            .arg(&boundary)
            .arg("--std-lib-dir")
            .arg(&std_dir)
            .output()
            .expect("run baml-cli");
        assert!(
            st.status.success(),
            "pack failed:\n{}",
            String::from_utf8_lossy(&st.stderr)
        );
        // SAFETY: a library we just built; it runs no code at load time that we
        // do not control.
        unsafe { Library::new(&out).unwrap() }
    })
}

/// The library is one per process: tests take turns.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static M: Mutex<()> = Mutex::new(());
    M.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

struct Api {
    init: Symbol<'static, unsafe extern "C" fn(*const u8, *mut u8, usize, *mut usize) -> i32>,
    shutdown: Symbol<'static, unsafe extern "C" fn()>,
    describe: Symbol<'static, unsafe extern "C" fn(*mut u8, usize) -> usize>,
    digest: Symbol<'static, unsafe extern "C" fn(*mut u8, usize) -> usize>,
    call: Symbol<'static, unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64>,
    call_sync: Symbol<
        'static,
        unsafe extern "C" fn(
            u32,
            u64,
            *const u8,
            usize,
            u64,
            *mut u8,
            usize,
            *mut LibResult,
        ) -> i32,
    >,
    reply_sync: Symbol<
        'static,
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut LibResult) -> i32,
    >,
    host_reply: Symbol<'static, unsafe extern "C" fn(u64, u32, *const u8, usize) -> i32>,
    cancel: Symbol<'static, unsafe extern "C" fn(u64) -> i32>,
    wake_fd: Symbol<'static, unsafe extern "C" fn() -> i32>,
    next_event: Symbol<'static, unsafe extern "C" fn(*mut LibEvent, *mut u8, usize) -> i32>,
}

fn api() -> Api {
    let l = lib();
    // SAFETY: the signatures of `baml_lib.h`.
    unsafe {
        Api {
            init: l.get(b"baml_lib_init").unwrap(),
            shutdown: l.get(b"baml_lib_shutdown").unwrap(),
            describe: l.get(b"baml_lib_describe").unwrap(),
            digest: l.get(b"baml_lib_interface_digest").unwrap(),
            call: l.get(b"baml_lib_call").unwrap(),
            call_sync: l.get(b"baml_lib_call_sync").unwrap(),
            reply_sync: l.get(b"baml_lib_reply_sync").unwrap(),
            host_reply: l.get(b"baml_lib_host_reply").unwrap(),
            cancel: l.get(b"baml_lib_cancel").unwrap(),
            wake_fd: l.get(b"baml_lib_wake_fd").unwrap(),
            next_event: l.get(b"baml_lib_next_event").unwrap(),
        }
    }
}

/// A started library and its function ids.
struct Session {
    api: Api,
    ids: std::collections::HashMap<String, u64>,
    describe: serde_json::Value,
}

impl Session {
    fn start() -> Self {
        let api = api();
        let mut err = vec![0u8; 4096];
        let mut n = 0usize;
        // SAFETY: valid buffers.
        let rc = unsafe { (api.init)(std::ptr::null(), err.as_mut_ptr(), err.len(), &raw mut n) };
        assert_eq!(rc, OK, "init: {}", String::from_utf8_lossy(&err[..n]));
        let len = unsafe { (api.describe)(std::ptr::null_mut(), 0) };
        let mut buf = vec![0u8; len];
        unsafe { (api.describe)(buf.as_mut_ptr(), buf.len()) };
        let describe: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        let ids = describe["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                (
                    f["name"].as_str().unwrap().to_string(),
                    f["id"].as_u64().unwrap(),
                )
            })
            .collect();
        Self { api, ids, describe }
    }

    fn id(&self, name: &str) -> u64 {
        self.ids[name]
    }

    /// `call_sync`; returns `(rc, result, bytes)`.
    fn sync(&self, name: &str, args: &[u8]) -> (i32, LibResult, Vec<u8>) {
        let mut out = vec![0u8; 1 << 16];
        let mut r = LibResult::default();
        let rc = unsafe {
            (self.api.call_sync)(
                0,
                self.id(name),
                args.as_ptr(),
                args.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut r,
            )
        };
        out.truncate(r.len as usize);
        (rc, r, out)
    }

    fn start_call(&self, name: &str, args: &[u8]) -> u64 {
        let id = unsafe { (self.api.call)(0, self.id(name), args.as_ptr(), args.len(), 0) };
        assert_ne!(id, 0);
        id
    }

    /// Waits on the wake fd for the next event (at most `timeout`).
    fn next_event(&self, timeout: Duration) -> Option<(LibEvent, Vec<u8>)> {
        let fd = unsafe { (self.api.wake_fd)() };
        assert!(fd >= 0);
        let deadline = Instant::now() + timeout;
        loop {
            let mut ev = LibEvent::default();
            let mut buf = vec![0u8; 1 << 16];
            let rc = unsafe { (self.api.next_event)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
            if rc == OK {
                buf.truncate(ev.len as usize);
                return Some((ev, buf));
            }
            assert_eq!(rc, EMPTY);
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let mut p = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&raw mut p, 1, left.as_millis().min(1000) as i32) };
        }
    }

    /// Runs an async call to its FINISHED event (answering no host calls).
    fn call_async(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        let id = self.start_call(name, args);
        let (ev, bytes) = self.next_event(Duration::from_secs(30)).expect("event");
        assert_eq!(ev.kind, EVENT_FINISHED);
        assert_eq!(ev.call, id);
        (ev.status, bytes)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { (self.api.shutdown)() };
    }
}

// ---- byte builders ----

fn i64b(v: i64) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}
fn strb(s: &str) -> Vec<u8> {
    let mut v = (s.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v
}
fn arg(v: Vec<u8>) -> Vec<u8> {
    let mut a = vec![1u8];
    a.extend(v);
    a
}
fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}
/// `Outer { name, inner: Inner { label, n }, tags }` in the typed form.
fn outer(name: &str, label: &str, n: i64, tags: &[&str]) -> Vec<u8> {
    let mut v = cat(&[strb(name), strb(label), i64b(n)]);
    v.extend((tags.len() as u32).to_le_bytes());
    for t in tags {
        v.extend(strb(t));
    }
    v
}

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
        // Unlisted instance (tag 13): `Boom { code: 7, why: "bad" }`.
        let mut want = vec![13];
        want.extend(strb("Boom"));
        want.extend(2u32.to_le_bytes());
        want.extend(cat(&[
            strb("code"),
            vec![2],
            i64b(7),
            strb("why"),
            vec![4],
            strb("bad"),
        ]));
        assert_eq!(bytes, want, "sync={sync}");

        let (status, bytes) = if sync {
            let (_, r, b) = s.sync("Panicker", &arg(i64b(1)));
            (r.status, b)
        } else {
            s.call_async("Panicker", &arg(i64b(1)))
        };
        assert_eq!(status, PANICKED);
        let mut want = vec![13];
        want.extend(strb("baml.panics.DivisionByZero"));
        want.extend(0u32.to_le_bytes());
        assert_eq!(bytes, want, "sync={sync}");
    }
}

#[test]
#[cfg(target_arch = "aarch64")]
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
#[cfg(target_arch = "aarch64")]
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
