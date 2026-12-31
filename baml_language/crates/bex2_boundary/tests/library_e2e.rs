//! The outer half end to end: lifecycle, statuses,
//! deadlines, cancel, admission, `take`, events and the wake descriptor,
//! the sync slot and replies, shutdown and restart, stats, `pack --shared`
//! (exported symbols, a program with its own Rust crate). Only scalars,
//! strings and classes cross; the codec has tests of its own.
//!
//! Each test packs the fixture it needs from `tests/fixtures` with
//! `baml pack --native --shared` and loads it with `dlopen`; several
//! libraries live in one process (each has its own runtime). Needs the same
//! prebuilt pieces as the other e2e tests (`tests/run-skeleton.sh`):
//! `BAML_CLI`, `BAML_BOUNDARY_LIB`, `BAML_NATIVE_STD_LIB_DIR`.
//!
//! Tests whose functions wait (sleep, await, spawn, host calls) run where
//! the runtime switches tasks (aarch64, x86-64 System V): elsewhere every
//! call runs on the calling thread, and a function that may wait is refused.
#![cfg(all(unix, not(target_env = "musl")))]
#![cfg_attr(
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))),
    allow(dead_code, unused_imports)
)]
#![allow(
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::undocumented_unsafe_blocks,
    clippy::too_many_lines,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::struct_field_names,
    unsafe_code
)]

mod tmpdirs;

use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value as Json, json};

// ============================================================================
// Packing
// ============================================================================

fn workspace_target() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
}

fn env_path(var: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(var).map_or(default, PathBuf::from)
}

fn library_file(name: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("lib{name}.dylib")
    } else {
        format!("lib{name}.so")
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Runs `baml pack --native --shared` on `source` (a file) into a library
/// named `lib<name>`; returns the library path and the command's output.
fn pack_with(name: &str, source: &Path, extra: &[OsString]) -> (PathBuf, std::process::Output) {
    pack_with_env(name, source, extra, &[])
}

fn pack_with_env(
    name: &str,
    source: &Path,
    extra: &[OsString],
    env: &[(&str, &str)],
) -> (PathBuf, std::process::Output) {
    let target = workspace_target();
    let cli = env_path("BAML_CLI", target.join("baml-cli"));
    let boundary = env_path("BAML_BOUNDARY_LIB", target.join("libbex2_boundary.a"));
    let std_dir = env_path("BAML_NATIVE_STD_LIB_DIR", target);
    let dir = match std::env::var_os("BAML_LIB_E2E_PACKED") {
        Some(d) => PathBuf::from(d).join(name),
        // `library_e2e/<pid>/<name>`: one directory per run.
        None => tmpdirs::run_dir(
            &PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("library_e2e"),
            "",
        )
        .join(name),
    };
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join(library_file(name));
    let res = Command::new(&cli)
        .args(["build", "--shared", "--file"])
        .arg(source)
        .arg("-o")
        .arg(&out)
        .args(
            (!extra.iter().any(|a| a == "--boundary-lib"))
                .then(|| [OsString::from("--boundary-lib"), boundary.into_os_string()])
                .into_iter()
                .flatten(),
        )
        .args(
            (!extra.iter().any(|a| a == "--std-lib-dir"))
                .then(|| [OsString::from("--std-lib-dir"), std_dir.into_os_string()])
                .into_iter()
                .flatten(),
        )
        .args(extra)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .envs(env.iter().copied())
        .output()
        .expect("run baml-cli");
    (out, res)
}

/// Packs `tests/fixtures/<fixture_name>` into `lib<name>` (once per name and
/// process; one name per library instance, since a path loads once).
/// `$BAML_LIB_E2E_PACKED=<dir>` (for loops that run one test many times):
/// a library already packed there is used again, else it is packed there.
/// The loop warms the directory with one run first; runs in parallel then
/// only read it. Pack each stress mode's libraries in a directory of its own
/// (`BAML_NATIVE_CHECKED` changes how a program compiles).
fn pack(name: &str, fixture_name: &str) -> PathBuf {
    static DONE: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let done = DONE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(p) = done.lock().unwrap().get(name) {
        return p.clone();
    }
    let packed = std::env::var_os("BAML_LIB_E2E_PACKED")
        .map(|d| PathBuf::from(d).join(name).join(library_file(name)));
    if let Some(p) = packed.as_ref().filter(|p| p.exists()) {
        done.lock().unwrap().insert(name.to_string(), p.clone());
        return p.clone();
    }
    let (out, res) = pack_with(name, &fixture(fixture_name), &[]);
    assert!(
        res.status.success(),
        "pack {name} failed:\n{}",
        String::from_utf8_lossy(&res.stderr)
    );
    done.lock().unwrap().insert(name.to_string(), out.clone());
    out
}

// ============================================================================
// A small host: the C functions, an event dispatcher
// ============================================================================

const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const EMPTY: i32 = 2;
const ALREADY: i32 = 3;
const UNKNOWN_CALL: i32 = 4;
const HOST_CALL: i32 = 6;
const UNKNOWN_REPLY: i32 = 7;
const WRONG_REPLY: i32 = 8;
const ERR_NOT_INITIALIZED: i32 = -1;
const ERR_INVALID_ARGUMENT: i32 = -2;
const ERR_INIT_FAILED: i32 = -3;

const RETURNED: u32 = 0;
const THREW: u32 = 1;
const PANICKED: u32 = 2;
const EXITED: u32 = 3;
const CANCELLED: u32 = 4;
const TIMED_OUT: u32 = 5;
const REFUSED: u32 = 6;

const EVENT_FINISHED: u32 = 1;
const EVENT_HOST_CALL: u32 = 2;

#[repr(C)]
struct Config {
    size: u32,
    workers: u32,
    max_calls: u32,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct Res {
    call: u64,
    status: u32,
    kind: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
struct Ev {
    call: u64,
    kind: u32,
    status: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

type InitFn = unsafe extern "C" fn(*const Config, *mut u8, usize, *mut usize) -> i32;
type ShutdownFn = unsafe extern "C" fn();
type DocFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
type CallFn = unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64;
type CallSyncFn =
    unsafe extern "C" fn(u32, u64, *const u8, usize, u64, *mut u8, usize, *mut Res) -> i32;
type ReplySyncFn =
    unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut Res) -> i32;
type HostReplyFn = unsafe extern "C" fn(u64, u32, *const u8, usize) -> i32;
type TakeFn = unsafe extern "C" fn(u64, *mut u8, usize, *mut usize) -> i32;
type CancelFn = unsafe extern "C" fn(u64) -> i32;
type WakeFdFn = unsafe extern "C" fn() -> i32;
type NextEventFn = unsafe extern "C" fn(*mut Ev, *mut u8, usize) -> i32;

/// A host function for tests: gets the argument bytes, returns `(status,
/// bytes)` to reply, or `None` to never reply.
type HostFnImpl = Arc<dyn Fn(&[u8]) -> Option<(u32, Vec<u8>)> + Send + Sync>;

struct Host {
    /// Never closed: dlclose after shutdown is not supported.
    #[allow(dead_code)]
    lib: std::mem::ManuallyDrop<libloading::Library>,
    init_fn: InitFn,
    shutdown_fn: ShutdownFn,
    call_fn: CallFn,
    call_sync_fn: CallSyncFn,
    reply_sync_fn: ReplySyncFn,
    host_reply_fn: HostReplyFn,
    take_fn: TakeFn,
    cancel_fn: CancelFn,
    wake_fd_fn: WakeFdFn,
    next_event_fn: NextEventFn,
    stats_fn: DocFn,
    describe: Json,
    ids: HashMap<String, u64>,
    /// Finished async calls, filled by the dispatcher thread.
    done: Mutex<HashMap<u64, (u32, Vec<u8>)>>,
    done_cv: Condvar,
    /// Host functions the dispatcher answers, by id.
    fn_impls: Mutex<HashMap<u64, HostFnImpl>>,
    /// `(call, reply, host_fn)` of every host call the dispatcher saw.
    seen_calls: Mutex<Vec<(u64, u64, u64)>>,
    /// Whether this host drains events (`load(_, true)`).
    dispatch: bool,
    /// The dispatcher thread of the running instance. `shutdown` stops and
    /// joins it and `init` starts a new one: the library's statics are per
    /// process, so a dispatcher left running across a restart polls the new
    /// instance too and can take the host call meant for this one's.
    dispatcher: Mutex<Option<thread::JoinHandle<()>>>,
    stop_dispatch: AtomicBool,
}

impl Host {
    /// Loads and initializes a library with `$BAML_WORKERS` workers (the
    /// stress modes set it), else 4. `dispatch`: start a thread that drains
    /// events into `done` (tests that read events by hand pass `false`).
    fn load(path: &Path, dispatch: bool) -> Arc<Self> {
        let workers = if std::env::var_os("BAML_WORKERS").is_some() {
            0
        } else {
            4
        };
        Self::load_with(path, dispatch, workers, 0)
    }

    fn load_with(path: &Path, dispatch: bool, workers: u32, max_calls: u32) -> Arc<Self> {
        let lib = unsafe { libloading::Library::new(path) }.expect("load library");
        let host = unsafe {
            let init: InitFn = *lib.get(b"baml_lib_init").unwrap();
            let describe: DocFn = *lib.get(b"baml_lib_describe").unwrap();
            let cfg = Config {
                size: 12,
                workers,
                max_calls,
            };
            let mut err = vec![0u8; 1024];
            let mut err_len = 0usize;
            let rc = init(
                &raw const cfg,
                err.as_mut_ptr(),
                err.len(),
                &raw mut err_len,
            );
            assert!(
                rc == OK || rc == ALREADY,
                "init failed ({rc}): {}",
                String::from_utf8_lossy(&err[..err_len.min(err.len())])
            );
            let n = describe(std::ptr::null_mut(), 0);
            let mut buf = vec![0u8; n];
            assert_eq!(describe(buf.as_mut_ptr(), n), n);
            let describe: Json = serde_json::from_slice(&buf).expect("describe JSON");
            assert_eq!(describe["format"], 5, "a library of another format");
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
            Host {
                init_fn: init,
                shutdown_fn: *lib.get(b"baml_lib_shutdown").unwrap(),
                call_fn: *lib.get(b"baml_lib_call").unwrap(),
                call_sync_fn: *lib.get(b"baml_lib_call_sync").unwrap(),
                reply_sync_fn: *lib.get(b"baml_lib_reply_sync").unwrap(),
                host_reply_fn: *lib.get(b"baml_lib_host_reply").unwrap(),
                take_fn: *lib.get(b"baml_lib_take").unwrap(),
                cancel_fn: *lib.get(b"baml_lib_cancel").unwrap(),
                wake_fd_fn: *lib.get(b"baml_lib_wake_fd").unwrap(),
                next_event_fn: *lib.get(b"baml_lib_next_event").unwrap(),
                stats_fn: *lib.get(b"baml_lib_stats").unwrap(),
                lib: std::mem::ManuallyDrop::new(lib),
                describe,
                ids,
                done: Mutex::new(HashMap::new()),
                done_cv: Condvar::new(),
                fn_impls: Mutex::new(HashMap::new()),
                seen_calls: Mutex::new(Vec::new()),
                dispatch,
                dispatcher: Mutex::new(None),
                stop_dispatch: AtomicBool::new(false),
            }
        };
        let host = Arc::new(host);
        if dispatch {
            host.start_dispatcher();
        }
        host
    }

    fn start_dispatcher(self: &Arc<Self>) {
        self.stop_dispatch.store(false, Ordering::SeqCst);
        let h = Arc::clone(self);
        let t = thread::Builder::new()
            .name("event-dispatcher".into())
            .spawn(move || h.dispatch_loop())
            .unwrap();
        *self.dispatcher.lock().unwrap() = Some(t);
    }

    fn stats(&self) -> Json {
        // The length can change between two calls: copy again while it grew.
        unsafe {
            let mut buf = vec![0u8; 256];
            loop {
                let n = (self.stats_fn)(buf.as_mut_ptr(), buf.len());
                if n == 0 {
                    return Json::Null;
                }
                if n <= buf.len() {
                    buf.truncate(n);
                    return serde_json::from_slice(&buf).unwrap();
                }
                buf.resize(n + 64, 0);
            }
        }
    }

    fn id(&self, name: &str) -> u64 {
        *self
            .ids
            .get(name)
            .unwrap_or_else(|| panic!("no function `{name}`"))
    }

    fn dispatch_loop(&self) {
        let mut buf = vec![0u8; 64];
        while !self.stop_dispatch.load(Ordering::SeqCst) {
            let fd = unsafe { (self.wake_fd_fn)() };
            if fd < 0 {
                // Shutting down: `shutdown` stops this thread next.
                thread::sleep(Duration::from_millis(20));
                continue;
            }
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            unsafe { libc::poll(&raw mut pfd, 1, 100) };
            loop {
                let mut ev = Ev::default();
                let rc = unsafe { (self.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
                match rc {
                    OK => {
                        let bytes = buf[..ev.len as usize].to_vec();
                        match ev.kind {
                            EVENT_HOST_CALL => {
                                self.seen_calls
                                    .lock()
                                    .unwrap()
                                    .push((ev.call, ev.reply, ev.host_fn));
                                let f = self.fn_impls.lock().unwrap().get(&ev.host_fn).cloned();
                                if let Some((st, out)) = f.and_then(|f| f(&bytes)) {
                                    let _ = self.host_reply(ev.reply, st, &out);
                                }
                            }
                            EVENT_FINISHED => {
                                self.done
                                    .lock()
                                    .unwrap()
                                    .insert(ev.call, (ev.status, bytes));
                            }
                            _ => {}
                        }
                        self.done_cv.notify_all();
                    }
                    TOO_SMALL => buf.resize(ev.len as usize, 0),
                    EMPTY | ERR_NOT_INITIALIZED => break,
                    other => panic!("next_event returned {other}"),
                }
            }
        }
    }

    fn call_t(&self, name: &str, args: &[u8], timeout_ms: u64) -> u64 {
        let id = unsafe { (self.call_fn)(0, self.id(name), args.as_ptr(), args.len(), timeout_ms) };
        assert_ne!(id, 0);
        id
    }

    fn call(&self, name: &str, args: &[u8]) -> u64 {
        self.call_t(name, args, 0)
    }

    fn wait(&self, call: u64, timeout: Duration) -> (u32, Vec<u8>) {
        let deadline = Instant::now() + timeout;
        let mut done = self.done.lock().unwrap();
        loop {
            if let Some(r) = done.remove(&call) {
                return r;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                drop(done);
                let stats = self.stats();
                panic!("call {call} did not finish in {timeout:?}; stats {stats}");
            }
            done = self.done_cv.wait_timeout(done, left).unwrap().0;
        }
    }

    fn run(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        let c = self.call(name, args);
        self.wait(c, Duration::from_secs(120))
    }

    /// `call_sync` with a 256-byte buffer; a bigger result goes through `take`.
    fn sync_raw(&self, kind: u32, target: u64, args: &[u8], timeout_ms: u64) -> (u32, Vec<u8>) {
        let mut out = vec![0u8; 256];
        let mut res = Res::default();
        let rc = unsafe {
            (self.call_sync_fn)(
                kind,
                target,
                args.as_ptr(),
                args.len(),
                timeout_ms,
                out.as_mut_ptr(),
                out.len(),
                &raw mut res,
            )
        };
        match rc {
            OK => {
                out.truncate(res.len as usize);
                (res.status, out)
            }
            TOO_SMALL => {
                let mut big = vec![0u8; res.len as usize];
                let mut n = 0usize;
                let rc2 =
                    unsafe { (self.take_fn)(res.call, big.as_mut_ptr(), big.len(), &raw mut n) };
                assert_eq!(rc2, OK);
                assert_eq!(n, big.len());
                (res.status, big)
            }
            other => panic!("call_sync returned {other}"),
        }
    }

    fn sync(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        self.sync_raw(0, self.id(name), args, 0)
    }

    /// `call_sync` returning the code, the result record and the bytes.
    fn sync_rc(&self, name: &str, args: &[u8], timeout_ms: u64) -> (i32, Res, Vec<u8>) {
        let mut out = vec![0u8; 4096];
        let mut res = Res::default();
        let rc = unsafe {
            (self.call_sync_fn)(
                0,
                self.id(name),
                args.as_ptr(),
                args.len(),
                timeout_ms,
                out.as_mut_ptr(),
                out.len(),
                &raw mut res,
            )
        };
        out.truncate(res.len as usize);
        (rc, res, out)
    }

    fn reply_sync_rc(&self, reply: u64, status: u32, bytes: &[u8]) -> (i32, Res, Vec<u8>) {
        let mut out = vec![0u8; 4096];
        let mut res = Res::default();
        let rc = unsafe {
            (self.reply_sync_fn)(
                reply,
                status,
                bytes.as_ptr(),
                bytes.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut res,
            )
        };
        out.truncate(res.len as usize);
        (rc, res, out)
    }

    fn host_reply(&self, reply: u64, status: u32, bytes: &[u8]) -> i32 {
        unsafe { (self.host_reply_fn)(reply, status, bytes.as_ptr(), bytes.len()) }
    }

    fn add_host_fn(
        &self,
        id: u64,
        f: impl Fn(&[u8]) -> Option<(u32, Vec<u8>)> + Send + Sync + 'static,
    ) {
        self.fn_impls.lock().unwrap().insert(id, Arc::new(f));
    }

    /// Waits until `cond` holds.
    fn wait_for(&self, timeout: Duration, mut cond: impl FnMut(&Self) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if cond(self) {
                return true;
            }
            thread::sleep(Duration::from_millis(10));
        }
        cond(self)
    }

    /// The reply id of the first host call the dispatcher saw for `call`.
    fn reply_of(&self, call: u64) -> u64 {
        assert!(
            self.wait_for(Duration::from_secs(30), |h| {
                h.seen_calls.lock().unwrap().iter().any(|x| x.0 == call)
            }),
            "no host call for call {call}"
        );
        self.seen_calls
            .lock()
            .unwrap()
            .iter()
            .find(|x| x.0 == call)
            .unwrap()
            .1
    }

    fn release(&self, handle: u64) -> i32 {
        unsafe {
            let f: unsafe extern "C" fn(u64) -> i32 = *self.lib.get(b"baml_lib_release").unwrap();
            f(handle)
        }
    }

    /// A call through a function value (target kind 1), sync.
    fn call_value_sync(&self, handle: u64, args: &[u8], timeout_ms: u64) -> (u32, Vec<u8>) {
        self.sync_raw(1, handle, args, timeout_ms)
    }

    /// A call through a function value, async: its call id.
    fn call_value(&self, handle: u64, args: &[u8], timeout_ms: u64) -> u64 {
        let id = unsafe { (self.call_fn)(1, handle, args.as_ptr(), args.len(), timeout_ms) };
        assert_ne!(id, 0);
        id
    }

    /// A handle returned as the whole (typed) result of `name`.
    fn handle_from(&self, name: &str, args: &[u8]) -> u64 {
        let (st, bytes) = self.sync(name, args);
        assert_eq!(st, RETURNED, "{name}: {}", String::from_utf8_lossy(&bytes));
        u64::from_le_bytes(bytes[..8].try_into().unwrap())
    }

    fn func_json(&self, id: u64) -> &Json {
        &self.describe["functions"][id as usize]
    }

    fn type_id(&self, name: &str) -> u32 {
        self.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no type `{name}`"))["id"]
            .as_u64()
            .unwrap() as u32
    }

    fn cancel(&self, call: u64) -> i32 {
        unsafe { (self.cancel_fn)(call) }
    }

    /// Shuts the library down, then stops and joins the dispatcher (it
    /// drains events until the library is gone).
    fn shutdown(&self) {
        unsafe { (self.shutdown_fn)() };
        let t = self.dispatcher.lock().unwrap().take();
        if let Some(t) = t {
            self.stop_dispatch.store(true, Ordering::SeqCst);
            t.join().expect("the event dispatcher panicked");
        }
    }

    /// Initializes again after `shutdown`, with a new dispatcher.
    fn init(self: &Arc<Self>) -> i32 {
        let rc = unsafe {
            (self.init_fn)(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
            )
        };
        if rc == OK && self.dispatch && self.dispatcher.lock().unwrap().is_none() {
            self.start_dispatcher();
        }
        rc
    }
}

// ---- bytes ----

/// A little-endian byte writer for arguments and replies.
#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn new() -> Self {
        Self::default()
    }
    /// A present argument (presence byte 1).
    fn arg(mut self) -> Self {
        self.0.push(1);
        self
    }
    fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn i64(mut self, v: i64) -> Self {
        self.0.extend(v.to_le_bytes());
        self
    }
    fn str(self, s: &str) -> Self {
        let mut w = self.u32(s.len() as u32);
        w.0.extend(s.as_bytes());
        w
    }
    fn bytes(self) -> Vec<u8> {
        self.0
    }
}

fn i64b(v: i64) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn strb(s: &str) -> Vec<u8> {
    W::new().str(s).bytes()
}

fn text(r: &(u32, Vec<u8>)) -> String {
    String::from_utf8_lossy(&r.1).to_string()
}

fn int_arg(v: i64) -> Vec<u8> {
    W::new().arg().i64(v).bytes()
}

/// `Person { name, age, address: Address { street, zip } }`, typed.
fn person(w: W, name: &str, age: i64, street: &str, zip: i64) -> W {
    w.str(name).i64(age).str(street).i64(zip)
}

/// A host call's only argument, an int (count 1, tag 2, i64).
fn host_int_arg(bytes: &[u8]) -> i64 {
    assert_eq!(&bytes[..4], &1u32.to_le_bytes(), "one argument");
    assert_eq!(bytes[4], 2, "an int argument");
    i64::from_le_bytes(bytes[5..13].try_into().unwrap())
}

/// A self-describing int (tag 2).
fn dyn_int(v: i64) -> Vec<u8> {
    W::new().u8(2).i64(v).bytes()
}

/// A function-typed argument that is host function `id` (kind 1).
fn host_fn_arg(w: W, id: u64) -> W {
    w.arg().u8(1).u64(id)
}

fn spin_value(n: i64) -> i64 {
    (0..n).map(|i| i % 7).sum()
}

/// The main fixture, loaded once with a dispatcher.
fn main_host() -> Arc<Host> {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    Arc::clone(HOST.get_or_init(|| Host::load(&pack("lib_main", "library.baml"), true)))
}

/// Runs test `name` (an `#[ignore]` child test) in a child process with
/// `env`, and checks it passed.
fn run_child_test(name: &str, env: &[(&str, &str)]) {
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args([
            "--exact",
            name,
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .envs(env.iter().copied())
        .env("BAML_LIB_CHILD_TEST", "1")
        .output()
        .expect("run the child test");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "child test {name} failed:\n{text}");
    assert!(
        text.contains("1 passed"),
        "child test {name} did not run:\n{text}"
    );
}

fn in_child() -> bool {
    std::env::var_os("BAML_LIB_CHILD_TEST").is_some()
}

// ============================================================================
// Lifecycle, config, stats
// ============================================================================

#[test]
fn lifecycle_shutdown_then_init_again() {
    // A copy of its own, so shutting it down cannot disturb the other tests.
    let host = Host::load(&pack("lib_restart", "library_other.baml"), false);
    assert_eq!(host.sync("triple", &int_arg(2)), (RETURNED, i64b(6)));
    let gen_before = host.stats()["generation"].as_u64().expect("a generation");
    assert!(gen_before >= 1);
    // A second init while running.
    assert_eq!(host.init(), ALREADY);
    host.shutdown();
    // Not initialized: every function reports it instead of crashing.
    unsafe {
        let mut res = Res {
            call: 9,
            ..Res::default()
        };
        let mut out = [0u8; 16];
        let args = int_arg(1);
        let rc = (host.call_sync_fn)(
            0,
            1,
            args.as_ptr(),
            args.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut res,
        );
        assert_eq!(rc, ERR_NOT_INITIALIZED);
        assert_eq!(res.call, 0, "the result is zeroed on an error");
        assert_eq!((host.call_fn)(0, 1, args.as_ptr(), args.len(), 0), 0);
        assert_eq!((host.wake_fd_fn)(), -1);
        assert_eq!((host.cancel_fn)(1), ERR_NOT_INITIALIZED);
        assert_eq!(
            (host.host_reply_fn)(1, 0, std::ptr::null(), 0),
            ERR_NOT_INITIALIZED
        );
        let mut ev = Ev::default();
        assert_eq!(
            (host.next_event_fn)(&raw mut ev, std::ptr::null_mut(), 0),
            ERR_NOT_INITIALIZED
        );
        assert_eq!((host.stats_fn)(std::ptr::null_mut(), 0), 0);
    }
    // A second shutdown is harmless; init again works, once.
    host.shutdown();
    assert_eq!(host.init(), OK);
    assert_eq!(host.init(), ALREADY);
    // A new library: a new generation.
    let gen_after = host.stats()["generation"].as_u64().unwrap();
    assert!(gen_after > gen_before, "{gen_before} then {gen_after}");
    assert_eq!(host.sync("triple", &int_arg(5)), (RETURNED, i64b(15)));
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let (st, bytes) = host.sync("late", &int_arg(5));
        assert_eq!((st, bytes), (RETURNED, strb("late 5")));
    }
    host.shutdown();
}

/// `baml_lib_config`: fields beyond `size` are not read; `max_calls` 0 is
/// the default; stats carry every counter hosts read.
#[test]
fn config_size_and_stats() {
    let path = pack("lib_config", "library_other.baml");
    let lib = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(&path) }.unwrap());
    let (init, shutdown, stats): (InitFn, ShutdownFn, DocFn) = unsafe {
        (
            *lib.get(b"baml_lib_init").unwrap(),
            *lib.get(b"baml_lib_shutdown").unwrap(),
            *lib.get(b"baml_lib_stats").unwrap(),
        )
    };
    let read_stats = || -> Json {
        let n = unsafe { stats(std::ptr::null_mut(), 0) };
        let mut buf = vec![0u8; n];
        assert_eq!(unsafe { stats(buf.as_mut_ptr(), n) }, n);
        serde_json::from_slice(&buf).unwrap()
    };
    // `size` covers `workers` only: `max_calls` (garbage here) is ignored.
    let cfg = Config {
        size: 8,
        workers: 2,
        max_calls: 3,
    };
    assert_eq!(
        unsafe {
            init(
                &raw const cfg,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
            )
        },
        OK
    );
    let s = read_stats();
    assert_eq!(s["max_calls"], 16_384, "{s}");
    for key in [
        "calls_in_flight",
        "max_calls",
        "sync_inline",
        "sync_submitted",
        "refused_full",
        "guests",
        "events_queued",
        "results_kept",
        "host_calls_waiting",
        "handles",
        "deadlines",
        "generation",
    ] {
        assert!(
            s.get(key).is_some_and(Json::is_u64),
            "stats lack `{key}`: {s}"
        );
    }
    unsafe { shutdown() };
    // The whole struct: `max_calls` is read.
    let cfg = Config {
        size: 12,
        workers: 2,
        max_calls: 3,
    };
    assert_eq!(
        unsafe {
            init(
                &raw const cfg,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
            )
        },
        OK
    );
    assert_eq!(read_stats()["max_calls"], 3);
    unsafe { shutdown() };
    // A null config is the defaults.
    assert_eq!(
        unsafe {
            init(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
            )
        },
        OK
    );
    assert_eq!(read_stats()["max_calls"], 16_384);
    unsafe { shutdown() };
}

#[test]
fn deep_global_init_fails_cleanly() {
    // A runtime bug, not the library's: a standalone `pack --native`
    // executable of the same program also crashes (bus error) under
    // BAML_GC_STRESS while init recurses this deep.
    if std::env::var_os("BAML_GC_STRESS").is_some() {
        eprintln!("skipped under BAML_GC_STRESS: the runtime crashes on a deep init there");
        return;
    }
    let path = pack("lib_deep_init", "library_deep_init.baml");
    let lib = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(&path) }.unwrap());
    let init: InitFn = unsafe { *lib.get(b"baml_lib_init").unwrap() };
    let (rc, msg) = thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut err = vec![0u8; 1024];
            let mut err_len = 0usize;
            let rc = unsafe {
                init(
                    std::ptr::null(),
                    err.as_mut_ptr(),
                    err.len(),
                    &raw mut err_len,
                )
            };
            (
                rc,
                String::from_utf8_lossy(&err[..err_len.min(err.len())]).to_string(),
            )
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(rc, ERR_INIT_FAILED, "{msg}");
    assert!(msg.contains("StackOverflow"), "{msg}");
}

/// `init` and `baml.sys.argv()` work when the host process has a non-UTF-8
/// argument: the invalid bytes read as replacement characters.
#[test]
fn non_utf8_host_argv() {
    use std::os::unix::ffi::OsStrExt;
    if Command::new("python3").arg("--version").output().is_err() {
        eprintln!("skipped: no python3");
        return;
    }
    let path = pack("lib_argv", "library_other.baml");
    let script = r#"
import ctypes, json, sys
c = ctypes
lib = c.CDLL(sys.argv[1])
print("init", lib.baml_lib_init(None, None, 0, None))
n = lib.baml_lib_describe(None, 0)
buf = c.create_string_buffer(n)
lib.baml_lib_describe(buf, n)
functions = json.loads(buf.raw)["functions"]
fid = next(f["id"] for f in functions if f["name"] == "host_argv")
class Result(c.Structure):
    _fields_ = [("call", c.c_uint64), ("status", c.c_uint32), ("reserved", c.c_uint32), ("len", c.c_uint64)]
lib.baml_lib_call_sync.argtypes = [c.c_uint32, c.c_uint64, c.c_char_p, c.c_size_t, c.c_uint64, c.c_char_p, c.c_size_t, c.POINTER(Result)]
out = c.create_string_buffer(4096)
r = Result()
rc = lib.baml_lib_call_sync(0, fid, b"", 0, 0, out, 4096, c.byref(r))
print("call", rc, r.status, out.raw[:r.len].hex())
lib.baml_lib_shutdown()
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&path)
        .arg(std::ffi::OsStr::from_bytes(b"a\xff\xfe"))
        .output()
        .expect("python3");
    // A string is its u32 length and its bytes.
    let last = "a\u{fffd}\u{fffd}";
    let mut want = u32::try_from(last.len()).unwrap().to_le_bytes().to_vec();
    want.extend(last.as_bytes());
    let hex: Vec<String> = want.iter().map(|b| format!("{b:02x}")).collect();
    let hex = hex.concat();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("init 0\ncall 0 {RETURNED} {hex}"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The library exports exactly the `baml_lib_*` functions.
#[test]
fn exports_only_the_c_functions() {
    let path = pack("lib_symbols", "library_other.baml");
    let lib = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(&path) }.unwrap());
    for name in [
        "baml_lib_init",
        "baml_lib_shutdown",
        "baml_lib_describe",
        "baml_lib_call",
        "baml_lib_call_sync",
        "baml_lib_take",
        "baml_lib_cancel",
        "baml_lib_wake_fd",
        "baml_lib_next_event",
        "baml_lib_stats",
        "baml_lib_release",
        "baml_lib_interface_digest",
        "baml_lib_host_reply",
        "baml_lib_reply_sync",
        "baml_lib_instantiate",
        "baml_lib_sysop_complete",
    ] {
        let found = unsafe { lib.get::<*const u8>(name.as_bytes()) }.is_ok();
        assert!(found, "{name} is not exported");
    }
    for name in [
        "baml_export_table",
        "baml_boundary_manifest",
        "baml_program_init",
        "baml_stack_maps",
        "baml_rt_program_init_once",
        "baml_native_rt_alloc_string",
        "rust_eh_personality",
    ] {
        let found = unsafe { lib.get::<*const u8>(name.as_bytes()) }.is_ok();
        assert!(!found, "{name} must not be exported");
    }
    // Exactly 16 global symbols defined by the library.
    let tool = "nm";
    let args: &[&str] = if cfg!(target_os = "macos") {
        &["-gU"]
    } else {
        &["-D", "--defined-only"]
    };
    if let Ok(out) = Command::new(tool).args(args).arg(&path).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let names: Vec<&str> = text
            .lines()
            .filter_map(|l| l.split_whitespace().last())
            .filter(|n| n.trim_start_matches('_').starts_with("baml") || !n.is_empty())
            .collect();
        let ours = names
            .iter()
            .filter(|n| n.trim_start_matches('_').starts_with("baml_lib_"))
            .count();
        assert_eq!(ours, 16, "{text}");
        let others: Vec<&&str> = names
            .iter()
            .filter(|n| {
                let n = n.trim_start_matches('_');
                !n.starts_with("baml_lib_") && !n.is_empty()
            })
            .collect();
        assert!(others.is_empty(), "other exported symbols: {others:?}");
    }
}

/// Error codes and zeroed out-parameters.
#[test]
fn out_parameters_on_errors() {
    let h = main_host();
    let mut res = Res {
        call: 0xabab,
        status: 0xabab,
        kind: 0xabab,
        len: 0xabab,
        reply: 0xabab,
        host_fn: 0xabab,
    };
    // A null `args` with a non-zero length is invalid.
    let rc = unsafe {
        (h.call_sync_fn)(
            0,
            0,
            std::ptr::null(),
            5,
            0,
            std::ptr::null_mut(),
            0,
            &raw mut res,
        )
    };
    assert_eq!(rc, ERR_INVALID_ARGUMENT);
    assert_eq!(
        (
            res.call,
            res.status,
            res.len,
            res.kind,
            res.reply,
            res.host_fn
        ),
        (0, 0, 0, 0, 0, 0)
    );
    // A null result record.
    let args = int_arg(1);
    let rc = unsafe {
        (h.call_sync_fn)(
            0,
            h.id("echo_int"),
            args.as_ptr(),
            args.len(),
            0,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(rc, ERR_INVALID_ARGUMENT);
    assert_eq!(unsafe { (h.call_fn)(0, 0, std::ptr::null(), 3, 0) }, 0);
    // `take` of nothing kept, `cancel` of an unknown call, unknown replies.
    let mut n = 7usize;
    assert_eq!(
        unsafe { (h.take_fn)(u64::MAX, std::ptr::null_mut(), 0, &raw mut n) },
        UNKNOWN_CALL
    );
    assert_eq!(n, 0);
    assert_eq!(h.cancel(u64::MAX), UNKNOWN_CALL);
    assert_eq!(h.host_reply(u64::MAX, 0, &dyn_int(1)), UNKNOWN_REPLY);
    assert_eq!(h.reply_sync_rc(u64::MAX, 0, &dyn_int(1)).0, UNKNOWN_REPLY);
}

// ============================================================================
// Statuses and refusals
// ============================================================================

#[test]
fn statuses_threw_panicked_exited_refused() {
    let h = main_host();
    for sync in [true, false] {
        let run = |name: &str, args: &[u8]| {
            if sync {
                h.sync(name, args)
            } else {
                h.run(name, args)
            }
        };
        let r = run("throws_boom", &int_arg(42));
        assert_eq!(r.0, THREW, "{}", text(&r));
        let r = run("panics", &[]);
        assert_eq!(r.0, PANICKED, "{}", text(&r));
        let r = run("divide", &W::new().arg().i64(1).arg().i64(0).bytes());
        assert_eq!(r.0, PANICKED, "{}", text(&r));
        assert_eq!(
            run("divide", &W::new().arg().i64(9).arg().i64(3).bytes()),
            (RETURNED, i64b(3))
        );
        // Bad arguments: refused with a message, the function never runs.
        let r = run("echo_int", &[1, 2]);
        assert_eq!(r.0, REFUSED);
        assert!(!r.1.is_empty());
    }
    // A bad target: refused through the same path (an event for `call`).
    for (kind, target, want) in [
        (0u32, 999_999u64, "no function with id"),
        (7, 0, "unknown target kind 7"),
        (1, 5, "unknown or released handle"),
    ] {
        let r = h.sync_raw(kind, target, &[], 0);
        assert_eq!(r.0, REFUSED);
        assert!(text(&r).contains(want), "{}", text(&r));
        let c = unsafe { (h.call_fn)(kind, target, std::ptr::null(), 0, 0) };
        assert_ne!(c, 0);
        let r = h.wait(c, Duration::from_secs(30));
        assert_eq!(r.0, REFUSED);
        assert!(text(&r).contains(want), "{}", text(&r));
    }
}

/// `baml.sys.exit(code)` ends the call Exited with the code, sync and async.
#[test]
fn status_exited() {
    let h = main_host();
    let r = h.sync("exits", &int_arg(7));
    assert_eq!((r.0, r.1.clone()), (EXITED, i64b(7)), "{}", text(&r));
    let r = h.run("exits", &int_arg(3));
    assert_eq!((r.0, r.1.clone()), (EXITED, i64b(3)), "{}", text(&r));
}

/// On a target that cannot switch tasks, a function that may wait is
/// refused, sync and async, instead of crashing.
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[test]
fn functions_that_wait_are_refused_without_task_switching() {
    let h = main_host();
    let r = h.sync("nap", &int_arg(1));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("cannot switch tasks"), "{}", text(&r));
    let r = h.run("nap", &int_arg(1));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("cannot switch tasks"), "{}", text(&r));
}

/// A Rust panic in the library's own code inside a call body ends that call
/// as Refused with a clear message; the library keeps working.
#[cfg(debug_assertions)]
#[test]
fn rust_panic_in_a_call_body_refuses_that_call() {
    run_child_test(
        "child_rust_panic_in_a_call_body",
        &[
            ("BAML_LIB_DEBUG_PANIC_DECODE", "echo_int"),
            ("BAML_LIB_DEBUG_PANIC_FINISH", "echo_string"),
        ],
    );
}

#[test]
#[ignore = "run by rust_panic_in_a_call_body_refuses_that_call"]
fn child_rust_panic_in_a_call_body() {
    if !in_child() {
        return;
    }
    let h = Host::load(&pack("lib_panics", "library.baml"), true);
    for _ in 0..3 {
        let r = h.sync("echo_int", &int_arg(1));
        assert_eq!(r.0, REFUSED);
        assert!(
            text(&r).contains("the library failed while decoding the arguments"),
            "{}",
            text(&r)
        );
        let r = h.run("echo_int", &int_arg(1));
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        let r = h.sync("echo_string", &W::new().arg().str("x").bytes());
        assert_eq!(r.0, REFUSED);
        assert!(text(&r).contains("the library failed"), "{}", text(&r));
        let r = h.run("echo_string", &W::new().arg().str("x").bytes());
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        // Other calls are untouched, and nothing is left in flight.
        assert_eq!(
            h.sync("divide", &W::new().arg().i64(8).arg().i64(2).bytes())
                .0,
            RETURNED
        );
    }
    assert!(
        h.wait_for(Duration::from_secs(10), |h| h.stats()["calls_in_flight"]
            == 0)
    );
}

// ============================================================================
// Sync calls, results, take
// ============================================================================

#[test]
fn call_sync_variants() {
    let h = main_host();
    // Never waits: runs on the calling thread.
    let before = h.stats()["sync_inline"].as_u64().unwrap();
    assert_eq!(h.sync("echo_int", &int_arg(5)), (RETURNED, i64b(5)));
    assert!(h.stats()["sync_inline"].as_u64().unwrap() > before);
    // A result bigger than the 256-byte buffer goes through `take`.
    let s = "x".repeat(1000);
    assert_eq!(
        h.sync("echo_string", &W::new().arg().str(&s).bytes()),
        (RETURNED, strb(&s))
    );
    // `take` with a buffer still too small keeps the result.
    let args = W::new().arg().str(&s).bytes();
    let mut res = Res::default();
    let mut small = [0u8; 8];
    let rc = unsafe {
        (h.call_sync_fn)(
            0,
            h.id("echo_string"),
            args.as_ptr(),
            args.len(),
            0,
            small.as_mut_ptr(),
            small.len(),
            &raw mut res,
        )
    };
    assert_eq!(rc, TOO_SMALL);
    assert_eq!(res.len as usize, 1004);
    assert_eq!(h.stats()["results_kept"], 1);
    let mut n = 0usize;
    let rc = unsafe { (h.take_fn)(res.call, small.as_mut_ptr(), small.len(), &raw mut n) };
    assert_eq!((rc, n), (TOO_SMALL, 1004));
    let mut big = vec![0u8; 1004];
    let rc = unsafe { (h.take_fn)(res.call, big.as_mut_ptr(), big.len(), &raw mut n) };
    assert_eq!((rc, n), (OK, 1004));
    assert_eq!(big, strb(&s));
    let rc = unsafe { (h.take_fn)(res.call, big.as_mut_ptr(), big.len(), &raw mut n) };
    assert_eq!(rc, UNKNOWN_CALL);
    assert_eq!(h.stats()["results_kept"], 0);
    // A class both ways.
    let p = person(W::new().arg(), "Al", 41, "Main", 9).bytes();
    let want = person(W::new(), "Al", 42, "Main", 9).bytes();
    assert_eq!(h.sync("birthday", &p), (RETURNED, want));
    // Many threads calling sync at once (more threads than pooled guests).
    let threads: Vec<_> = (0..24)
        .map(|t| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                for i in 0..200 {
                    let x = t * 1000 + i;
                    assert_eq!(h.sync("echo_int", &int_arg(x)), (RETURNED, i64b(x)));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

/// Code that runs on the calling thread has no task, and so no other stack to
/// move to when it calls Rust.
#[test]
fn rust_functions_in_a_call_without_a_task() {
    let h = main_host();
    let before = h.stats()["sync_inline"].as_u64().unwrap();
    assert_eq!(h.sync("std_work", &int_arg(12)), (RETURNED, i64b(2)));
    assert!(h.stats()["sync_inline"].as_u64().unwrap() > before);
    assert_eq!(h.run("std_work", &int_arg(12)), (RETURNED, i64b(2)));
}

/// A host thread with a 64 KiB stack can call, sync and async: the call
/// never runs on the host thread's stack.
#[test]
fn calls_from_a_small_host_stack() {
    let h = main_host();
    let h2 = Arc::clone(&h);
    let t = thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let args = int_arg(3);
            let (st, bytes) = h2.sync_raw(0, h2.id("echo_int"), &args, 0);
            assert_eq!((st, bytes.as_slice()), (RETURNED, &3i64.to_le_bytes()[..]));
            let (st, _) = h2.sync_raw(0, h2.id("churn"), &int_arg(10_000), 0);
            assert_eq!(st, RETURNED);
            let c = unsafe { (h2.call_fn)(0, h2.id("echo_int"), args.as_ptr(), args.len(), 0) };
            let (st, bytes) = h2.wait(c, Duration::from_secs(60));
            assert_eq!((st, bytes.as_slice()), (RETURNED, &3i64.to_le_bytes()[..]));
        })
        .unwrap();
    t.join()
        .expect("a call from a 64 KiB thread must not crash");
}

#[test]
fn async_call_that_never_waits() {
    let h = main_host();
    let p = person(W::new().arg(), "Al", 1, "S", 1).bytes();
    assert_eq!(
        h.run("birthday", &p),
        (RETURNED, person(W::new(), "Al", 2, "S", 1).bytes())
    );
}

// ============================================================================
// Events and the wake descriptor; two libraries in one process
// ============================================================================

#[test]
fn two_libraries_and_the_wake_descriptor() {
    let main = main_host();
    let other = Host::load(&pack("lib_other", "library_other.baml"), false);
    // Separate runtimes, separate tables.
    assert_ne!(main.describe, other.describe);
    assert_eq!(other.sync("which", &[]), (RETURNED, strb("other")));
    assert_eq!(other.sync("triple", &int_arg(14)), (RETURNED, i64b(42)));
    assert_eq!(main.sync("echo_int", &int_arg(14)), (RETURNED, i64b(14)));

    // Events of the second library, read by hand.
    let fd = unsafe { (other.wake_fd_fn)() };
    assert!(fd >= 0);
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // Nothing queued: not readable.
    assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 0) }, 0);
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    let (fname, arg, expect) = ("late", 20i64, strb("late 20"));
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let (fname, arg, expect) = ("triple", 20i64, i64b(60));
    let c = other.call(fname, &int_arg(arg));
    let n = unsafe { libc::poll(&raw mut pfd, 1, 30_000) };
    assert_eq!(n, 1, "wake fd never became readable");
    // A too-small buffer keeps the event, and the descriptor stays readable.
    let mut ev = Ev::default();
    let mut tiny = [0u8; 2];
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, tiny.as_mut_ptr(), tiny.len()) };
    assert_eq!(rc, TOO_SMALL);
    assert_eq!(
        (ev.call, ev.kind, ev.len as usize),
        (c, EVENT_FINISHED, expect.len())
    );
    pfd.revents = 0;
    assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 0) }, 1);
    let mut buf = vec![0u8; ev.len as usize];
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
    assert_eq!(rc, OK);
    assert_eq!((ev.status, buf), (RETURNED, expect));
    // The queue is empty again and the descriptor is no longer readable.
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, std::ptr::null_mut(), 0) };
    assert_eq!(rc, EMPTY);
    pfd.revents = 0;
    assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 0) }, 0);

    // Several events: readable until the last one is popped, in order of
    // completion (here, of submission: none waits).
    let calls: Vec<u64> = (0..5).map(|i| other.call("triple", &int_arg(i))).collect();
    let mut got = Vec::new();
    while got.len() < calls.len() {
        pfd.revents = 0;
        assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 30_000) }, 1);
        let mut buf = [0u8; 8];
        let rc = unsafe { (other.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
        if rc == OK {
            got.push((ev.call, i64::from_le_bytes(buf)));
        }
    }
    got.sort_unstable();
    let want: Vec<(u64, i64)> = calls.iter().zip(0..).map(|(c, i)| (*c, i * 3)).collect();
    assert_eq!(got, want);
    pfd.revents = 0;
    assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 0) }, 0);
    assert_eq!(other.stats()["events_queued"], 0);
    other.shutdown();
}

// ============================================================================
// Async calls, cancel, many calls (they need task switching)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn async_sleep_through_wake_fd() {
    let h = main_host();
    let t = Instant::now();
    let c = h.call("nap", &int_arg(50));
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, i64b(50)));
    assert!(t.elapsed() >= Duration::from_millis(50));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn cancel_sleeping_call() {
    let h = main_host();
    let c = h.call("nap", &int_arg(60_000));
    thread::sleep(Duration::from_millis(30));
    let t = Instant::now();
    assert_eq!(h.cancel(c), OK);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(r.0, CANCELLED);
    assert!(r.1.is_empty());
    assert!(t.elapsed() < Duration::from_secs(10));
    // After the end: nothing to cancel.
    assert_eq!(h.cancel(c), UNKNOWN_CALL);
    // BAML code that catches the cancellation and returns reports what it
    // returned: the status says what ended the call.
    let c = h.call("nap_catch", &int_arg(60_000));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(
        h.wait(c, Duration::from_secs(30)),
        (RETURNED, strb("caught"))
    );
    // Cancelling before the call starts (or right as it does).
    let c = h.call("nap", &int_arg(60_000));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // A sync call cannot be cancelled: its id is known only when it returns.
    let (rc, res, _) = h.sync_rc("echo_int", &int_arg(1), 0);
    assert_eq!(rc, OK);
    assert_eq!(h.cancel(res.call), UNKNOWN_CALL);
}

/// A cancel with the only worker busy computing (the scheduler preempts the
/// computation, so the cancelled call may start before the cancel or not;
/// `deadline_and_cancel_before_start` makes the before-start path certain).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn cancel_with_a_busy_worker() {
    let h = Host::load_with(&pack("lib_one_worker", "library.baml"), true, 1, 0);
    let busy = h.call("spin", &int_arg(200_000_000));
    let c = h.call("nap", &int_arg(60_000));
    assert_eq!(h.cancel(c), OK);
    let t = Instant::now();
    assert_eq!(h.wait(c, Duration::from_secs(120)).0, CANCELLED);
    assert_eq!(h.wait(busy, Duration::from_secs(120)).0, RETURNED);
    assert!(t.elapsed() < Duration::from_secs(60));
    h.shutdown();
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn thousand_calls_from_eight_threads() {
    let h = main_host();
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                // 125 calls in flight per thread, all sleeping at once.
                let calls: Vec<(u64, i64)> = (0..125)
                    .map(|i| {
                        let ms = 20 + (t * 125 + i) % 7;
                        (h.call("nap", &int_arg(ms)), ms)
                    })
                    .collect();
                // Sync calls interleaved with the async ones.
                for i in 0..25 {
                    assert_eq!(h.sync("echo_int", &int_arg(i)), (RETURNED, i64b(i)));
                }
                for (c, ms) in calls {
                    assert_eq!(h.wait(c, Duration::from_secs(300)), (RETURNED, i64b(ms)));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn call_that_spawns_and_awaits() {
    let h = main_host();
    assert_eq!(h.run("fanout", &int_arg(50)), (RETURNED, i64b(1225)));
    assert_eq!(h.sync("fanout", &int_arg(20)), (RETURNED, i64b(190)));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn call_sync_that_sleeps() {
    let h = main_host();
    let before = h.stats()["sync_submitted"].as_u64().unwrap();
    let t = Instant::now();
    assert_eq!(h.sync("nap", &int_arg(30)), (RETURNED, i64b(30)));
    assert!(t.elapsed() >= Duration::from_millis(30));
    assert!(h.stats()["sync_submitted"].as_u64().unwrap() > before);
}

/// More sync calls computing at once than there are guest workers: the rest
/// go to the workers.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn sync_calls_beyond_the_guest_pool() {
    let h = Host::load_with(&pack("lib_guests", "library.baml"), true, 4, 0);
    let token = h.handle_from("make_token", &[]);
    let submitted = |h: &Host| h.stats()["sync_submitted"].as_u64().unwrap();
    let before = submitted(&h);
    let threads: Vec<_> = (0..24)
        .map(|_| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                let (st, _) = h.sync("spin_until", &W::new().arg().u64(token).bytes());
                assert_eq!(st, RETURNED);
            })
        })
        .collect();
    // No call ends before the token is cancelled, so 16 hold every guest and
    // the other 8 go to the workers. Once those 8 are counted, no call is still
    // asking for a guest (which raises `guests` for a moment).
    let all_started = h.wait_for(Duration::from_secs(60), |h| submitted(h) >= before + 8);
    // Read before the cancel, which is a sync call too.
    let stats = h.stats();
    // Cancel before any assertion: the calls would compute forever.
    assert_eq!(
        h.sync("cancel_it", &W::new().arg().u64(token).bytes()),
        (RETURNED, i64b(1))
    );
    for t in threads {
        t.join().unwrap();
    }
    assert!(stats["guests"].as_u64().unwrap() <= 16, "{stats}");
    assert!(
        stats["sync_submitted"].as_u64().unwrap() > before,
        "{stats}"
    );
    assert!(all_started, "{stats}");
    assert_eq!(h.release(token), OK);
    h.shutdown();
}

/// A cap on calls in flight: the call over the cap is refused.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn calls_in_flight_cap() {
    let h = Host::load_with(&pack("lib_cap", "library.baml"), true, 2, 8);
    let calls: Vec<u64> = (0..8).map(|_| h.call("nap", &int_arg(300))).collect();
    assert_eq!(h.stats()["calls_in_flight"], 8);
    let r = h.run("echo_int", &int_arg(1));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("too many calls in flight"),
        "{}",
        text(&r)
    );
    let r = h.sync("echo_int", &int_arg(1));
    assert_eq!(r.0, REFUSED);
    assert_eq!(h.stats()["refused_full"], 2);
    for c in calls {
        assert_eq!(h.wait(c, Duration::from_secs(60)).0, RETURNED);
    }
    assert_eq!(h.sync("echo_int", &int_arg(2)), (RETURNED, i64b(2)));
    h.shutdown();
}

// ============================================================================
// Deadlines
// ============================================================================

#[test]
fn fast_call_with_a_deadline_returns() {
    let h = main_host();
    let c = h.call_t("echo_int", &int_arg(4), 10_000);
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, i64b(4)));
    let p = person(W::new().arg(), "A", 1, "s", 1).bytes();
    let r = h.sync_raw(0, h.id("birthday"), &p, 10_000);
    assert_eq!(r.0, RETURNED);
}

/// A call that computes past its deadline, or past a cancel, returns its
/// value: cancellation acts only where code waits.
#[test]
fn compute_past_deadline_or_cancel_returns_its_value() {
    let h = main_host();
    let n = 300_000_000;
    let c = h.call_t("spin", &int_arg(n), 50);
    assert_eq!(
        h.wait(c, Duration::from_secs(120)),
        (RETURNED, i64b(spin_value(n)))
    );
    let r = h.sync_raw(0, h.id("spin"), &int_arg(n), 50);
    assert_eq!(r, (RETURNED, i64b(spin_value(n))));
    let c = h.call("spin", &int_arg(n));
    thread::sleep(Duration::from_millis(50));
    let rc = h.cancel(c);
    assert!(rc == OK || rc == UNKNOWN_CALL, "cancel returned {rc}");
    assert_eq!(
        h.wait(c, Duration::from_secs(120)),
        (RETURNED, i64b(spin_value(n)))
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn sleeping_call_times_out() {
    let h = main_host();
    let t = Instant::now();
    let c = h.call_t("nap", &int_arg(60_000), 100);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(r, (TIMED_OUT, Vec::new()));
    assert!(t.elapsed() >= Duration::from_millis(100));
    assert!(t.elapsed() < Duration::from_secs(20));
    // The same through call_sync.
    let t = Instant::now();
    let r = h.sync_raw(0, h.id("nap"), &int_arg(60_000), 100);
    assert_eq!(r.0, TIMED_OUT);
    assert!(t.elapsed() < Duration::from_secs(20));
    // BAML code that catches the cancellation reports what it returned.
    let c = h.call_t("nap_catch", &int_arg(60_000), 100);
    assert_eq!(
        h.wait(c, Duration::from_secs(30)),
        (RETURNED, strb("caught"))
    );
    // A deadline while the call waits on tasks it spawned: it cancels them
    // all, parked in their sleep. (The children must outlive the deadline:
    // a cancelled task only stops where it waits, and `spawn` is not such a
    // place, so a call cancelled while it spawns 100,000 children runs its
    // loop to the end first, which takes minutes under GC stress.)
    let c = h.call_t("fanout_sleep", &fanout_sleep_args(1_000, 60_000), 50);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
}

fn fanout_sleep_args(n: i64, ms: i64) -> Vec<u8> {
    W::new().arg().i64(n).arg().i64(ms).bytes()
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn cancel_and_deadline_on_one_call() {
    let h = main_host();
    // Cancel first: Cancelled.
    let c = h.call_t("nap", &int_arg(60_000), 3_000);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // Deadline first: TimedOut, and a later cancel finds nothing to cancel.
    let c = h.call_t("nap", &int_arg(60_000), 50);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert_eq!(h.cancel(c), UNKNOWN_CALL);
    // A deadline and an early cancel on many calls at once: each reports one cause.
    let calls: Vec<u64> = (0..50)
        .map(|_| h.call_t("nap", &int_arg(60_000), 200))
        .collect();
    for c in calls.iter().step_by(2) {
        h.cancel(*c);
    }
    for (i, c) in calls.into_iter().enumerate() {
        let st = h.wait(c, Duration::from_secs(30)).0;
        let want = if i % 2 == 0 { CANCELLED } else { TIMED_OUT };
        assert_eq!(st, want, "call {i}");
    }
}

/// Finished calls take their deadline entries with them.
#[test]
fn finished_calls_leave_no_deadline_entry() {
    let host = Host::load(&pack("lib_deadline_entries", "library_other.baml"), true);
    let args = int_arg(2);
    for _ in 0..2000 {
        let r = host.sync_raw(0, host.id("triple"), &args, 3_600_000);
        assert_eq!(r.0, RETURNED);
    }
    let calls: Vec<u64> = (0..200)
        .map(|_| host.call_t("triple", &args, 3_600_000))
        .collect();
    for c in calls {
        assert_eq!(host.wait(c, Duration::from_secs(60)).0, RETURNED);
    }
    assert!(
        host.wait_for(Duration::from_secs(30), |h| h.stats()["calls_in_flight"]
            == 0)
    );
    assert_eq!(host.stats()["deadlines"], 0, "{}", host.stats());
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        // An armed deadline is counted until its call ends.
        let c = host.call_t("late", &int_arg(300), 3_600_000);
        assert!(host.wait_for(Duration::from_secs(5), |h| h.stats()["deadlines"] == 1));
        assert_eq!(host.wait(c, Duration::from_secs(60)).0, RETURNED);
        assert_eq!(host.stats()["deadlines"], 0);
    }
    host.shutdown();
}

// ============================================================================
// Host calls: the sync slot, replies, deadlines while waiting
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_function_called_once_and_many_times() {
    let h = main_host();
    h.add_host_fn(501, |args| Some((0, dyn_int(host_int_arg(args) * 2))));
    let r = h.run("apply", &host_fn_arg(W::new(), 501).arg().i64(7).bytes());
    assert_eq!(r, (RETURNED, i64b(14)));
    let r = h.run(
        "call_many",
        &host_fn_arg(W::new(), 501).arg().i64(100).bytes(),
    );
    assert_eq!(r, (RETURNED, i64b(9900)));
    // From a task the call spawned.
    let r = h.run(
        "call_in_task",
        &host_fn_arg(W::new(), 501).arg().i64(5).bytes(),
    );
    assert_eq!(r, (RETURNED, i64b(10)));
    // Several calls at once, each answered.
    let calls: Vec<u64> = (0..20)
        .map(|i| h.call("apply", &host_fn_arg(W::new(), 501).arg().i64(i).bytes()))
        .collect();
    for (i, c) in calls.into_iter().enumerate() {
        assert_eq!(
            h.wait(c, Duration::from_secs(60)),
            (RETURNED, i64b(2 * i as i64))
        );
    }
    assert!(
        h.wait_for(Duration::from_secs(10), |h| h.stats()["host_calls_waiting"]
            == 0)
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_function_throws_into_baml() {
    let h = main_host();
    h.add_host_fn(502, |_| Some((1, W::new().u8(4).str("nope").bytes())));
    let r = h.run("apply", &host_fn_arg(W::new(), 502).arg().i64(1).bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    let r = h.run("call_catch", &host_fn_arg(W::new(), 502).bytes());
    assert_eq!(r, (RETURNED, strb("caught")));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn sync_call_that_needs_a_host_call() {
    let h = main_host();
    let args = host_fn_arg(W::new(), 503).arg().i64(20).bytes();
    let (mut rc, mut res, mut out) = h.sync_rc("call_many", &args, 0);
    let mut answered = 0;
    let mut last_reply = 0;
    // One thread serves every host call of its own sync call.
    while rc == HOST_CALL {
        assert_eq!(res.kind, EVENT_HOST_CALL);
        assert_eq!(res.host_fn, 503);
        assert_ne!(res.call, 0);
        let x = host_int_arg(&out);
        answered += 1;
        last_reply = res.reply;
        (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(x + 1));
    }
    assert_eq!(rc, OK);
    assert_eq!(res.kind, EVENT_FINISHED);
    assert_eq!(answered, 20);
    // sum(i + 1 for i in 0..20) = 210
    assert_eq!(out, i64b(210));
    // A stale reply id is refused, not a crash.
    assert_eq!(h.reply_sync_rc(last_reply, 0, &dyn_int(0)).0, UNKNOWN_REPLY);
    // Host calls of tasks the sync call spawned come back here too.
    let (rc, res, out) = h.sync_rc(
        "call_in_task",
        &host_fn_arg(W::new(), 504).arg().i64(4).bytes(),
        0,
    );
    assert_eq!(rc, HOST_CALL);
    assert_eq!(host_int_arg(&out), 4);
    let (rc, res2, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(40));
    assert_eq!((rc, res2.status, res2.call), (OK, RETURNED, res.call));
    assert_eq!(out, i64b(40));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_never_replies_and_the_call_is_cancelled() {
    let h = main_host();
    h.add_host_fn(505, |_| None);
    let c = h.call("apply", &host_fn_arg(W::new(), 505).arg().i64(1).bytes());
    let reply = h.reply_of(c);
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // The late answer is dropped with a return code.
    assert_eq!(h.host_reply(reply, 0, &dyn_int(1)), UNKNOWN_REPLY);
    // The same with a deadline.
    let c = h.call_t(
        "apply",
        &host_fn_arg(W::new(), 505).arg().i64(1).bytes(),
        100,
    );
    let reply = h.reply_of(c);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert_eq!(h.host_reply(reply, 0, &dyn_int(1)), UNKNOWN_REPLY);
}

/// `baml_lib_reply_sync` from a thread other than the one that called
/// `call_sync` waits for the call itself and returns its result.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn reply_sync_from_another_thread() {
    let h = main_host();
    let (rc, res, _) = h.sync_rc("apply", &host_fn_arg(W::new(), 630).arg().i64(5).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    let reply = res.reply;
    let (tx, rx) = std::sync::mpsc::channel();
    let h2 = Arc::clone(&h);
    thread::spawn(move || {
        let (rc, res, out) = h2.reply_sync_rc(reply, 0, &dyn_int(50));
        let _ = tx.send((rc, res.status, out));
    });
    let (rc, status, out) = rx
        .recv_timeout(Duration::from_secs(60))
        .expect("reply_sync from another thread never returned");
    assert_eq!((rc, status), (OK, RETURNED));
    assert_eq!(out, i64b(50));
}

/// Each reply function answers only its own host calls (nothing is
/// delivered otherwise), and a sync call whose deadline passes during an
/// unanswered host call still reports `TimedOut` to its `reply_sync`, after
/// which nothing is left of it.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn reply_functions_and_sync_deadlines() {
    let h = main_host();
    // A host call that `call_sync` returned: `host_reply` refuses it.
    let (rc, res, _) = h.sync_rc("apply", &host_fn_arg(W::new(), 640).arg().i64(1).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    assert_eq!(h.stats()["host_calls_waiting"], 1);
    assert_eq!(h.host_reply(res.reply, 0, &dyn_int(9)), WRONG_REPLY);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(10));
    assert_eq!((rc, res.status), (OK, RETURNED));
    assert_eq!(out, i64b(10));
    // An event's host call: `reply_sync` refuses it and delivers nothing.
    h.add_host_fn(641, |_| None);
    let c = h.call("apply", &host_fn_arg(W::new(), 641).arg().i64(1).bytes());
    let reply = h.reply_of(c);
    assert_eq!(h.reply_sync_rc(reply, 0, &dyn_int(1)).0, WRONG_REPLY);
    assert_eq!(h.host_reply(reply, 0, &dyn_int(20)), OK);
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, i64b(20)));
    assert_eq!(h.host_reply(reply, 0, &dyn_int(20)), UNKNOWN_REPLY);
    // A deadline during an unanswered host call of a `call_sync`.
    let (rc, res, _) = h.sync_rc(
        "apply",
        &host_fn_arg(W::new(), 642).arg().i64(1).bytes(),
        100,
    );
    assert_eq!(rc, HOST_CALL);
    thread::sleep(Duration::from_millis(400));
    let (rc, res2, _) = h.reply_sync_rc(res.reply, 0, &dyn_int(1));
    assert_eq!((rc, res2.status), (OK, TIMED_OUT));
    assert_eq!(res2.call, res.call);
    assert_eq!(h.reply_sync_rc(res.reply, 0, &dyn_int(1)).0, UNKNOWN_REPLY);
    // Host-call arguments too big for the buffer are kept for `take` under
    // the reply id; answering forgets them.
    let mut tiny = [0u8; 4];
    let mut r = Res::default();
    let args = host_fn_arg(W::new(), 643).arg().i64(3).bytes();
    let rc = unsafe {
        (h.call_sync_fn)(
            0,
            h.id("apply"),
            args.as_ptr(),
            args.len(),
            0,
            tiny.as_mut_ptr(),
            tiny.len(),
            &raw mut r,
        )
    };
    assert_eq!(rc, TOO_SMALL);
    assert_eq!((r.kind, r.host_fn), (EVENT_HOST_CALL, 643));
    let mut buf = vec![0u8; r.len as usize];
    let mut n = 0;
    assert_eq!(
        unsafe { (h.take_fn)(r.reply, buf.as_mut_ptr(), buf.len(), &raw mut n) },
        OK
    );
    assert_eq!(host_int_arg(&buf), 3);
    let (rc, res, out) = h.reply_sync_rc(r.reply, 0, &dyn_int(30));
    assert_eq!((rc, res.status, out), (OK, RETURNED, i64b(30)));
}

/// A sync call whose deadline passes while two host calls of its tasks are
/// queued: the late `reply_sync` to the first returns `TimedOut`; the second
/// is never handed over.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn sync_deadline_drops_queued_host_calls() {
    let h = main_host();
    let (rc, res, _) = h.sync_rc("two_hosts", &host_fn_arg(W::new(), 682).bytes(), 2_000);
    assert_eq!(rc, HOST_CALL);
    thread::sleep(Duration::from_millis(2_500));
    let (rc, res2, _) = h.reply_sync_rc(res.reply, 0, &dyn_int(1));
    assert_eq!(
        (rc, res2.status, res2.kind),
        (OK, TIMED_OUT, EVENT_FINISHED),
        "a queued host call came back"
    );
    assert!(
        h.wait_for(Duration::from_secs(10), |h| h.stats()["host_calls_waiting"]
            == 0)
    );
}

/// A task that outlives its call: its host call is an event naming the
/// finished call.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn host_calls_of_a_task_that_outlives_its_call() {
    let h = main_host();
    h.add_host_fn(621, |_| Some((0, dyn_int(1))));
    let c = h.call(
        "call_later",
        &host_fn_arg(W::new(), 621).arg().i64(50).bytes(),
    );
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, i64b(0)));
    assert!(h.wait_for(Duration::from_secs(30), |h| {
        h.seen_calls
            .lock()
            .unwrap()
            .iter()
            .any(|x| x.0 == c && x.2 == 621)
    }));
    // From a sync call whose result was already returned: also an event.
    let (rc, res, out) = h.sync_rc(
        "call_later",
        &host_fn_arg(W::new(), 622).arg().i64(50).bytes(),
        0,
    );
    assert_eq!((rc, out), (OK, i64b(0)));
    h.add_host_fn(622, |_| Some((0, dyn_int(1))));
    assert!(h.wait_for(Duration::from_secs(30), |h| {
        h.seen_calls
            .lock()
            .unwrap()
            .iter()
            .any(|x| x.0 == res.call && x.2 == 622)
    }));
}

/// A host function answered by a host that first makes another sync call
/// into the library on the same thread (re-entrant sync calls), from many
/// threads at once, each serving its own call's host calls.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn reentrant_sync_calls_from_many_threads() {
    let h = main_host();
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                for round in 0..5 {
                    let n = 3 + (t + round) % 4;
                    let args = host_fn_arg(W::new(), 800 + t as u64).arg().i64(n).bytes();
                    let (mut rc, mut res, mut out) = h.sync_rc("call_many", &args, 0);
                    let mut seen = 0;
                    while rc == HOST_CALL {
                        assert_eq!(res.host_fn, 800 + t as u64, "another thread's host call");
                        let x = host_int_arg(&out);
                        // Re-entrant: a nested sync call before answering.
                        let (st, inner) = h.sync("echo_int", &int_arg(x * 10));
                        assert_eq!((st, inner), (RETURNED, i64b(x * 10)));
                        seen += 1;
                        (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(x * 10));
                    }
                    assert_eq!(rc, OK);
                    assert_eq!(seen, n);
                    assert_eq!(out, i64b(10 * (0..n).sum::<i64>()));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert!(
        h.wait_for(Duration::from_secs(10), |h| h.stats()["host_calls_waiting"]
            == 0)
    );
}

/// Several threads read events at once: every event reaches exactly one of
/// them, and a call's host call comes before its FINISHED event.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn events_with_several_readers_and_their_order() {
    let h = Host::load(&pack("lib_readers", "library.baml"), false);
    let fd = unsafe { (h.wake_fd_fn)() };
    let calls: Vec<u64> = (0..200).map(|i| h.call("nap", &int_arg(i % 5))).collect();
    let hc: Vec<u64> = (0..20)
        .map(|i| {
            h.call(
                "call_in_task",
                &host_fn_arg(W::new(), 900).arg().i64(i).bytes(),
            )
        })
        .collect();
    let seen: Arc<Mutex<Vec<(u64, u32, u64)>>> = Arc::new(Mutex::new(Vec::new()));
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (h, seen) = (Arc::clone(&h), Arc::clone(&seen));
            let total = calls.len() + 2 * hc.len();
            thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(60);
                while seen.lock().unwrap().len() < total && Instant::now() < deadline {
                    let mut pfd = libc::pollfd {
                        fd,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    unsafe { libc::poll(&raw mut pfd, 1, 50) };
                    let mut ev = Ev::default();
                    let mut buf = [0u8; 64];
                    let rc = unsafe { (h.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
                    if rc != OK {
                        assert_eq!(rc, EMPTY);
                        continue;
                    }
                    // Record before answering: the answer may finish the call.
                    seen.lock().unwrap().push((ev.call, ev.kind, ev.reply));
                    if ev.kind == EVENT_HOST_CALL {
                        let x = host_int_arg(&buf[..ev.len as usize]);
                        assert_eq!(h.host_reply(ev.reply, 0, &dyn_int(x)), OK);
                    }
                }
            })
        })
        .collect();
    for r in readers {
        r.join().unwrap();
    }
    let seen = seen.lock().unwrap();
    for c in &calls {
        let n = seen
            .iter()
            .filter(|e| e.0 == *c && e.1 == EVENT_FINISHED)
            .count();
        assert_eq!(n, 1, "call {c} finished {n} times");
    }
    for c in &hc {
        let host = seen
            .iter()
            .position(|e| e.0 == *c && e.1 == EVENT_HOST_CALL);
        let fin = seen.iter().position(|e| e.0 == *c && e.1 == EVENT_FINISHED);
        assert!(
            host.is_some() && fin.is_some(),
            "call {c}: {host:?} {fin:?}"
        );
        assert!(host < fin, "call {c}: FINISHED before its host call");
    }
    assert_eq!(h.stats()["events_queued"], 0);
    h.shutdown();
}

/// One worker, busy computing: the scheduler preempts the computation after
/// its time slice, so the pump starts the next call and it finishes first.
/// A deadline that passes while a call computes does not end it.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn a_busy_worker_is_preempted_for_the_next_call() {
    let h = Host::load_with(&pack("lib_one_worker_dl", "library.baml"), true, 1, 0);
    let n = 600_000_000;
    let busy = h.call_t("spin", &int_arg(n), 20);
    thread::sleep(Duration::from_millis(100));
    let c = h.call("echo_int", &int_arg(1));
    assert_eq!(h.wait(c, Duration::from_secs(120)), (RETURNED, i64b(1)));
    assert!(
        !h.done.lock().unwrap().contains_key(&busy),
        "the computation ended before the next call did"
    );
    assert_eq!(
        h.wait(busy, Duration::from_secs(120)),
        (RETURNED, i64b(spin_value(n)))
    );
    assert_eq!(h.stats()["deadlines"], 0);
    h.shutdown();
}

/// A deadline or a cancel that comes before the call starts ends it with
/// that status, without running it (each call waits 300 ms on its worker
/// before it starts, `BAML_LIB_DEBUG_DELAY_START_US`).
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn deadline_and_cancel_before_start() {
    run_child_test(
        "child_before_start",
        &[("BAML_LIB_DEBUG_DELAY_START_US", "300000")],
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by deadline_and_cancel_before_start"]
fn child_before_start() {
    if !in_child() {
        return;
    }
    let h = Host::load(&pack("lib_before_start", "library.baml"), true);
    let timed = h.call_t("echo_int", &int_arg(1), 50);
    let cancelled = h.call("nap", &int_arg(60_000));
    assert_eq!(h.cancel(cancelled), OK);
    assert_eq!(h.wait(timed, Duration::from_secs(30)).0, TIMED_OUT);
    assert_eq!(h.wait(cancelled, Duration::from_secs(30)).0, CANCELLED);
    assert_eq!(h.stats()["deadlines"], 0);
    h.shutdown();
}

// ============================================================================
// Function values and futures as handles (target kind 1)
// ============================================================================

const UNKNOWN_HANDLE: i32 = 5;

/// Self-describing arguments of a call through a function value: a count,
/// then each int with tag 2.
fn dyn_ints(xs: &[i64]) -> Vec<u8> {
    let mut w = W::new().u32(xs.len() as u32);
    for x in xs {
        w = w.u8(2).i64(*x);
    }
    w.bytes()
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn function_values_by_handle() {
    let h = main_host();
    let add10 = h.handle_from("make_adder", &int_arg(10));
    // Self-describing arguments and result, sync and async.
    assert_eq!(
        h.call_value_sync(add10, &dyn_ints(&[5]), 0),
        (RETURNED, dyn_int(15))
    );
    let c = h.call_value(add10, &dyn_ints(&[7]), 0);
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, dyn_int(17)));
    // The wrong number of arguments, or a wrong type, is refused.
    let r = h.call_value_sync(add10, &dyn_ints(&[5, 6]), 0);
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("takes 1 arguments"), "{}", text(&r));
    let r = h.call_value_sync(add10, &W::new().u32(1).u8(4).str("x").bytes(), 0);
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Passed back as a whole parameter of its exact type (kind 0 = handle).
    let args = W::new().arg().u8(0).u64(add10).arg().i64(7).bytes();
    assert_eq!(h.sync("apply", &args), (RETURNED, i64b(17)));
    assert_eq!(h.run("apply", &args), (RETURNED, i64b(17)));
    // A top-level function as a value.
    let f = h.handle_from("get_add2", &[]);
    assert_eq!(
        h.call_value_sync(f, &dyn_ints(&[40, 2]), 0),
        (RETURNED, dyn_int(42))
    );
    // A class argument and result, self-describing (tag 10, type id, typed fields).
    let pf = h.handle_from("make_person_fn", &[]);
    let person_dyn = |age: i64| {
        person(
            W::new().u8(10).u32(h.type_id("Person")),
            "Ada",
            age,
            "Main",
            3,
        )
    };
    let args = W::new()
        .u32(1)
        .bytes()
        .into_iter()
        .chain(person_dyn(20).bytes())
        .collect::<Vec<u8>>();
    assert_eq!(
        h.call_value_sync(pf, &args, 0),
        (RETURNED, person_dyn(40).bytes())
    );
    // A function value that throws: Threw, the value self-describing.
    let failer = h.handle_from("make_failer", &[]);
    let r = h.call_value_sync(failer, &dyn_ints(&[9]), 0);
    assert_eq!(r.0, THREW, "{}", text(&r));
    // A non-function handle is refused as a target.
    let tok = h.handle_from("make_token", &[]);
    let r = h.call_value_sync(tok, &W::new().u32(0).bytes(), 0);
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("does not name a function"),
        "{}",
        text(&r)
    );
    // A function value inside another value is issued with the element's
    // declared type: callable too.
    let (st, bytes) = h.sync("make_adders", &int_arg(1));
    assert_eq!(st, RETURNED);
    assert_eq!(&bytes[..4], &2u32.to_le_bytes());
    let inner = u64::from_le_bytes(bytes[4..12].try_into().unwrap());
    assert_eq!(
        h.call_value_sync(inner, &dyn_ints(&[1]), 0),
        (RETURNED, dyn_int(2))
    );
    // Released: refused, sync and async, never a crash; a second release
    // is UNKNOWN_HANDLE.
    for x in [
        add10,
        f,
        pf,
        failer,
        tok,
        inner,
        u64::from_le_bytes(bytes[12..20].try_into().unwrap()),
    ] {
        assert_eq!(h.release(x), OK);
        assert_eq!(h.release(x), UNKNOWN_HANDLE);
    }
    let r = h.call_value_sync(add10, &dyn_ints(&[5]), 0);
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("released"), "{}", text(&r));
    let c = h.call_value(add10, &dyn_ints(&[5]), 0);
    assert_eq!(h.wait(c, Duration::from_secs(60)).0, REFUSED);
    let r = h.sync(
        "apply",
        &W::new().arg().u8(0).u64(add10).arg().i64(7).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
}

/// Deadlines and cancel reach a call through a function value where it
/// waits; a host closure returned to the host can be called back.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn function_values_wait_cancel_and_host_closures() {
    let h = main_host();
    let napper = h.handle_from("make_napper", &[]);
    assert_eq!(
        h.call_value_sync(napper, &dyn_ints(&[20]), 0),
        (RETURNED, dyn_int(20))
    );
    let r = h.call_value_sync(napper, &dyn_ints(&[60_000]), 100);
    assert_eq!(r.0, TIMED_OUT);
    let c = h.call_value(napper, &dyn_ints(&[60_000]), 100);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    let c = h.call_value(napper, &dyn_ints(&[60_000]), 0);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // A host function passed in and returned: a handle to the library's
    // closure; calling it makes a host call.
    h.add_host_fn(950, |args| Some((0, dyn_int(host_int_arg(args) * 3))));
    let hf = h.handle_from("echo_fn", &host_fn_arg(W::new(), 950).bytes());
    let c = h.call_value(hf, &dyn_ints(&[5]), 0);
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, dyn_int(15)));
    for x in [napper, hf] {
        assert_eq!(h.release(x), OK);
    }
}

/// The target and the handles a call names stay valid until the library
/// has read them: the host may release them as soon as the call function
/// returns. A released handle is refused when named again, even while
/// accepted bytes still pin it.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn function_value_target_released_after_call() {
    let h = Host::load_with(&pack("lib_one_worker_fv", "library.baml"), true, 1, 0);
    let start = h.stats()["handles"].as_u64().unwrap();
    for cancel in [false, true] {
        let f = h.handle_from("make_adder", &int_arg(1));
        let g = h.handle_from("make_adder", &int_arg(100));
        // The only worker computes: the calls below cannot start yet.
        let busy = h.call("spin", &int_arg(300_000_000));
        thread::sleep(Duration::from_millis(50));
        let c = h.call_value(f, &dyn_ints(&[7]), 0);
        let c2 = h.call("apply", &W::new().arg().u8(0).u64(g).arg().i64(1).bytes());
        assert_eq!(h.release(f), OK);
        assert_eq!(h.release(g), OK);
        assert_eq!(h.release(f), UNKNOWN_HANDLE, "a second release");
        if cancel {
            assert_eq!(h.cancel(c), OK);
        }
        // Named again after the release: refused, sync and async (as a
        // target at once; in the bytes of `apply`, which may wait and so
        // runs on the busy worker, when it is decoded).
        let r = h.call_value_sync(f, &dyn_ints(&[1]), 0);
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        let r = h.sync("apply", &W::new().arg().u8(0).u64(g).arg().i64(1).bytes());
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        assert_eq!(h.wait(busy, Duration::from_secs(120)).0, RETURNED);
        let r = h.wait(c, Duration::from_secs(60));
        if cancel {
            assert_eq!(r.0, CANCELLED, "{}", text(&r));
        } else {
            assert_eq!(r, (RETURNED, dyn_int(8)));
        }
        assert_eq!(h.wait(c2, Duration::from_secs(60)), (RETURNED, i64b(101)));
    }
    assert!(h.wait_for(
        Duration::from_secs(10),
        |h| h.stats()["handles"].as_u64().unwrap() == start
    ));
    h.shutdown();
}

/// A future crosses as a handle and can be passed back, and released.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn future_handles() {
    let h = main_host();
    let fut = h.handle_from("start_nap", &int_arg(20));
    assert_eq!(
        h.run("await_nap", &W::new().arg().u64(fut).bytes()),
        (RETURNED, i64b(20))
    );
    let fut2 = h.handle_from("start_nap", &int_arg(5));
    assert_eq!(
        h.sync("await_nap", &W::new().arg().u64(fut2).bytes()),
        (RETURNED, i64b(5))
    );
    // A future is not a function: refused as a target.
    let r = h.call_value_sync(fut, &W::new().u32(0).bytes(), 0);
    assert_eq!(r.0, REFUSED);
    for x in [fut, fut2] {
        assert_eq!(h.release(x), OK);
    }
    let r = h.sync("await_nap", &W::new().arg().u64(fut).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
}

/// Where calls cannot switch tasks, a call through a function value is
/// refused (nothing says the value does not wait).
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[test]
fn function_values_are_refused_without_task_switching() {
    let h = main_host();
    let add10 = h.handle_from("make_adder", &int_arg(10));
    let r = h.call_value_sync(add10, &dyn_ints(&[5]), 0);
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("cannot switch tasks"), "{}", text(&r));
    assert_eq!(h.release(add10), OK);
}

// ============================================================================
// Generic functions (`baml_lib_instantiate`)
// ============================================================================

const NOT_INSTANTIABLE: i32 = 9;

type InstFn =
    unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32;

impl Host {
    /// `baml_lib_instantiate`: `(rc, derived id, entry JSON or message)`.
    fn instantiate_raw(&self, func: u64, type_args: &str) -> (i32, u64, String) {
        let f: InstFn = unsafe { *self.lib.get(b"baml_lib_instantiate").unwrap() };
        let mut id = 7u64;
        let mut out = vec![0u8; 8192];
        let mut n = 0usize;
        let rc = unsafe {
            f(
                func,
                type_args.as_ptr(),
                type_args.len(),
                &raw mut id,
                out.as_mut_ptr(),
                out.len(),
                &raw mut n,
            )
        };
        out.truncate(n.min(out.len()));
        (rc, id, String::from_utf8_lossy(&out).to_string())
    }

    /// The derived id of `name` with `type_args`, and its entry.
    fn instantiate(&self, name: &str, type_args: &str) -> (u64, Json) {
        let (rc, id, out) = self.instantiate_raw(self.id(name), type_args);
        assert_eq!(rc, OK, "{name}{type_args}: {out}");
        (id, serde_json::from_str(&out).unwrap())
    }

    /// `call_sync` of a derived id.
    fn sync_id(&self, id: u64, args: &[u8]) -> (u32, Vec<u8>) {
        self.sync_raw(0, id, args, 0)
    }
}

fn generics_host() -> Arc<Host> {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    Arc::clone(
        HOST.get_or_init(|| Host::load(&pack("lib_generics", "library_generics.baml"), true)),
    )
}

const INT: &str = r#"{"kind":"int"}"#;
const STRING: &str = r#"{"kind":"string"}"#;

fn ints_list(xs: &[i64]) -> W {
    let mut w = W::new().u32(xs.len() as u32);
    for x in xs {
        w = w.i64(*x);
    }
    w
}

#[test]
fn generic_functions_with_scalar_and_list_type_arguments() {
    let h = generics_host();
    let (first_int, entry) = h.instantiate("first", &format!("[{INT}]"));
    // The entry is a describe function entry with the substituted signature.
    assert_eq!(entry["id"], first_int);
    assert_eq!(entry["instance_of"], h.id("first"));
    assert_eq!(entry["type_args"], json!([{"kind": "int"}]));
    assert_eq!(entry["type_params"], 0);
    assert_eq!(
        entry["params"][0]["type"],
        json!({"kind": "list", "of": {"kind": "int"}})
    );
    assert_eq!(entry["returns"], json!({"kind": "int"}));
    assert!(first_int as usize >= h.describe["functions"].as_array().unwrap().len());
    assert_eq!(
        h.sync_id(first_int, &ints_list(&[5, 6]).bytes_arg()),
        (RETURNED, i64b(5))
    );
    // string
    let (first_str, _) = h.instantiate("first", &format!("[{STRING}]"));
    assert_ne!(first_str, first_int);
    let args = W::new().arg().u32(2).str("a").str("b").bytes();
    assert_eq!(h.sync_id(first_str, &args), (RETURNED, strb("a")));
    // a list of lists
    let (first_list, _) = h.instantiate("first", r#"[{"kind":"list","of":{"kind":"int"}}]"#);
    let mut w = W::new().arg().u32(2);
    w.0.extend(ints_list(&[1, 2]).bytes());
    w.0.extend(ints_list(&[3]).bytes());
    assert_eq!(
        h.sync_id(first_list, &w.bytes()),
        (RETURNED, ints_list(&[1, 2]).bytes())
    );
    // a union: each element self-describing (tag 2 int, tag 4 string), the
    // result in the member form (member index, then the typed value)
    let (first_u, entry) = h.instantiate(
        "first",
        r#"[{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}]"#,
    );
    assert_eq!(entry["returns"]["kind"], "union");
    let args = W::new().arg().u32(2).u8(4).str("s").u8(2).i64(3).bytes();
    assert_eq!(
        h.sync_id(first_u, &args),
        (RETURNED, W::new().u32(1).str("s").bytes())
    );
    // `T` only in the result
    let (none_int, entry) = h.instantiate("nothing_of", &format!("[{INT}]"));
    assert_eq!(
        entry["returns"],
        json!({"kind": "optional", "of": {"kind": "int"}})
    );
    assert_eq!(h.sync_id(none_int, &[]), (RETURNED, vec![0]));
    // `T` in a list result
    let (rep, _) = h.instantiate("repeat", &format!("[{STRING}]"));
    let args = W::new().arg().str("x").arg().i64(3).bytes();
    assert_eq!(
        h.sync_id(rep, &args),
        (RETURNED, W::new().u32(3).str("x").str("x").str("x").bytes())
    );
    // The same instantiation is the same id; stats count derived functions.
    let before = h.stats()["derived_functions"].as_u64().unwrap();
    assert_eq!(h.instantiate("first", &format!("[{INT}]")).0, first_int);
    assert_eq!(
        h.instantiate("first", r#"[ {"kind" : "int"} ]"#).0,
        first_int
    );
    assert_eq!(h.stats()["derived_functions"].as_u64().unwrap(), before);
    // A derived id through the async path.
    let c = unsafe {
        let a = ints_list(&[9]).bytes_arg();
        (h.call_fn)(0, first_int, a.as_ptr(), a.len(), 0)
    };
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, i64b(9)));
}

#[test]
fn generic_functions_with_classes_and_generic_classes() {
    let h = generics_host();
    let person_t = format!(r#"{{"kind":"class","id":{}}}"#, h.type_id("Person"));
    let person = |name: &str, age: i64| W::new().str(name).i64(age);
    // first<Person>
    let (fp, _) = h.instantiate("first", &format!("[{person_t}]"));
    let mut w = W::new().arg().u32(2);
    w.0.extend(person("Ada", 36).bytes());
    w.0.extend(person("Bob", 7).bytes());
    assert_eq!(
        h.sync_id(fp, &w.bytes()),
        (RETURNED, person("Ada", 36).bytes())
    );
    // wrap<Person> -> Box<Person>; unwrap<int>(Box<int>)
    let (wp, entry) = h.instantiate("wrap", &format!("[{person_t}]"));
    assert_eq!(entry["returns"]["kind"], "class");
    assert_eq!(entry["returns"]["args"][0]["id"], h.type_id("Person"));
    let mut a = W::new().arg();
    a.0.extend(person("Cy", 3).bytes());
    assert_eq!(
        h.sync_id(wp, &a.bytes()),
        (RETURNED, person("Cy", 3).bytes())
    );
    let (ui, _) = h.instantiate("unwrap", &format!("[{INT}]"));
    assert_eq!(
        h.sync_id(ui, &W::new().arg().i64(41).bytes()),
        (RETURNED, i64b(41))
    );
    // A generic class as a type argument: identity<Box<string>>.
    let box_t = format!(
        r#"{{"kind":"class","id":{},"args":[{STRING}]}}"#,
        h.type_id("Box")
    );
    let (ib, _) = h.instantiate("identity", &format!("[{box_t}]"));
    assert_eq!(
        h.sync_id(ib, &W::new().arg().str("in a box").bytes()),
        (RETURNED, strb("in a box"))
    );
    // Two type parameters, and a generic class with both.
    let (pr, entry) = h.instantiate("pair", &format!("[{INT}, {STRING}]"));
    assert_eq!(
        entry["returns"]["args"],
        json!([{"kind": "int"}, {"kind": "string"}])
    );
    let args = W::new().arg().i64(1).arg().str("one").bytes();
    assert_eq!(
        h.sync_id(pr, &args),
        (RETURNED, W::new().i64(1).str("one").bytes())
    );
    let (sw, _) = h.instantiate("swap", &format!("[{INT}, {STRING}]"));
    let args = W::new().arg().i64(2).str("two").bytes();
    assert_eq!(
        h.sync_id(sw, &args),
        (RETURNED, W::new().str("two").i64(2).bytes())
    );
    // An enum-free union of a class and a scalar as a type argument; the
    // result numbers `int` 0, the class 1 (canonical order).
    let (iu, _) = h.instantiate(
        "identity",
        &format!(r#"[{{"kind":"union","members":[{person_t},{INT}]}}]"#),
    );
    let args = W::new().arg().u8(2).i64(5).bytes();
    assert_eq!(
        h.sync_id(iu, &args),
        (RETURNED, W::new().u32(0).i64(5).bytes())
    );
}

#[test]
fn methods_of_generic_classes() {
    let h = generics_host();
    // The class's parameters come first (here its only one).
    let peek = h.id("Stack.peek");
    assert_eq!(h.func_json(peek)["type_params"], 1);
    let (rc, peek_int, out) = h.instantiate_raw(peek, &format!("[{INT}]"));
    assert_eq!(rc, OK, "{out}");
    let entry: Json = serde_json::from_str(&out).unwrap();
    assert_eq!(entry["params"][0]["type"]["args"], json!([{"kind": "int"}]));
    let mut a = W::new().arg();
    a.0.extend(ints_list(&[1, 2, 3]).bytes());
    assert_eq!(
        h.sync_id(peek_int, &a.bytes()),
        (RETURNED, cat_bytes(&[vec![1], i64b(3)]))
    );
    let mut a = W::new().arg();
    a.0.extend(ints_list(&[]).bytes());
    assert_eq!(h.sync_id(peek_int, &a.bytes()), (RETURNED, vec![0]));
    let (rc, size_int, out) = h.instantiate_raw(h.id("Stack.size"), &format!("[{INT}]"));
    assert_eq!(rc, OK, "{out}");
    let mut a = W::new().arg();
    a.0.extend(ints_list(&[4, 5]).bytes());
    assert_eq!(h.sync_id(size_int, &a.bytes()), (RETURNED, i64b(2)));
}

/// A thrown value typed by a type parameter; a callback whose type mentions
/// the type parameters; deadline and cancel on a derived id.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn generic_functions_that_wait_throw_and_call_back() {
    let h = generics_host();
    // The compiler records `throws never` for `throws T` (the generic
    // signature's throws type is lost before the library sees it), so the
    // derived function says `never`; the thrown value still crosses,
    // self-describing.
    let (tt, _) = h.instantiate("throw_t", &format!("[{STRING}]"));
    let r = h.sync_id(tt, &W::new().arg().str("oops").bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    let want = W::new().u8(4).str("oops").bytes();
    assert!(r.1.starts_with(&want), "{}", text(&r));
    let mut tr = Rd(&r.1[want.len()..]);
    let frames = tr.u32();
    assert!(frames >= 1, "expected stack trace frames, got {frames}");
    for _ in 0..frames {
        let len = tr.u32() as usize;
        tr.0 = &tr.0[len..];
    }
    assert!(tr.0.is_empty(), "unexpected trailing bytes");
    // apply_t<int, string>(f: (int) -> string, x: int): the host function's
    // argument is an int, its answer a string.
    let (ap, entry) = h.instantiate("apply_t", &format!("[{INT}, {STRING}]"));
    assert_eq!(
        entry["params"][0]["type"]["params"],
        json!([{"kind": "int"}])
    );
    h.add_host_fn(970, |args| {
        Some((
            0,
            W::new()
                .u8(4)
                .str(&format!("n={}", host_int_arg(args)))
                .bytes(),
        ))
    });
    let args = host_fn_arg(W::new(), 970).arg().i64(12).bytes();
    let c = unsafe { (h.call_fn)(0, ap, args.as_ptr(), args.len(), 0) };
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, strb("n=12")));
    // A function value from a derived function: a handle, called back.
    let (cf, _) = h.instantiate("const_fn", &format!("[{STRING}]"));
    let (st, bytes) = h.sync_id(cf, &W::new().arg().str("kept").bytes());
    assert_eq!(st, RETURNED, "{}", String::from_utf8_lossy(&bytes));
    let f = u64::from_le_bytes(bytes[..8].try_into().unwrap());
    assert_eq!(
        h.call_value_sync(f, &W::new().u32(0).bytes(), 0),
        (RETURNED, W::new().u8(4).str("kept").bytes())
    );
    assert_eq!(h.release(f), OK);
    // Deadline and cancel.
    let (slow, entry) = h.instantiate("slow_identity", &format!("[{STRING}]"));
    assert_eq!(entry["may_wait"], true);
    let args = |ms: i64| W::new().arg().str("s").arg().i64(ms).bytes();
    assert_eq!(h.sync_id(slow, &args(10)), (RETURNED, strb("s")));
    assert_eq!(h.sync_raw(0, slow, &args(60_000), 100).0, TIMED_OUT);
    let a = args(60_000);
    let c = unsafe { (h.call_fn)(0, slow, a.as_ptr(), a.len(), 0) };
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
}

/// The same instantiation from several threads at once: one id.
#[test]
fn instantiation_from_many_threads_gives_one_id() {
    let h = generics_host();
    let t = r#"[{"kind":"map","key":{"kind":"string"},"value":{"kind":"float"}}]"#;
    let before = h.stats()["derived_functions"].as_u64().unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(8));
    let ids: Vec<u64> = (0..8)
        .map(|_| {
            let (h, b) = (Arc::clone(&h), Arc::clone(&barrier));
            thread::spawn(move || {
                b.wait();
                h.instantiate("identity", t).0
            })
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|j| j.join().unwrap())
        .collect();
    assert!(ids.iter().all(|&i| i == ids[0]), "{ids:?}");
    assert_eq!(h.stats()["derived_functions"].as_u64().unwrap(), before + 1);
    // And it is callable: a map<string, float>.
    let args = W::new()
        .arg()
        .u32(1)
        .str("pi")
        .u64(3.5f64.to_bits())
        .bytes();
    assert_eq!(
        h.sync_id(ids[0], &args),
        (
            RETURNED,
            W::new().u32(1).str("pi").u64(3.5f64.to_bits()).bytes()
        )
    );
}

/// A derived id is never reused in the process: one from before a restart
/// is refused as unknown, saying so, and instantiating again gives a new id.
#[test]
fn derived_ids_are_not_reused_after_a_restart() {
    let h = Host::load(&pack("lib_generics_restart", "library_generics.baml"), true);
    let (a, _) = h.instantiate("first", &format!("[{INT}]"));
    let (b, _) = h.instantiate("first", &format!("[{STRING}]"));
    assert_eq!(
        h.sync_id(a, &ints_list(&[1]).bytes_arg()),
        (RETURNED, i64b(1))
    );
    h.shutdown();
    assert_eq!(h.init(), OK);
    let r = h.sync_id(a, &ints_list(&[1]).bytes_arg());
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("instantiated before a restart"),
        "{}",
        text(&r)
    );
    let (a2, _) = h.instantiate("first", &format!("[{INT}]"));
    assert!(a2 != a && a2 != b, "{a} {b} {a2}");
    assert_eq!(
        h.sync_id(a2, &ints_list(&[2]).bytes_arg()),
        (RETURNED, i64b(2))
    );
    let c = unsafe {
        let x = ints_list(&[3]).bytes_arg();
        (h.call_fn)(0, b, x.as_ptr(), x.len(), 0)
    };
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("instantiated before a restart"),
        "{}",
        text(&r)
    );
    h.shutdown();
}

/// A type argument that breaks its parameter's bound is refused at
/// instantiate, naming the bound: `take_pinned<S extends Source<Item =
/// string>>` takes `NameSource` (Item = string), not `CountSource` (Item =
/// int), nor `Person`, which does not implement `Source` at all. Before the
/// check, `CountSource` was accepted and described with a `string` result,
/// and the call failed copying the int it returned.
#[test]
fn instantiate_checks_bounds() {
    let h = generics_host();
    let class = |name: &str| format!(r#"[{{"kind":"class","id":{}}}]"#, h.type_id(name));
    let (ok, entry) = h.instantiate("take_pinned", &class("NameSource"));
    assert_eq!(entry["returns"]["kind"], "string", "{entry}");
    assert_eq!(
        h.sync_id(ok, &W::new().arg().str("ada").bytes()),
        (RETURNED, strb("ada"))
    );
    for (arg, why) in [
        ("CountSource", "does not satisfy the bound"),
        ("Person", "does not satisfy the bound"),
    ] {
        let (rc, id, msg) = h.instantiate_raw(h.id("take_pinned"), &class(arg));
        assert_eq!((rc, id), (NOT_INSTANTIABLE, 0), "{arg}: {msg}");
        assert!(msg.contains(why), "{arg}: {msg}");
        assert!(msg.contains("Source") && msg.contains(arg), "{arg}: {msg}");
    }
}

/// `T.Item` for a generic implementor resolves in a derived function:
/// `Wrap<U>` (Item = `U[]`), `Two<A, B>` (Item = `map<string, B>`),
/// `Nest<U>` (Item = `Wrap<U>`), inside a list (`T.Item[]`), and a narrower
/// pattern (`implements Bag for Fixed<int>`); a `Fixed<string>`, which no
/// block implements, is refused at instantiate, not described `erased`.
#[test]
fn projections_of_generic_implementors() {
    let h = generics_host();
    let class = |name: &str, args: &str| {
        format!(
            r#"{{"kind":"class","id":{},"args":[{args}]}}"#,
            h.type_id(name)
        )
    };
    let int_list = json!({"kind": "list", "of": {"kind": "int"}});
    // One parameter, the binding nesting it in a list.
    let (id, entry) = h.instantiate("bag_item", &format!("[{}]", class("Wrap", INT)));
    assert_eq!(entry["returns"], int_list, "{entry}");
    assert_eq!(
        h.sync_id(id, &int_arg(3)),
        (RETURNED, W::new().u32(2).i64(3).i64(3).bytes())
    );
    // Two parameters, the binding using the second inside a map.
    let (id, entry) = h.instantiate(
        "bag_item",
        &format!(
            "[{}]",
            class("Two", &format!(r#"{{"kind":"string"}},{INT}"#))
        ),
    );
    assert_eq!(
        entry["returns"],
        json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "int"}}),
        "{entry}"
    );
    assert_eq!(
        h.sync_id(id, &W::new().arg().str("a").i64(9).bytes()),
        (RETURNED, W::new().u32(1).str("b").i64(9).bytes())
    );
    // The binding a generic class of the parameter.
    let (id, entry) = h.instantiate("bag_item", &format!("[{}]", class("Nest", INT)));
    assert_eq!(entry["returns"]["kind"], "class", "{entry}");
    assert_eq!(
        entry["returns"]["args"],
        json!([{"kind": "int"}]),
        "{entry}"
    );
    assert_eq!(h.sync_id(id, &int_arg(4)), (RETURNED, i64b(4)));
    // The projection inside a list in the signature.
    let (id, entry) = h.instantiate("bag_items", &format!("[{}]", class("Wrap", INT)));
    assert_eq!(
        entry["returns"],
        json!({"kind": "list", "of": int_list}),
        "{entry}"
    );
    assert_eq!(
        h.sync_id(id, &W::new().arg().u32(2).i64(1).i64(2).bytes()),
        (
            RETURNED,
            W::new()
                .u32(2)
                .u32(2)
                .i64(1)
                .i64(1)
                .u32(2)
                .i64(2)
                .i64(2)
                .bytes()
        )
    );
    // A narrower pattern: `Fixed<int>` implements `Bag`, `Fixed<string>` not.
    let (id, entry) = h.instantiate("bag_item", &format!("[{}]", class("Fixed", INT)));
    assert_eq!(entry["returns"], json!({"kind": "string"}), "{entry}");
    assert_eq!(h.sync_id(id, &int_arg(5)), (RETURNED, strb("fixed 5")));
    let (rc, id, msg) = h.instantiate_raw(
        h.id("bag_item"),
        &format!("[{}]", class("Fixed", r#"{"kind":"string"}"#)),
    );
    assert_eq!((rc, id), (NOT_INSTANTIABLE, 0), "{msg}");
    assert!(msg.contains("Bag") && msg.contains("Fixed"), "{msg}");
}

#[test]
fn instantiation_refusals() {
    let h = generics_host();
    let refused = |func: u64, t: &str, want: &str| {
        let (rc, id, msg) = h.instantiate_raw(func, t);
        assert_eq!((rc, id), (NOT_INSTANTIABLE, 0), "{t}: {msg}");
        assert!(msg.contains(want), "{t}: expected `{want}` in `{msg}`");
    };
    refused(h.id("plain"), &format!("[{INT}]"), "is not generic");
    refused(999_999, &format!("[{INT}]"), "no function with id");
    refused(h.id("first"), "[]", "takes 1 type argument(s) (T), got 0");
    refused(
        h.id("pair"),
        &format!("[{INT}]"),
        "takes 2 type argument(s) (A, B), got 1",
    );
    refused(h.id("first"), "{not json", "not JSON");
    refused(h.id("first"), INT, "a JSON array");
    refused(
        h.id("first"),
        r#"[{"kind":"class","qualified_name":"Nope"}]"#,
        "unknown type `Nope`",
    );
    refused(
        h.id("first"),
        r#"[{"kind":"erased"}]"#,
        "type argument 0 (`T`)",
    );
    // An instantiation is not instantiated again.
    let (fi, _) = h.instantiate("first", &format!("[{INT}]"));
    refused(fi, &format!("[{INT}]"), "already an instantiation");
    // A derived id with bytes of the wrong type is refused like any call.
    let r = h.sync_id(fi, &W::new().arg().u32(1).str("x").bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // A buffer too small for the entry: TOO_SMALL with the id and the length.
    let f: InstFn = unsafe { *h.lib.get(b"baml_lib_instantiate").unwrap() };
    let t = format!("[{INT}]");
    let (mut id, mut n) = (0u64, 0usize);
    let rc = unsafe {
        f(
            h.id("first"),
            t.as_ptr(),
            t.len(),
            &raw mut id,
            std::ptr::null_mut(),
            0,
            &raw mut n,
        )
    };
    assert_eq!((rc, id), (TOO_SMALL, fi));
    assert!(n > 20);
    // Null out-parameters are invalid.
    let rc = unsafe {
        f(
            h.id("first"),
            t.as_ptr(),
            t.len(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            &raw mut n,
        )
    };
    assert_eq!(rc, ERR_INVALID_ARGUMENT);
}

fn cat_bytes(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

impl W {
    /// These bytes as one present argument.
    fn bytes_arg(self) -> Vec<u8> {
        let mut v = vec![1u8];
        v.extend(self.0);
        v
    }
}

// ============================================================================
// Call options: cancel tokens (target kind | 0x100)
// ============================================================================

const TARGET_OPTIONS: u32 = 0x100;

/// An options block with cancel tokens (bit 0), then `args`.
fn with_tokens(tokens: &[u64], args: &[u8]) -> Vec<u8> {
    let mut w = W::new().u32(1).u32(tokens.len() as u32);
    for t in tokens {
        w = w.u64(*t);
    }
    let mut v = w.bytes();
    v.extend_from_slice(args);
    v
}

impl Host {
    fn new_token(&self) -> u64 {
        self.handle_from("baml.spawn.CancelToken.new", &[])
    }

    fn cancel_token(&self, token: u64) {
        let (st, _) = self.sync(
            "baml.spawn.CancelToken.cancel",
            &W::new().arg().u64(token).bytes(),
        );
        assert_eq!(st, RETURNED);
    }

    fn token_cancelled(&self, token: u64) -> bool {
        let (st, b) = self.sync(
            "baml.spawn.CancelToken.is_cancelled",
            &W::new().arg().u64(token).bytes(),
        );
        assert_eq!(st, RETURNED);
        b == [1]
    }

    /// `call` of `name` with cancel tokens.
    fn call_with_tokens(&self, name: &str, tokens: &[u64], args: &[u8]) -> u64 {
        let a = with_tokens(tokens, args);
        let id = unsafe { (self.call_fn)(TARGET_OPTIONS, self.id(name), a.as_ptr(), a.len(), 0) };
        assert_ne!(id, 0);
        id
    }

    fn sync_with_tokens(&self, name: &str, tokens: &[u64], args: &[u8]) -> (u32, Vec<u8>) {
        self.sync_raw(TARGET_OPTIONS, self.id(name), &with_tokens(tokens, args), 0)
    }
}

#[test]
fn describe_lists_capabilities_and_the_cancel_token() {
    let h = main_host();
    assert_eq!(
        h.describe["capabilities"],
        json!(["instantiate", "call_options", "sysops"])
    );
    for m in ["new", "any", "cancel", "is_cancelled"] {
        assert!(
            h.ids.contains_key(&format!("baml.spawn.CancelToken.{m}")),
            "{m}"
        );
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn a_cancel_token_cancels_the_calls_passed_with_it() {
    let h = main_host();
    // Async: cancelling the token (its own BAML method) cancels the call.
    let t = h.new_token();
    let c = h.call_with_tokens("nap", &[t], &int_arg(60_000));
    thread::sleep(Duration::from_millis(50));
    let start = Instant::now();
    h.cancel_token(t);
    assert_eq!(h.wait(c, Duration::from_secs(30)), (CANCELLED, Vec::new()));
    assert!(start.elapsed() < Duration::from_secs(5));
    // Sync, cancelled from another thread while call_sync blocks.
    let t2 = h.new_token();
    let h2 = Arc::clone(&h);
    let timer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        h2.cancel_token(t2);
    });
    let start = Instant::now();
    assert_eq!(
        h.sync_with_tokens("nap", &[t2], &int_arg(60_000)).0,
        CANCELLED
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    timer.join().unwrap();
    // One token for several calls: all are cancelled.
    let t3 = h.new_token();
    let cs: Vec<u64> = (0..5)
        .map(|_| h.call_with_tokens("nap", &[t3], &int_arg(60_000)))
        .collect();
    thread::sleep(Duration::from_millis(50));
    h.cancel_token(t3);
    for c in cs {
        assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    }
    // A token already cancelled: the call starts cancelled, sync and async,
    // even one that never waits.
    assert_eq!(
        h.sync_with_tokens("echo_int", &[t], &int_arg(1)).0,
        CANCELLED
    );
    let c = h.call_with_tokens("echo_int", &[t], &int_arg(1));
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // One direction only: cancelling the call leaves the token as it was.
    let t4 = h.new_token();
    let c = h.call_with_tokens("nap", &[t4], &int_arg(60_000));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    assert!(!h.token_cancelled(t4));
    // A composite token (CancelToken.any) and two tokens on one call: any
    // source cancels the call; the call's token cancels none of them.
    let (a, b) = (h.new_token(), h.new_token());
    let any = h.handle_from(
        "baml.spawn.CancelToken.any",
        &W::new().arg().u32(2).u64(a).u64(b).bytes(),
    );
    let c1 = h.call_with_tokens("nap", &[any], &int_arg(60_000));
    let c2 = h.call_with_tokens("nap", &[t4, b], &int_arg(60_000));
    thread::sleep(Duration::from_millis(50));
    h.cancel_token(b);
    assert_eq!(h.wait(c1, Duration::from_secs(30)).0, CANCELLED);
    assert_eq!(h.wait(c2, Duration::from_secs(30)).0, CANCELLED);
    assert!(!h.token_cancelled(a));
    assert!(!h.token_cancelled(t4));
    // Cancelling from BAML code (a function that cancels the token it gets)
    // reaches a call passed the same token.
    let t5 = h.new_token();
    let c = h.call_with_tokens("nap", &[t5], &int_arg(60_000));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        h.sync("cancel_it", &W::new().arg().u64(t5).bytes()).0,
        RETURNED
    );
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // A call that computes past the token's cancellation returns its value.
    let t6 = h.new_token();
    let n = 300_000_000;
    let c = h.call_with_tokens("spin", &[t6], &int_arg(n));
    thread::sleep(Duration::from_millis(50));
    h.cancel_token(t6);
    assert_eq!(
        h.wait(c, Duration::from_secs(120)),
        (RETURNED, i64b(spin_value(n)))
    );
    // A function value called with a token.
    let napper = h.handle_from("make_napper", &[]);
    let t7 = h.new_token();
    let bytes = with_tokens(&[t7], &dyn_ints(&[60_000]));
    let c = unsafe { (h.call_fn)(1 | TARGET_OPTIONS, napper, bytes.as_ptr(), bytes.len(), 0) };
    thread::sleep(Duration::from_millis(50));
    h.cancel_token(t7);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // The token handle may be released once the call function returned.
    let t8 = h.new_token();
    let c = h.call_with_tokens("nap", &[t8], &int_arg(20));
    assert_eq!(h.release(t8), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)), (RETURNED, i64b(20)));
    for x in [t, t2, t3, t4, a, b, any, t5, t6, napper, t7] {
        assert_eq!(h.release(x), OK);
    }
}

#[test]
fn call_option_refusals() {
    let h = main_host();
    let t = h.new_token();
    // Options with no cancel token: an ordinary call.
    let plain = W::new()
        .u32(0)
        .bytes()
        .into_iter()
        .chain(int_arg(4))
        .collect::<Vec<u8>>();
    assert_eq!(
        h.sync_raw(TARGET_OPTIONS, h.id("echo_int"), &plain, 0),
        (RETURNED, i64b(4))
    );
    let refused = |bytes: Vec<u8>, want: &str| {
        let r = h.sync_raw(TARGET_OPTIONS, h.id("echo_int"), &bytes, 0);
        assert_eq!(r.0, REFUSED, "{want}");
        assert!(
            text(&r).contains(want),
            "expected `{want}` in `{}`",
            text(&r)
        );
        let c = unsafe {
            (h.call_fn)(
                TARGET_OPTIONS,
                h.id("echo_int"),
                bytes.as_ptr(),
                bytes.len(),
                0,
            )
        };
        let r = h.wait(c, Duration::from_secs(30));
        assert_eq!(r.0, REFUSED, "{want}");
        assert!(
            text(&r).contains(want),
            "expected `{want}` in `{}`",
            text(&r)
        );
    };
    // An option bit the library does not know is refused, never skipped.
    refused(
        W::new().u32(0b101).bytes(),
        "call option bit 2 is not known",
    );
    refused(W::new().u32(1).bytes(), "cancel token count");
    refused(W::new().u32(1).u32(3).u64(t).bytes(), "do not fit");
    // A handle that is not a CancelToken, or a released one.
    let f = h.handle_from("make_adder", &int_arg(1));
    refused(
        with_tokens(&[f], &int_arg(1)),
        "is not a baml.spawn.CancelToken",
    );
    let gone = h.new_token();
    assert_eq!(h.release(gone), OK);
    refused(with_tokens(&[gone], &int_arg(1)), "unknown or released");
    refused(
        with_tokens(&[0x1234_5678], &int_arg(1)),
        "unknown or released",
    );
    assert_eq!(h.release(f), OK);
    assert_eq!(h.release(t), OK);
}

// ============================================================================
// Shutdown
// ============================================================================

/// Shutdown with many async calls in flight (sleeping, computing, queued),
/// results kept for `take` that nobody took, then init again: nothing of the
/// old library is left, and the new one works.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shutdown_with_calls_in_flight_and_kept_results() {
    let host = Host::load(&pack("lib_shutdown_many", "library.baml"), true);
    // A result nobody takes.
    let s = "y".repeat(600);
    let args = W::new().arg().str(&s).bytes();
    let mut small = [0u8; 4];
    let mut r = Res::default();
    let rc = unsafe {
        (host.call_sync_fn)(
            0,
            host.id("echo_string"),
            args.as_ptr(),
            args.len(),
            0,
            small.as_mut_ptr(),
            small.len(),
            &raw mut r,
        )
    };
    assert_eq!(rc, TOO_SMALL);
    assert_eq!(host.stats()["results_kept"], 1);
    let sleeping: Vec<u64> = (0..300)
        .map(|_| host.call("nap", &int_arg(60_000)))
        .collect();
    let _computing = host.call("spin", &int_arg(100_000_000));
    let _timed: Vec<u64> = (0..50)
        .map(|_| host.call_t("nap", &int_arg(60_000), 30_000))
        .collect();
    assert!(
        host.wait_for(Duration::from_secs(30), |h| h.stats()["calls_in_flight"]
            == 351)
    );
    let t = Instant::now();
    host.shutdown();
    assert!(
        t.elapsed() < Duration::from_secs(30),
        "shutdown took {:?}",
        t.elapsed()
    );
    // The kept result went with the library.
    let mut n = 0usize;
    assert_eq!(
        unsafe { (host.take_fn)(r.call, std::ptr::null_mut(), 0, &raw mut n) },
        ERR_NOT_INITIALIZED
    );
    assert_eq!(host.init(), OK);
    let st = host.stats();
    for key in [
        "calls_in_flight",
        "results_kept",
        "deadlines",
        "host_calls_waiting",
        "events_queued",
    ] {
        assert_eq!(st[key], 0, "{key}: {st}");
    }
    assert_eq!(host.cancel(sleeping[0]), UNKNOWN_CALL);
    // The tasks parked at shutdown keep nothing of the old library alive:
    // its engine, scheduler and heap were freed (debug builds count them).
    if cfg!(debug_assertions) {
        assert_eq!(host.stats()["libraries_alive"], 1, "{}", host.stats());
    }
    assert_eq!(host.run("nap", &int_arg(5)), (RETURNED, i64b(5)));
    assert_eq!(host.sync("echo_int", &int_arg(9)), (RETURNED, i64b(9)));
    host.shutdown();
}

/// `shutdown` waits for a sync call that computes, ends one that waits with
/// Cancelled, and `init` works again at once.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shutdown_waits_for_sync_calls() {
    let host = Host::load(&pack("lib_shutdown_wait", "library_other.baml"), false);
    let h1 = Arc::clone(&host);
    let sleeper = thread::spawn(move || h1.sync("late", &int_arg(60_000)).0);
    let n: i64 = 300_000_000;
    let h2 = Arc::clone(&host);
    let counter = thread::spawn(move || h2.sync("count_up", &int_arg(n)));
    let deadline = Instant::now() + Duration::from_secs(30);
    while host.stats()["calls_in_flight"] != json!(2) {
        assert!(
            Instant::now() < deadline,
            "calls never started: {}",
            host.stats()
        );
        thread::yield_now();
    }
    // An async call that waits: it ends without an event.
    let fd = unsafe { (host.wake_fd_fn)() };
    let _c = host.call("late", &int_arg(60_000));
    host.shutdown();
    assert_eq!(sleeper.join().unwrap(), CANCELLED);
    let r = counter.join().unwrap();
    assert_eq!(r, (RETURNED, i64b(spin_value(n))), "{}", text(&r));
    // The wake descriptor is closed.
    assert_eq!(unsafe { libc::fcntl(fd, libc::F_GETFD) }, -1);
    assert_eq!(host.init(), OK);
    assert_eq!(host.sync("triple", &int_arg(5)), (RETURNED, i64b(15)));
    host.shutdown();
}

/// Shutdown while host calls wait, async and sync.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shutdown_with_host_calls_waiting() {
    let host = Host::load(&pack("lib_shutdown_host", "library.baml"), true);
    host.add_host_fn(700, |_| None);
    let c = host.call("apply", &host_fn_arg(W::new(), 700).arg().i64(1).bytes());
    let reply = host.reply_of(c);
    let h2 = Arc::clone(&host);
    let (tx, rx) = std::sync::mpsc::channel();
    let t = thread::spawn(move || {
        let (rc, res, _) = h2.sync_rc("apply", &host_fn_arg(W::new(), 701).arg().i64(1).bytes(), 0);
        assert_eq!(rc, HOST_CALL);
        tx.send(res.reply).unwrap();
    });
    let sync_reply = rx.recv_timeout(Duration::from_secs(30)).unwrap();
    t.join().unwrap();
    assert_eq!(host.stats()["host_calls_waiting"], 2);
    host.shutdown();
    assert_eq!(host.host_reply(reply, 0, &dyn_int(1)), ERR_NOT_INITIALIZED);
    assert_eq!(
        host.reply_sync_rc(sync_reply, 0, &dyn_int(1)).0,
        ERR_NOT_INITIALIZED
    );
    assert_eq!(host.init(), OK);
    assert_eq!(host.stats()["host_calls_waiting"], 0);
    assert_eq!(
        host.reply_sync_rc(sync_reply, 0, &dyn_int(1)).0,
        UNKNOWN_REPLY
    );
    assert_eq!(host.sync("echo_int", &int_arg(3)), (RETURNED, i64b(3)));
    host.shutdown();
}

/// `cancel` and `host_reply` hold the library while they use its scheduler:
/// a shutdown on another thread waits for them.
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn cancel_and_reply_race_shutdown() {
    run_child_test(
        "child_shutdown_races",
        &[("BAML_LIB_DEBUG_DELAY_RACE_US", "400000")],
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by cancel_and_reply_race_shutdown"]
fn child_shutdown_races() {
    if !in_child() {
        return;
    }
    let path = pack("lib_races", "library.baml");
    for what in ["cancel", "host_reply"] {
        let h = Host::load(&path, true);
        let c = h.call("apply", &host_fn_arg(W::new(), 660).arg().i64(1).bytes());
        let reply = h.reply_of(c);
        let h2 = Arc::clone(&h);
        let racer = thread::spawn(move || {
            if what == "cancel" {
                h2.cancel(c)
            } else {
                h2.host_reply(reply, 0, &dyn_int(1))
            }
        });
        // The racer is now inside, sleeping where it holds its target.
        thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        h.shutdown();
        let waited = t.elapsed();
        let rc = racer.join().unwrap();
        assert_eq!(rc, OK, "{what} failed while shutdown ran");
        assert!(
            waited >= Duration::from_millis(200),
            "shutdown returned after {waited:?} while {what} still used the scheduler"
        );
    }
}

// ============================================================================
// pack --shared
// ============================================================================

#[test]
fn pack_errors_are_clear() {
    // A missing boundary archive.
    let (_, res) = pack_with(
        "err_boundary",
        &fixture("library_other.baml"),
        &[
            "--boundary-lib".into(),
            "/nonexistent/libbex2_boundary.a".into(),
        ],
    );
    assert!(!res.status.success());
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(err.contains("boundary library not found"), "{err}");
    // A missing std archive directory, for a program that needs one
    // (`string.trim` is in `std_core`).
    let (_, res) = pack_with(
        "err_std",
        &fixture("library_std.baml"),
        &["--std-lib-dir".into(), "/nonexistent".into()],
    );
    assert!(!res.status.success());
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(err.contains("not found"), "{err}");
    // A boundary archive that is not one (here, an std archive): the link
    // fails and says how to build the right one.
    let std_core = env_path("BAML_NATIVE_STD_LIB_DIR", workspace_target()).join("libstd_core.a");
    let (_, res) = pack_with(
        "err_not_boundary",
        &fixture("library_other.baml"),
        &["--boundary-lib".into(), std_core.into_os_string()],
    );
    assert!(!res.status.success());
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(err.contains("--features library"), "{err}");
    // And the std program packs and runs with the std archives.
    let h = Host::load(&pack("lib_std", "library_std.baml"), false);
    assert_eq!(
        h.sync("tidy", &W::new().arg().str("  hi  ").bytes()),
        (RETURNED, strb("hi"))
    );
    h.shutdown();
}

// ============================================================================
// Real I/O: files, HTTP, TCP, WebSocket, through baml_lib_call and
// baml_lib_call_sync. Every server is the test's own, on 127.0.0.1 with a
// port the OS picks: nothing leaves the machine.
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
mod real_io {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::atomic::AtomicUsize,
    };

    use super::*;

    pub(super) fn io_host() -> Arc<Host> {
        static HOST: OnceLock<Arc<Host>> = OnceLock::new();
        Arc::clone(HOST.get_or_init(|| Host::load(&pack("lib_io", "library_io.baml"), true)))
    }

    pub(super) fn str_args(xs: &[&str]) -> Vec<u8> {
        let mut w = W::new();
        for x in xs {
            w = w.arg().str(x);
        }
        w.bytes()
    }

    pub(super) fn handle_arg(h: u64) -> Vec<u8> {
        W::new().arg().u64(h).bytes()
    }

    /// The result of a call that returned a string, as text.
    pub(super) fn returned_text(r: &(u32, Vec<u8>)) -> String {
        assert_eq!(
            r.0,
            RETURNED,
            "status {}: {}",
            r.0,
            String::from_utf8_lossy(&r.1)
        );
        let n = u32::from_le_bytes(r.1[..4].try_into().unwrap()) as usize;
        String::from_utf8(r.1[4..4 + n].to_vec()).unwrap()
    }

    /// A thrown value (status Threw), as the lossy text of its bytes: the
    /// error's class and message are UTF-8 inside.
    pub(super) fn thrown_text(r: &(u32, Vec<u8>)) -> String {
        assert_eq!(
            r.0,
            THREW,
            "status {}: {}",
            r.0,
            String::from_utf8_lossy(&r.1)
        );
        String::from_utf8_lossy(&r.1).to_string()
    }

    /// A port nothing listens on (bound, then closed).
    pub(super) fn closed_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    /// What one HTTP server saw, counted per connection. Each server has its
    /// own, so tests running at the same time do not mix their counts.
    #[derive(Default)]
    pub(super) struct HttpStats {
        /// Connections `accept` returned.
        pub(super) accepted: AtomicUsize,
        /// Connections closed by the client before a whole request.
        pub(super) empty: AtomicUsize,
        /// Requests read in full, and those for `/hello`.
        pub(super) requests: AtomicUsize,
        pub(super) hello: AtomicUsize,
        /// Responses written and flushed.
        pub(super) answered: AtomicUsize,
        /// After the response: the client closed its side (it read the
        /// response and is done), or did not within 5 s.
        pub(super) client_closed: AtomicUsize,
        pub(super) drain_timeouts: AtomicUsize,
        /// Errors, with the step they happened in.
        pub(super) errors: Mutex<Vec<String>>,
    }

    impl HttpStats {
        pub(super) fn summary(&self) -> String {
            let n = |c: &AtomicUsize| c.load(Ordering::SeqCst);
            format!(
                "accepted {} empty {} requests {} (hello {}) answered {} client_closed {} \
                 drain_timeouts {} errors {:?}",
                n(&self.accepted),
                n(&self.empty),
                n(&self.requests),
                n(&self.hello),
                n(&self.answered),
                n(&self.client_closed),
                n(&self.drain_timeouts),
                self.errors.lock().unwrap()
            )
        }

        fn error(&self, e: String) {
            self.errors.lock().unwrap().push(e);
        }
    }

    pub(super) struct HttpServer {
        pub(super) addr: String,
        pub(super) stats: Arc<HttpStats>,
    }

    /// A minimal HTTP/1.1 server, one thread per connection:
    /// - `GET /hello` → 200, header `x-test: yes`, body `hello`;
    /// - `GET /slow` → the same after 3 s;
    /// - `POST /echo` → 201, body `x-sent=<header x-sent> body=<body>`.
    pub(super) fn http_server() -> HttpServer {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let stats = Arc::new(HttpStats::default());
        let st = Arc::clone(&stats);
        thread::spawn(move || {
            for conn in l.incoming() {
                match conn {
                    Ok(conn) => {
                        st.accepted.fetch_add(1, Ordering::SeqCst);
                        let st = Arc::clone(&st);
                        thread::spawn(move || serve_http(conn, &st));
                    }
                    Err(e) => st.error(format!("accept: {e}")),
                }
            }
        });
        HttpServer { addr, stats }
    }

    fn serve_http(mut conn: TcpStream, st: &HttpStats) {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            match conn.read(&mut chunk) {
                Ok(0) => {
                    st.empty.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) => return st.error(format!("read request: {e}")),
            }
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let header = |name: &str| {
            head.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case(name)
                    .then(|| v.trim().to_string())
            })
        };
        let len: usize = header("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        while buf.len() < head_end + len {
            match conn.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(e) => return st.error(format!("read body: {e}")),
            }
        }
        st.requests.fetch_add(1, Ordering::SeqCst);
        let body =
            String::from_utf8_lossy(&buf[head_end..(head_end + len).min(buf.len())]).to_string();
        let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
        let (status, text) = match path.as_str() {
            "/hello" => {
                st.hello.fetch_add(1, Ordering::SeqCst);
                ("200 OK", "hello".to_string())
            }
            "/slow" => {
                thread::sleep(Duration::from_secs(3));
                ("200 OK", "slow".to_string())
            }
            "/echo" => (
                "201 Created",
                format!(
                    "x-sent={} body={body}",
                    header("x-sent").unwrap_or_default()
                ),
            ),
            _ => ("404 Not Found", "nope".to_string()),
        };
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nx-test: yes\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        if let Err(e) = conn.write_all(resp.as_bytes()).and_then(|()| conn.flush()) {
            return st.error(format!("write response: {e}"));
        }
        st.answered.fetch_add(1, Ordering::SeqCst);
        // A graceful close: stop writing, then drain what the client still
        // sends until it closes, so closing never resets the connection
        // (which could discard the response before the client reads it).
        if let Err(e) = conn.shutdown(std::net::Shutdown::Write) {
            return st.error(format!("shutdown: {e}"));
        }
        let _ = conn.set_read_timeout(Some(Duration::from_secs(5)));
        let mut sink = [0u8; 1024];
        loop {
            match conn.read(&mut sink) {
                Ok(0) => {
                    st.client_closed.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                Ok(_) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    st.drain_timeouts.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                Err(e) => return st.error(format!("drain: {e}")),
            }
        }
    }

    /// Echoes every byte back, one thread per connection.
    pub(super) fn tcp_echo_server() -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        thread::spawn(move || {
            for mut conn in l.incoming().flatten() {
                thread::spawn(move || {
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = conn.read(&mut buf) {
                        if n == 0 || conn.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        addr
    }

    /// Accepts connections and never writes (a read on them blocks).
    pub(super) fn tcp_silent_server() -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        thread::spawn(move || {
            let mut kept = Vec::new();
            for conn in l.incoming().flatten() {
                kept.push(conn);
            }
        });
        addr
    }

    /// A WebSocket server that echoes every text and binary message.
    pub(super) fn ws_echo_server() -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        thread::spawn(move || {
            for conn in l.incoming().flatten() {
                thread::spawn(move || {
                    let Ok(mut ws) = tungstenite::accept(conn) else {
                        return;
                    };
                    while let Ok(msg) = ws.read() {
                        if msg.is_close() {
                            break;
                        }
                        if (msg.is_text() || msg.is_binary()) && ws.send(msg).is_err() {
                            break;
                        }
                    }
                });
            }
        });
        format!("ws://{addr}/")
    }

    /// A fresh path in the temporary directory.
    pub(super) fn temp_path(name: &str) -> String {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        crate::tmpdirs::run_dir(&std::env::temp_dir(), "bex2-boundary-io-")
            .join(format!("{n}-{name}"))
            .to_string_lossy()
            .to_string()
    }
}

/// Files: a BAML function writes a file and another reads it back, through
/// both call functions; reading a missing file ends Threw with an error the
/// host can read.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_files_write_read_and_missing() {
    use real_io::*;
    let h = io_host();
    let path = temp_path("a.txt");
    let content = "first line\nsecond é line";
    let r = h.sync("write_file", &str_args(&[&path, content]));
    assert_eq!(r, (RETURNED, i64b(content.len() as i64)));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
    assert_eq!(
        returned_text(&h.sync("read_file", &str_args(&[&path]))),
        content
    );
    assert_eq!(
        returned_text(&h.run("read_file", &str_args(&[&path]))),
        content
    );
    // Missing: thrown, sync and async.
    let missing = temp_path("missing.txt");
    for r in [
        h.sync("read_file", &str_args(&[&missing])),
        h.run("read_file", &str_args(&[&missing])),
    ] {
        let t = thrown_text(&r);
        assert!(
            t.contains("missing.txt") || t.to_lowercase().contains("no such file"),
            "{t}"
        );
    }
    let _ = std::fs::remove_file(&path);
}

/// HTTP against a server the test starts: status, a header and the body
/// (read inside BAML), a POST with a header and a body, a refused
/// connection and a timeout as thrown values.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_http_requests() {
    use real_io::*;
    let h = io_host();
    let srv = http_server();
    let addr = &srv.addr;
    let url = format!("http://{addr}/hello");
    assert_eq!(
        returned_text(&h.sync("http_get", &str_args(&[&url]))),
        "200 yes hello"
    );
    assert_eq!(
        returned_text(&h.run("http_get", &str_args(&[&url]))),
        "200 yes hello"
    );
    let echo = format!("http://{addr}/echo");
    assert_eq!(
        returned_text(&h.sync("http_post", &str_args(&[&echo, "payload"]))),
        "201 x-sent=yes body=payload"
    );
    // Refused connection: thrown.
    let refused = format!("http://127.0.0.1:{}/hello", closed_port());
    let t = thrown_text(&h.sync("http_get", &str_args(&[&refused])));
    assert!(!t.is_empty());
    // A timeout of 200 ms against a server that answers after 3 s: thrown.
    let slow = format!("http://{addr}/slow");
    let t0 = Instant::now();
    let mut w = W::new().arg().str(&slow);
    w = w.arg().i64(200);
    let r = h.sync("http_get_timeout", &w.bytes());
    let t = thrown_text(&r);
    assert!(t.to_lowercase().contains("timeout"), "{t}");
    assert!(t0.elapsed() < Duration::from_secs(3), "{:?}", t0.elapsed());
}

/// TCP: connect, write, read against a local echo server; and a listener in
/// BAML that the test connects to.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_tcp_client_and_listener() {
    use std::{
        io::{Read, Write},
        net::TcpStream,
    };

    use real_io::*;
    let h = io_host();
    let echo = tcp_echo_server();
    assert_eq!(
        returned_text(&h.sync("tcp_echo", &str_args(&[&echo, "ping"]))),
        "ping"
    );
    assert_eq!(
        returned_text(&h.run("tcp_echo", &str_args(&[&echo, "pong pong"]))),
        "pong pong"
    );
    // A listener in BAML on a port the test picks.
    let port = closed_port();
    let addr = format!("127.0.0.1:{port}");
    let l = h.handle_from("tcp_listen", &str_args(&[&addr]));
    let accept = h.call("tcp_accept_once", &handle_arg(l));
    let mut conn = {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match TcpStream::connect(&addr) {
                Ok(c) => break c,
                Err(e) if Instant::now() < deadline => {
                    let _ = e;
                    thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("connect to the BAML listener: {e}"),
            }
        }
    };
    conn.write_all(b"hi there").unwrap();
    let mut back = String::new();
    conn.read_to_string(&mut back).unwrap();
    assert_eq!(back, "got hi there");
    assert_eq!(
        returned_text(&h.wait(accept, Duration::from_secs(30))),
        "hi there"
    );
    assert_eq!(h.sync("tcp_listener_close", &handle_arg(l)).0, RETURNED);
    assert_eq!(h.release(l), OK);
}

/// WebSocket echo against a local server: a text frame and a binary frame.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_websocket_echo() {
    use real_io::*;
    let h = io_host();
    let url = ws_echo_server();
    assert_eq!(
        returned_text(&h.sync("ws_echo", &str_args(&[&url, "hi"]))),
        "text hi, binary 6869"
    );
    assert_eq!(
        returned_text(&h.run("ws_echo", &str_args(&[&url, "async"]))),
        "text async, binary 6173796e63"
    );
}

/// Handles that stay on the BAML side across calls: a file, a TCP
/// connection and an HTTP response opened in one call, used in a second,
/// closed in a third; and a file released without closing. The handle
/// count comes back to where it was.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_handles_kept_across_calls() {
    use real_io::*;
    let h = io_host();
    let start = h.stats()["handles"].as_u64().unwrap();
    // A file.
    let path = temp_path("kept.txt");
    std::fs::write(&path, "kept content").unwrap();
    let f = h.handle_from("open_file", &str_args(&[&path]));
    assert_eq!(
        returned_text(&h.sync("file_text", &handle_arg(f))),
        "kept content"
    );
    // The same file crossing again while the host holds it: the same id,
    // one more count to give back.
    assert_eq!(h.handle_from("file_same", &handle_arg(f)), f);
    assert_eq!(h.release(f), OK);
    assert_eq!(h.run("file_close", &handle_arg(f)).0, RETURNED);
    assert_eq!(h.release(f), OK);
    // Released without closing.
    let f2 = h.handle_from("open_file", &str_args(&[&path]));
    assert_eq!(h.release(f2), OK);
    // A TCP connection.
    let echo = tcp_echo_server();
    let s = h.handle_from("tcp_connect", &str_args(&[&echo]));
    let mut w = W::new().arg().u64(s);
    w = w.arg().str("over two calls");
    assert_eq!(h.sync("tcp_send", &w.bytes()), (RETURNED, i64b(14)));
    let mut w = W::new().arg().u64(s);
    w = w.arg().i64(64);
    assert_eq!(
        returned_text(&h.run("tcp_recv", &w.bytes())),
        "over two calls"
    );
    assert_eq!(h.sync("tcp_close", &handle_arg(s)).0, RETURNED);
    assert_eq!(h.release(s), OK);
    // An HTTP response: a plain class, so it crosses by its fields
    // (status, headers, url) and comes back the same way; its body, a
    // `rust class`, stays on the BAML side as a handle (the last field)
    // and is read by BAML code in later calls.
    let http = http_server().addr;
    let (st, resp) = h.sync(
        "http_response",
        &str_args(&[&format!("http://{http}/hello")]),
    );
    assert_eq!(st, RETURNED, "{}", String::from_utf8_lossy(&resp));
    assert_eq!(resp[..8], i64b(200)[..]);
    let body = u64::from_le_bytes(resp[resp.len() - 8..].try_into().unwrap());
    let mut resp_arg = W::new().arg().bytes();
    resp_arg.extend(&resp);
    assert_eq!(h.sync("response_status", &resp_arg), (RETURNED, i64b(200)));
    assert_eq!(returned_text(&h.run("response_text", &resp_arg)), "hello");
    assert_eq!(h.release(body), OK);
    assert_eq!(h.stats()["handles"].as_u64().unwrap(), start);
    let _ = std::fs::remove_file(&path);
}

/// A call blocked in a read ends `Cancelled` when cancelled and `TimedOut` at
/// its deadline (async and sync), and leaves nothing behind: no call in
/// flight, no deadline armed, no handle.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_cancel_and_deadline_while_blocked_in_a_read() {
    use real_io::*;
    let h = io_host();
    let start = h.stats()["handles"].as_u64().unwrap();
    let silent = tcp_silent_server();
    let c = h.call("tcp_read_blocking", &str_args(&[&silent]));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    let t0 = Instant::now();
    let c = h.call_t("tcp_read_blocking", &str_args(&[&silent]), 300);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert!(t0.elapsed() < Duration::from_secs(10));
    let r = h.sync_raw(0, h.id("tcp_read_blocking"), &str_args(&[&silent]), 300);
    assert_eq!(r.0, TIMED_OUT, "{}", text(&r));
    let s = h.stats();
    assert_eq!(s["calls_in_flight"], 0, "{s}");
    assert_eq!(s["deadlines"], 0, "{s}");
    assert_eq!(s["handles"].as_u64().unwrap(), start, "{s}");
}

/// 200 calls at once, each doing a local HTTP request: 100 async calls and
/// 100 sync calls from 10 threads.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn io_two_hundred_concurrent_http_calls() {
    use real_io::*;
    // A runtime bug, not the library's: under BAML_GC_STRESS a collection
    // during many concurrent HTTP fetches panics with "GC scan encountered
    // Tombstone". Repro: ~/.cache/baml-perfq/specs/native-gc/reports/io-gc-repro/
    // (run.sh). Remove this early return when the runtime is fixed.
    if std::env::var_os("BAML_GC_STRESS").is_some() {
        eprintln!(
            "skipped under BAML_GC_STRESS: runtime bug \"GC scan encountered Tombstone\" \
             during concurrent HTTP fetches; repro in reports/io-gc-repro/"
        );
        return;
    }
    let h = io_host();
    let srv = http_server();
    let url = format!("http://{}/hello", srv.addr);
    let args = str_args(&[&url]);
    let asyncs: Vec<u64> = (0..100).map(|_| h.call("http_get", &args)).collect();
    let syncs: Vec<_> = (0..10)
        .map(|_| {
            let h = Arc::clone(&h);
            let args = args.clone();
            thread::spawn(move || {
                (0..10)
                    .filter_map(|_| {
                        let r = h.sync("http_get", &args);
                        (r.0 != RETURNED)
                            .then(|| format!("sync: {}", String::from_utf8_lossy(&r.1)))
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut failures = Vec::new();
    for c in asyncs {
        let r = h.wait(c, Duration::from_secs(120));
        if r.0 != RETURNED {
            failures.push(format!("async: {}", String::from_utf8_lossy(&r.1)));
        }
    }
    for t in syncs {
        failures.extend(t.join().unwrap());
    }
    // The server's own count, against the 200 requests sent: every
    // connection accepted, every request answered, nothing more (a client
    // that retried would show up here). A request that fails although the
    // server accepted and answered it (or saw it arrive empty) lost its
    // socket on the client side: the runtime closes a recycled `PollDesc`
    // slot when an explicitly closed socket is dropped later
    // (reports/io-flake/, fix pending in `bex2_async_io`).
    let n = |c: &std::sync::atomic::AtomicUsize| c.load(Ordering::SeqCst);
    assert!(
        failures.is_empty(),
        "{} of 200 failed: {:?}; server: {}",
        failures.len(),
        failures,
        srv.stats.summary()
    );
    // The server counts an answer after sending it, so a call can return
    // before its answer is counted. Give the last ones time to be counted.
    let deadline = Instant::now() + Duration::from_secs(10);
    while n(&srv.stats.answered) < 200 && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    assert!(
        n(&srv.stats.accepted) == 200
            && n(&srv.stats.hello) == 200
            && n(&srv.stats.answered) == 200,
        "server: {}",
        srv.stats.summary()
    );
    let s = h.stats();
    assert_eq!(s["calls_in_flight"], 0, "{s}");
}

// ============================================================================
// Methods of interface implementations
// ============================================================================

/// `library_ifaces.baml`, with `baml.net.TcpStream`'s methods exported too.
fn ifaces_host() -> Arc<Host> {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    Arc::clone(HOST.get_or_init(|| {
        let (path, res) = pack_with_env(
            "lib_ifaces",
            &fixture("library_ifaces.baml"),
            &[],
            &[(
                "BAML_BOUNDARY_EXPORT_PACKAGES",
                "baml.spawn.CancelToken,baml.net.TcpStream",
            )],
        );
        assert!(
            res.status.success(),
            "pack lib_ifaces failed:\n{}",
            String::from_utf8_lossy(&res.stderr)
        );
        Host::load(&path, true)
    }))
}

/// Each implementation is its own export, named `<Class as Interface>.method`
/// next to the class's own methods, with its parts as fields; a default
/// method is exported once per class that does not write its own.
#[test]
fn interface_methods_are_exported_with_their_parts() {
    let h = ifaces_host();
    let f = |n: &str| h.func_json(h.id(n)).clone();
    let dog = h.type_id("Dog");
    let animal = h.type_id("Animal");
    let own = f("Dog.speak");
    assert!(own.get("interface").is_none(), "{own}");
    let speak = f("<Dog as Animal>.speak");
    assert_eq!(speak["class"], dog);
    assert_eq!(speak["method_of"], dog);
    assert_eq!(speak["method"], "speak");
    assert_eq!(
        speak["interface"],
        json!({"kind": "interface", "id": animal, "name": "Animal", "args": []})
    );
    assert!(speak.get("default").is_none(), "{speak}");
    let greet = f("<Dog as Animal>.greet");
    assert_eq!(greet["default"], true);
    assert_eq!(greet["type_params"], 0);
    assert_eq!(greet["params"][0]["type"]["id"], dog);
    // Cyborg writes its own `greet`: no default for it.
    assert!(f("<Cyborg as Animal>.greet").get("default").is_none());
    assert_eq!(f("<Cyborg as Robot>.speak")["interface"]["name"], "Robot");
    // One generic interface, two implementations on one class.
    assert_eq!(
        f("<Num as Into<string>>.into")["interface"]["args"],
        json!([{"kind": "string"}])
    );
    assert_eq!(
        f("<Num as Into<int>>.into")["returns"],
        json!({"kind": "int"})
    );
    // A generic implementor takes the class's type parameters.
    let into = f("<Crate<T> as Into<T>>.into");
    assert_eq!(into["type_params"], 1);
    assert_eq!(
        into["interface"]["args"],
        json!([{"kind": "erased", "type_param": 0}])
    );
    let cgreet = f("<Crate<T> as Animal>.greet");
    assert_eq!(
        (cgreet["type_params"].clone(), cgreet["default"].clone()),
        (json!(1), json!(true))
    );
    // A standard-library class.
    assert_eq!(
        f("<baml.net.TcpStream as baml.io.Write>.write")["default"],
        true
    );
    assert!(
        h.ids
            .contains_key("<baml.net.TcpStream as baml.io.Read>.read")
    );
    // Left out, with the pattern named: an implementor that is not a class,
    // and a narrower pattern.
    let left: Vec<(String, String)> = h.describe["not_exported"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["reason"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    for name in ["<int as Robot>.speak", "<Crate<int> as Robot>.speak"] {
        let (_, why) = left
            .iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("{name} not listed as left out: {left:?}"));
        assert!(
            why.contains("only a class with its own type parameters"),
            "{why}"
        );
    }
    assert!(!h.ids.contains_key("<int as Robot>.speak"));
}

/// The own method, each interface's implementation and the defaults all
/// run, from the host, on a class passed by its fields.
#[test]
fn interface_methods_are_called() {
    let h = ifaces_host();
    let text = |name: &str, args: Vec<u8>| returned_text_of(&h.sync(name, &args));
    let dog = || W::new().arg().str("rex");
    assert_eq!(text("Dog.speak", dog().bytes()), "own rex");
    assert_eq!(text("<Dog as Animal>.speak", dog().bytes()), "woof rex");
    assert_eq!(
        text("<Dog as Animal>.greet", dog().arg().str("ann").bytes()),
        "hello ann, woof rex"
    );
    let cy = || W::new().arg().i64(7);
    assert_eq!(text("<Cyborg as Animal>.speak", cy().bytes()), "animal 7");
    assert_eq!(text("<Cyborg as Robot>.speak", cy().bytes()), "beep 7");
    assert_eq!(
        text("<Cyborg as Animal>.greet", cy().arg().str("ann").bytes()),
        "cyborg greets ann"
    );
    assert_eq!(text("<Num as Into<string>>.into", int_arg(4)), "n=4");
    assert_eq!(
        h.sync("<Num as Into<int>>.into", &int_arg(4)),
        (RETURNED, i64b(40))
    );
    // A generic implementor, instantiated like any method of a generic
    // class; its default method too (`Self` = `Crate<string>`).
    let (into, entry) = h.instantiate("<Crate<T> as Into<T>>.into", r#"[{"kind":"int"}]"#);
    assert_eq!(entry["returns"], json!({"kind": "int"}));
    assert_eq!(entry["interface"]["args"], json!([{"kind": "int"}]));
    assert_eq!(h.sync_id(into, &int_arg(5)), (RETURNED, i64b(5)));
    let (greet, entry) = h.instantiate("<Crate<T> as Animal>.greet", r#"[{"kind":"string"}]"#);
    assert_eq!(entry["default"], true);
    assert_eq!(
        returned_text_of(&h.sync_id(greet, &W::new().arg().str("x").arg().str("bo").bytes())),
        "hello bo, crate"
    );
}

/// `TcpStream.read` (its `baml.io.Read` block) and `write` (the default of
/// `baml.io.Write`) called directly on a live connection.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn tcp_stream_read_and_write_from_the_host() {
    let h = ifaces_host();
    let echo = real_io::tcp_echo_server();
    let s = h.handle_from("tcp_open", &real_io::str_args(&[&echo]));
    // `write(data: string | uint8array)`: member 0 (string) in canonical order.
    let w = W::new().arg().u64(s).arg().u8(16).u32(0).str("ping");
    assert_eq!(
        h.sync("<baml.net.TcpStream as baml.io.Write>.write", &w.bytes()),
        (RETURNED, i64b(4))
    );
    let r = h.sync(
        "<baml.net.TcpStream as baml.io.Read>.read",
        &W::new().arg().u64(s).arg().i64(64).bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", String::from_utf8_lossy(&r.1));
    assert!(r.1.ends_with(b"ping"), "{:?}", r.1);
    assert_eq!(h.release(s), OK);
}

fn returned_text_of(r: &(u32, Vec<u8>)) -> String {
    assert_eq!(
        r.0,
        RETURNED,
        "status {}: {}",
        r.0,
        String::from_utf8_lossy(&r.1)
    );
    let n = u32::from_le_bytes(r.1[..4].try_into().unwrap()) as usize;
    String::from_utf8(r.1[4..4 + n].to_vec()).unwrap()
}

// ============================================================================
// Function values and futures inside values
// ============================================================================

/// `library_nested.baml`, with `baml.csv.Reader`'s methods exported too.
fn nested_host() -> Arc<Host> {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    Arc::clone(HOST.get_or_init(|| {
        let (path, res) = pack_with_env(
            "lib_nested",
            &fixture("library_nested.baml"),
            &[],
            &[(
                "BAML_BOUNDARY_EXPORT_PACKAGES",
                "baml.spawn.CancelToken,baml.csv.Reader",
            )],
        );
        assert!(
            res.status.success(),
            "pack lib_nested failed:\n{}",
            String::from_utf8_lossy(&res.stderr)
        );
        Host::load(&path, true)
    }))
}

/// Reads little-endian words off a result.
struct Rd<'a>(&'a [u8]);

impl Rd<'_> {
    fn u8(&mut self) -> u8 {
        let v = self.0[0];
        self.0 = &self.0[1..];
        v
    }
    fn u32(&mut self) -> u32 {
        let v = u32::from_le_bytes(self.0[..4].try_into().unwrap());
        self.0 = &self.0[4..];
        v
    }
    fn u64(&mut self) -> u64 {
        let v = u64::from_le_bytes(self.0[..8].try_into().unwrap());
        self.0 = &self.0[8..];
        v
    }
    fn i64(&mut self) -> i64 {
        self.u64() as i64
    }
    fn str(&mut self) -> String {
        let n = self.u32() as usize;
        let s = String::from_utf8(self.0[..n].to_vec()).unwrap();
        self.0 = &self.0[n..];
        s
    }
    fn done(&self) {
        assert!(self.0.is_empty(), "{} bytes left", self.0.len());
    }
}

fn returned(r: &(u32, Vec<u8>)) -> Rd<'_> {
    assert_eq!(r.0, RETURNED, "status {}: {}", r.0, text(r));
    Rd(&r.1)
}

fn handles_now(h: &Host) -> u64 {
    h.stats()["handles"].as_u64().unwrap()
}

/// A function value in a class field, a list element, an optional field
/// and a tuple slot is issued with that position's declared type: the host
/// calls it (target kind 1) and sends it back inside the value, where it is
/// checked as a whole parameter is. A host function crosses inside a value
/// as it does as a whole parameter. Under `unknown` a function value
/// carries no type: release-only, and refused when sent back.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn function_values_inside_values() {
    let h = nested_host();
    let start = handles_now(&h);
    // `describe` gives the nested function type's parts, and `exact`.
    let scaler_ty = &h.describe["types"][h.type_id("Scaler") as usize];
    assert_eq!(
        scaler_ty["fields"][1]["type"],
        json!({"kind": "function", "signature": {"params": [{"kind": "int"}],
               "returns": {"kind": "int"}, "throws": {"kind": "never"}, "exact": true}})
    );

    // A class field: called from the host, and the instance sent back.
    let r = h.sync("make_scaler", &int_arg(3));
    let mut rd = returned(&r);
    assert_eq!(rd.i64(), 3);
    let scale = rd.u64();
    rd.done();
    assert_eq!(
        h.call_value_sync(scale, &dyn_ints(&[5]), 0),
        (RETURNED, dyn_int(15))
    );
    let scaler = |factor: i64, f: u64| W::new().arg().i64(factor).u8(0).u64(f);
    assert_eq!(
        h.sync("apply_scaler", &scaler(3, scale).arg().i64(4).bytes()),
        (RETURNED, i64b(12))
    );
    assert_eq!(
        h.run("apply_scaler", &scaler(3, scale).arg().i64(5).bytes()),
        (RETURNED, i64b(15))
    );

    // List elements: each callable, and the list sent back.
    let r = h.sync("make_fns", &int_arg(2));
    let mut rd = returned(&r);
    assert_eq!(rd.u32(), 2);
    let (plus, times) = (rd.u64(), rd.u64());
    rd.done();
    assert_eq!(
        h.call_value_sync(plus, &dyn_ints(&[5]), 0),
        (RETURNED, dyn_int(7))
    );
    assert_eq!(
        h.call_value_sync(times, &dyn_ints(&[5]), 0),
        (RETURNED, dyn_int(10))
    );
    let fns = W::new()
        .arg()
        .u32(2)
        .u8(0)
        .u64(plus)
        .u8(0)
        .u64(times)
        .arg()
        .i64(5);
    assert_eq!(h.sync("apply_all", &fns.bytes()), (RETURNED, i64b(17)));

    // An optional field, present and absent.
    let r = h.sync("make_maybe", &W::new().arg().u8(1).bytes());
    let mut rd = returned(&r);
    assert_eq!(rd.str(), "with");
    assert_eq!(rd.u8(), 1);
    let inc = rd.u64();
    rd.done();
    assert_eq!(
        h.call_value_sync(inc, &dyn_ints(&[1]), 0),
        (RETURNED, dyn_int(2))
    );
    let maybe = |f: Option<u64>| {
        let w = W::new().arg().str("m");
        match f {
            Some(f) => w.u8(1).u8(0).u64(f),
            None => w.u8(0),
        }
    };
    assert_eq!(
        h.sync("run_maybe", &maybe(Some(inc)).arg().i64(5).bytes()),
        (RETURNED, i64b(6))
    );
    let r = h.sync("make_maybe", &W::new().arg().u8(0).bytes());
    let mut rd = returned(&r);
    assert_eq!(rd.str(), "without");
    assert_eq!(rd.u8(), 0);
    rd.done();
    assert_eq!(
        h.sync("run_maybe", &maybe(None).arg().i64(5).bytes()),
        (RETURNED, i64b(-1))
    );

    // Host functions inside values: a `Scaler` the host builds with its own
    // function, in a list next to a library function value, and in an
    // optional field.
    h.add_host_fn(960, |args| Some((0, dyn_int(host_int_arg(args) + 1000))));
    h.add_host_fn(961, |args| Some((0, dyn_int(host_int_arg(args) * 100))));
    h.add_host_fn(962, |args| Some((0, dyn_int(host_int_arg(args) * 2))));
    assert_eq!(
        h.run(
            "apply_scaler",
            &W::new().arg().i64(7).u8(1).u64(960).arg().i64(5).bytes()
        ),
        (RETURNED, i64b(1005))
    );
    let mixed = W::new()
        .arg()
        .u32(2)
        .u8(1)
        .u64(961)
        .u8(0)
        .u64(plus)
        .arg()
        .i64(1);
    assert_eq!(h.run("apply_all", &mixed.bytes()), (RETURNED, i64b(103)));
    assert_eq!(
        h.run(
            "run_maybe",
            &W::new()
                .arg()
                .str("h")
                .u8(1)
                .u8(1)
                .u64(962)
                .arg()
                .i64(5)
                .bytes()
        ),
        (RETURNED, i64b(10))
    );

    // Checked as a whole parameter is: a handle of another type in the
    // field is refused, and so is one that is not a function.
    let fut = {
        let r = h.sync("start_job", &W::new().arg().i64(1).arg().i64(1).bytes());
        let mut rd = returned(&r);
        rd.i64();
        rd.u64()
    };
    let r = h.sync("apply_scaler", &scaler(3, fut).arg().i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("does not name a function"),
        "{}",
        text(&r)
    );

    // One object, one id: the same closure under `unknown` and under its
    // function type. It gains the signature at the typed crossing.
    let r = h.sync("same_fn_twice", &int_arg(1));
    let mut rd = returned(&r);
    assert_eq!(rd.u8(), 12, "a self-describing handle");
    let first = rd.u64();
    assert_eq!(rd.u8(), 0, "handle kind: function");
    let second = rd.u64();
    rd.done();
    assert_eq!(first, second);
    assert_eq!(
        h.call_value_sync(first, &dyn_ints(&[41]), 0),
        (RETURNED, dyn_int(42))
    );

    // Only under `unknown`: no signature, so release-only.
    let r = h.sync("fn_as_unknown", &int_arg(1));
    let mut rd = returned(&r);
    assert_eq!(rd.u8(), 12);
    let untyped = rd.u64();
    assert_eq!(rd.u8(), 0);
    rd.done();
    let r = h.call_value_sync(untyped, &dyn_ints(&[1]), 0);
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("not known exactly"), "{}", text(&r));
    // Sent back under `unknown`: refused, with the reason.
    for f in [untyped, scale] {
        let r = h.sync("echo_any", &W::new().arg().u8(12).u64(f).u8(0).bytes());
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        assert!(
            text(&r).contains("under `unknown` it carries no type"),
            "{}",
            text(&r)
        );
    }

    // Every count given back: one per reference received (`first` came twice).
    for x in [scale, plus, times, inc, fut, first, second, untyped] {
        assert_eq!(h.release(x), OK);
    }
    function_types_with_functions_inside(&h);
    futures_inside_values(&h);
    csv_reader_with_an_on_skip_callback(&h);
    // One test for all of it: this host's handle count ends where it began,
    // at zero.
    assert_eq!(start, 0);
    assert!(
        h.wait_for(Duration::from_secs(10), |h| handles_now(h) == 0),
        "{}",
        h.stats()
    );
}

/// A future in a class field: issued with its declared type, awaited by
/// BAML when the host passes it back alone or inside the instance.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn futures_inside_values(h: &Host) {
    let job = |id: i64| {
        let r = h.sync("start_job", &W::new().arg().i64(id).arg().i64(20).bytes());
        let mut rd = returned(&r);
        assert_eq!(rd.i64(), id);
        let f = rd.u64();
        rd.done();
        f
    };
    let f4 = job(4);
    assert_eq!(
        h.sync("await_future", &W::new().arg().u64(f4).bytes()),
        (RETURNED, i64b(40))
    );
    let f5 = job(5);
    assert_eq!(
        h.run("await_job", &W::new().arg().i64(5).u64(f5).bytes()),
        (RETURNED, i64b(50))
    );
    // A function value where the future is declared: refused.
    let r = h.sync("make_fns", &int_arg(1));
    let mut rd = returned(&r);
    rd.u32();
    let (a, b) = (rd.u64(), rd.u64());
    let r = h.sync("await_job", &W::new().arg().i64(1).u64(a).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("does not name a future"), "{}", text(&r));
    for x in [f4, f5, a, b] {
        assert_eq!(h.release(x), OK);
    }
}

/// `baml.csv.Reader` made with an `on_skip` host function: the reader
/// crosses by its fields (its state and file are `rust class` handles, its
/// callback a function value with the field's type), and goes back to one
/// of its own methods and to a program function, which calls the callback
/// for the record it skips.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn csv_reader_with_an_on_skip_callback(h: &Host) {
    let skipped = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = Arc::clone(&skipped);
    h.add_host_fn(970, move |args| {
        assert_eq!(&args[..4], &1u32.to_le_bytes(), "one argument");
        seen.fetch_add(1, Ordering::SeqCst);
        Some((0, vec![0])) // null
    });
    let src = "a,b\n1,2\n3\n4,5\n";
    let r = h.run(
        "make_reader_with",
        &host_fn_arg(W::new().arg().str(src), 970).bytes(),
    );
    let mut rd = returned(&r);
    let state = rd.u64();
    assert_eq!(rd.u8(), 0, "no file");
    assert_eq!(rd.u8(), 1, "on_skip present");
    let on_skip = rd.u64();
    let owns = rd.u8();
    rd.done();
    let reader = || {
        W::new()
            .arg()
            .u64(state)
            .u8(0)
            .u8(1)
            .u8(0)
            .u64(on_skip)
            .u8(owns)
    };
    // One of its BAML-written methods: the header row.
    let r = h.sync("baml.csv.Reader.headers", &reader().bytes());
    let mut rd = returned(&r);
    assert_eq!(rd.u8(), 1);
    assert_eq!(rd.u32(), 2);
    assert_eq!((rd.str(), rd.str()), ("a".to_string(), "b".to_string()));
    rd.done();
    // The rest, read by BAML: two records, the short one skipped through
    // the host's callback.
    assert_eq!(
        h.run("count_records", &reader().bytes()),
        (RETURNED, i64b(2))
    );
    assert_eq!(skipped.load(Ordering::SeqCst), 1);
    for x in [state, on_skip] {
        assert_eq!(h.release(x), OK);
    }
}

/// The handle in a host call's argument `i` (tag 12, a function).
fn host_fn_handle_arg(args: &[u8], i: usize) -> u64 {
    let mut rd = Rd(&args[4..]);
    let mut h = 0;
    for _ in 0..=i {
        assert_eq!(rd.u8(), 12, "a self-describing handle");
        h = rd.u64();
        assert_eq!(rd.u8(), 0, "handle kind: function");
    }
    h
}

/// Function types with function types in their own signature: a host
/// callback handed a BAML closure calls it (one and two levels in); a host
/// factory returns a host function that BAML calls, alone and in a list; a
/// host function goes to a BAML function value whose parameter is a
/// function; one closure passed twice is one handle.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn function_types_with_functions_inside(h: &Arc<Host>) {
    // `describe`: these signatures are exact now.
    let hof = h.func_json(h.id("hof")).clone();
    assert_eq!(hof["params"][0]["type"]["exact"], true, "{hof}");
    let (plus, times) = {
        let r = h.sync("make_fns", &int_arg(2));
        let mut rd = returned(&r);
        assert_eq!(rd.u32(), 2);
        (rd.u64(), rd.u64())
    };
    // `hof`: the host is handed the closure `x + 1`, calls it, gives it back.
    let hh = Arc::clone(h);
    h.add_host_fn(980, move |args| {
        let f = host_fn_handle_arg(args, 0);
        let r = hh.call_value_sync(f, &dyn_ints(&[41]), 0);
        assert_eq!(hh.release(f), OK);
        Some((0, r.1))
    });
    assert_eq!(
        h.run("hof", &host_fn_arg(W::new(), 980).bytes()),
        (RETURNED, i64b(42))
    );
    // Two levels: `g` takes a function; the host passes it `plus` (x + 2).
    let hh = Arc::clone(h);
    h.add_host_fn(985, move |args| {
        let g = host_fn_handle_arg(args, 0);
        let r = hh.call_value_sync(g, &W::new().u32(1).u8(12).u64(plus).u8(0).bytes(), 0);
        assert_eq!(hh.release(g), OK);
        Some((0, r.1))
    });
    assert_eq!(
        h.run("hof2", &host_fn_arg(W::new(), 985).bytes()),
        (RETURNED, i64b(13))
    );
    // One closure twice in one host call: one id, counted twice.
    let hh = Arc::clone(h);
    h.add_host_fn(986, move |args| {
        let (a, b) = (host_fn_handle_arg(args, 0), host_fn_handle_arg(args, 1));
        assert_eq!(a, b, "one object, one id");
        let r = hh.call_value_sync(a, &dyn_ints(&[1]), 0);
        assert_eq!(hh.release(a), OK);
        assert_eq!(hh.release(b), OK);
        Some((0, r.1))
    });
    assert_eq!(
        h.run("hof_twice", &host_fn_arg(W::new(), 986).bytes()),
        (RETURNED, i64b(2))
    );
    // A host factory returns a host function (tag 15), alone and in a list.
    h.add_host_fn(981, |_| Some((0, W::new().u8(15).u64(982).bytes())));
    h.add_host_fn(982, |args| {
        Some((
            0,
            W::new()
                .u8(4)
                .str(&format!("n={}", host_int_arg(args)))
                .bytes(),
        ))
    });
    assert_eq!(
        h.run(
            "call_returned_callback",
            &host_fn_arg(W::new(), 981).arg().i64(5).bytes()
        ),
        (RETURNED, strb("n=5"))
    );
    h.add_host_fn(983, |_| {
        Some((0, W::new().u8(7).u32(1).u8(15).u64(984).bytes()))
    });
    h.add_host_fn(984, |args| {
        Some((
            0,
            W::new()
                .u8(4)
                .str(&format!("first {}", host_int_arg(args)))
                .bytes(),
        ))
    });
    assert_eq!(
        h.run(
            "call_returned_callback_in_list",
            &host_fn_arg(W::new(), 983).arg().i64(5).bytes()
        ),
        (RETURNED, strb("first 5"))
    );
    // A host function as an argument of a call through a function value
    // whose parameter is a function: `f(x) * 2` with `f = x * 3`.
    h.add_host_fn(987, |args| Some((0, dyn_int(host_int_arg(args) * 3))));
    let applier = h.handle_from("make_applier", &[]);
    let c = h.call_value(
        applier,
        &W::new().u32(2).u8(15).u64(987).u8(2).i64(5).bytes(),
        0,
    );
    assert_eq!(h.wait(c, Duration::from_secs(60)), (RETURNED, dyn_int(30)));
    // A function value where no function type is declared (`unknown`) is
    // still refused.
    let r = h.sync(
        "echo_any",
        &W::new().arg().u8(12).u64(applier).u8(0).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    for x in [plus, times, applier] {
        assert_eq!(h.release(x), OK);
    }
}

/// A `type` description as JSON, from `len` + UTF-8 at the reader.
fn read_type(rd: &mut Rd<'_>) -> Json {
    serde_json::from_str(&rd.str()).expect("a type description is JSON")
}

/// `type` values cross by description: the JSON form `describe` writes
/// types in and `baml_lib_instantiate` reads, a recursive alias by name.
/// Typed (`len` + JSON) and self-describing (tag 18), in containers,
/// optionals, unions, class fields, and as a host function's argument and
/// result.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn type_values_by_description() {
    let h = nested_host();
    let ty = |name: &str| {
        let r = h.sync(name, &[]);
        let mut rd = returned(&r);
        let j = read_type(&mut rd);
        rd.done();
        j
    };
    let class = |name: &str| json!({"kind": "class", "id": h.type_id(name), "name": name});
    // Out: each kind's description.
    assert_eq!(ty("reflected_int"), json!({"kind": "int"}));
    assert_eq!(
        ty("reflected_container"),
        json!({"kind": "map", "key": {"kind": "string"}, "value": {"kind": "list", "of": {"kind": "int"}}})
    );
    let u = ty("reflected_union");
    assert_eq!(u["kind"], "union", "{u}");
    let mut kinds: Vec<String> = u["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["kind"].to_string())
        .collect();
    kinds.sort();
    assert_eq!(kinds, vec!["\"int\"", "\"string\""]);
    assert_eq!(ty("get_reflected_class"), class("ReflectedClass"));
    assert_eq!(
        ty("get_reflected_enum"),
        json!({"kind": "enum", "id": h.type_id("ReflectedEnum"), "name": "ReflectedEnum"})
    );
    // A non-recursive alias is expanded by the compiler already.
    assert_eq!(
        ty("get_reflected_alias"),
        json!({"kind": "list", "of": {"kind": "string"}})
    );
    let mut g = class("GenericBox");
    g["args"] = json!([{"kind": "int"}]);
    assert_eq!(ty("reflected_generic_class"), g);
    // A recursive alias stays the alias, by name.
    let rec = ty("reflected_rec_alias");
    assert_eq!(rec["kind"], "alias", "{rec}");
    assert!(
        rec["qualified_name"].as_str().unwrap().ends_with("RecTree"),
        "{rec}"
    );
    let list = |name: &str| {
        let r = h.sync(name, &[]);
        let mut rd = returned(&r);
        let n = rd.u32();
        let v: Vec<Json> = (0..n).map(|_| read_type(&mut rd)).collect();
        rd.done();
        v
    };
    let kinds: Vec<Json> = list("reflected_primitives")
        .iter()
        .map(|t| t["kind"].clone())
        .collect();
    assert_eq!(
        kinds,
        vec![
            json!("string"),
            json!("int"),
            json!("bigint"),
            json!("float"),
            json!("bool"),
            json!("null"),
            json!("bytes"),
            json!("type")
        ]
    );
    assert_eq!(
        list("reflected_literals"),
        vec![
            json!({"kind": "literal", "value": "literal"}),
            json!({"kind": "literal", "value": 42}),
            json!({"kind": "literal", "value": "42", "bigint": true}),
            json!({"kind": "literal", "value": true})
        ]
    );
    // In: every description above comes back as the same type, and the
    // value built from it is `==` to the original (structural).
    let typed = |j: &Json| W::new().arg().str(&j.to_string());
    for j in [
        ty("reflected_int"),
        ty("reflected_container"),
        u,
        class("ReflectedClass"),
        ty("get_reflected_enum"),
        g.clone(),
        rec,
        json!({"kind": "type"}),
        json!({"kind": "literal", "value": "42", "bigint": true}),
        json!({"kind": "function", "params": [{"kind": "int"}], "returns": {"kind": "string"}, "throws": {"kind": "never"}}),
    ] {
        let r = h.sync("round_trip_type", &typed(&j).bytes());
        let mut rd = returned(&r);
        let back = read_type(&mut rd);
        rd.done();
        if j["kind"] == "function" {
            assert_eq!(
                back["signature"]["returns"],
                json!({"kind": "string"}),
                "{back}"
            );
        } else {
            assert_eq!(back, j);
        }
    }
    let r = h.sync(
        "types_equal",
        &typed(&ty("reflected_container"))
            .arg()
            .str(&ty("reflected_container").to_string())
            .bytes(),
    );
    assert_eq!(r, (RETURNED, vec![1]));
    let r = h.sync(
        "types_equal",
        &typed(&json!({"kind": "int"}))
            .arg()
            .str(&json!({"kind": "string"}).to_string())
            .bytes(),
    );
    assert_eq!(r, (RETURNED, vec![0]));
    let r = h.sync("type_name", &typed(&class("ReflectedClass")).bytes());
    assert!(
        String::from_utf8_lossy(&r.1).contains("ReflectedClass"),
        "{}",
        text(&r)
    );
    // Containers, optionals, a union, a class field.
    let int = json!({"kind": "int"});
    let s = int.to_string();
    let r = h.sync(
        "round_trip_type_list",
        &W::new().arg().u32(2).str(&s).str(&s).bytes(),
    );
    assert_eq!(r, (RETURNED, W::new().u32(2).str(&s).str(&s).bytes()));
    let r = h.sync(
        "round_trip_type_map",
        &W::new().arg().u32(1).str("k").str(&s).bytes(),
    );
    assert_eq!(r, (RETURNED, W::new().u32(1).str("k").str(&s).bytes()));
    let r = h.sync(
        "round_trip_optional_type",
        &W::new().arg().u8(1).str(&s).bytes(),
    );
    assert_eq!(r, (RETURNED, W::new().u8(1).str(&s).bytes()));
    let r = h.sync("round_trip_optional_type", &W::new().arg().u8(0).bytes());
    assert_eq!(r, (RETURNED, vec![0]));
    let members =
        h.func_json(h.id("round_trip_type_or_string"))["params"][0]["type"]["members"].clone();
    let ti = members
        .as_array()
        .unwrap()
        .iter()
        .position(|m| m["kind"] == "type")
        .unwrap() as u32;
    let r = h.sync(
        "round_trip_type_or_string",
        &W::new().arg().u8(16).u32(ti).str(&s).bytes(),
    );
    assert_eq!(r, (RETURNED, W::new().u32(ti).str(&s).bytes()));
    // Self-describing in a union argument: tag 18.
    let r = h.sync(
        "round_trip_type_or_string",
        &W::new().arg().u8(18).str(&s).bytes(),
    );
    assert_eq!(r, (RETURNED, W::new().u32(ti).str(&s).bytes()));
    let tbox = W::new()
        .arg()
        .str(&s)
        .u8(1)
        .str(&s)
        .u32(1)
        .str(&s)
        .u32(1)
        .str("m")
        .str(&s);
    let r = h.sync("round_trip_type_box", &tbox.bytes());
    assert_eq!(
        r,
        (
            RETURNED,
            W::new()
                .str(&s)
                .u8(1)
                .str(&s)
                .u32(1)
                .str(&s)
                .u32(1)
                .str("m")
                .str(&s)
                .bytes()
        )
    );
    // Under `unknown`: a type carries its description, so it crosses (tag 18).
    let r = h.sync("echo_any", &W::new().arg().u8(18).str(&s).bytes());
    assert_eq!(r, (RETURNED, W::new().u8(18).str(&s).bytes()));
    // A host function's argument and result: tag 18 both ways.
    h.add_host_fn(990, |args| {
        assert_eq!(&args[..5], &[1, 0, 0, 0, 18], "{args:?}");
        let mut rd = Rd(&args[5..]);
        let t = read_type(&mut rd);
        Some((
            0,
            W::new()
                .u8(18)
                .str(&json!({"kind": "list", "of": t}).to_string())
                .bytes(),
        ))
    });
    let r = h.run(
        "call_type_callback",
        &host_fn_arg(W::new(), 990).arg().str(&s).bytes(),
    );
    let mut rd = returned(&r);
    assert_eq!(
        read_type(&mut rd),
        json!({"kind": "list", "of": {"kind": "int"}})
    );
    // Refused, with the reason: not JSON, an unknown type.
    let r = h.sync("round_trip_type", &W::new().arg().str("int").bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("not JSON"), "{}", text(&r));
    let r = h.sync(
        "round_trip_type",
        &typed(&json!({"kind": "class", "qualified_name": "Nope"})).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("Nope"), "{}", text(&r));
}
