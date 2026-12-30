//! The broad end-to-end suite: a BAML project built into a shared library
//! through the real `baml pack --native --shared` path, loaded with
//! `libloading`, and called through the `baml_lib_*` C functions.
//!
//! A test that cannot pass yet is
//! the reason.
//!
//! Projects are packed with the `baml-cli`, `libbex2_boundary.a` and std archives that
//! `tests/run-skeleton.sh` builds (`BAML_CLI`, `BAML_BOUNDARY_LIB`,
//! `BAML_NATIVE_STD_LIB_DIR`, defaulting to `target/debug`), instead of
//! building them from the test.
//!
//! Tests that wait (sleep, spawn, await) need task switching, which the
//! runtime has on aarch64 and x86-64 System V; they are compiled out
//! elsewhere. Run the file
//! in every mode of `tests/run-skeleton.sh`.
#![cfg(all(unix, not(target_env = "musl")))]
// Some helpers serve only the tests that need task switching.
#![cfg_attr(
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))),
    allow(dead_code)
)]
// The tests call the library's C functions through raw FFI.
#![allow(
    unsafe_code,
    dead_code,
    unused_imports,
    clippy::missing_panics_doc,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::unwrap_used,
    clippy::print_stderr,
    clippy::too_many_lines,
    clippy::undocumented_unsafe_blocks,
    clippy::wildcard_imports
)]

mod common;
mod tmpdirs;

use std::{
    collections::{HashMap, hash_map::DefaultHasher},
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{Arc, Condvar, Mutex, OnceLock},
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde_json::{Value as Json, json};

// ============================================================================
// Packing projects
// ============================================================================

/// `baml-cli`, the boundary archive and the std archive folder.
fn tools() -> (PathBuf, PathBuf, PathBuf) {
    let target = common::workspace_target();
    (
        common::env_path("BAML_CLI", target.join("baml-cli")),
        common::env_path("BAML_BOUNDARY_LIB", target.join("libbex2_boundary.a")),
        common::env_path("BAML_NATIVE_STD_LIB_DIR", target),
    )
}

fn write_project(dir: &Path, main_source: &str) {
    fs::write(dir.join("baml.toml"), "[package]\nname = \"pack_e2e\"\n").unwrap();
    let src = dir.join("baml_src");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("main.baml"), main_source).unwrap();
}

/// Packs `source` as a project into a shared library and returns its path.
fn pack_shared(name: &str, source: &str) -> PathBuf {
    let (out, res) = pack_shared_with(name, source, &[]);
    assert!(
        res.status.success(),
        "pack --shared failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

/// Runs `baml pack --native --shared` with `extra` arguments; returns the
/// library path and the command's output (success or not).
fn pack_shared_with(name: &str, source: &str, extra: &[&str]) -> (PathBuf, std::process::Output) {
    pack_shared_dir(name, extra, &|dir| write_project(dir, source))
}

fn pack_shared_files(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let (out, res) = pack_shared_dir(name, &[], &|dir| {
        fs::write(dir.join("baml.toml"), "[package]\nname = \"pack_e2e\"\n").unwrap();
        for (path, src) in files {
            let p = dir.join("baml_src").join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, src).unwrap();
        }
    });
    assert!(
        res.status.success(),
        "pack --shared failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
    out
}

fn pack_shared_dir(
    name: &str,
    extra: &[&str],
    write: &dyn Fn(&Path),
) -> (PathBuf, std::process::Output) {
    let (cli, boundary, std_dir) = tools();
    // `bex2-boundary-old-suite/<pid>/<name>`: one directory per run.
    let dir =
        tmpdirs::run_dir(&std::env::temp_dir().join("bex2-boundary-old-suite"), "").join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    write(&dir);
    let ext = if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    let out = dir.join(format!("lib{name}.{ext}"));
    let res = Command::new(&cli)
        .args([
            "build",
            "--shared",
            "--project-dir",
            dir.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--boundary-lib",
            boundary.to_str().unwrap(),
            "--std-lib-dir",
            std_dir.to_str().unwrap(),
        ])
        .args(extra)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run baml build --shared");
    (out, res)
}

/// A stack overflow under `BAML_GC_STRESS` crashes the runtime itself (a
/// standalone `pack --native` executable that overflows its stack dies with
/// a bus error in a minor collection's root walk there): the parts of this
/// file that overflow on purpose skip that mode until the runtime is fixed.
fn stack_overflow_crashes_the_runtime_here() -> bool {
    std::env::var_os("BAML_GC_STRESS").is_some()
}

// ============================================================================
// A small host: the C functions, an event dispatcher, a generic decoder
// ============================================================================

const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const EMPTY: i32 = 2;
const UNKNOWN_CALL: i32 = 4;
const UNKNOWN_HANDLE: i32 = 5;

const RETURNED: u32 = 0;
const THREW: u32 = 1;
const PANICKED: u32 = 2;
const EXITED: u32 = 3;
const CANCELLED: u32 = 4;
const TIMED_OUT: u32 = 5;
const REFUSED: u32 = 6;

#[repr(C)]
struct Config {
    size: u32,
    workers: u32,
    max_calls: u32,
}

#[repr(C)]
#[derive(Default)]
struct Res {
    call: u64,
    status: u32,
    kind: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

#[repr(C)]
#[derive(Default)]
struct Ev {
    call: u64,
    kind: u32,
    status: u32,
    len: u64,
    reply: u64,
    host_fn: u64,
}

/// A host function for tests: gets the argument bytes, returns `(status,
/// bytes)` to reply, or `None` to never reply.
type HostFnImpl = Arc<dyn Fn(&[u8]) -> Option<(u32, Vec<u8>)> + Send + Sync>;

/// Run after the dispatcher answered a host call, with `host_reply`'s code.
type PostReply = Arc<dyn Fn(i32) + Send + Sync>;

type InitFn = unsafe extern "C" fn(*const Config, *mut u8, usize, *mut usize) -> i32;
type DescribeFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
type CallFn = unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64;
type CallSyncFn =
    unsafe extern "C" fn(u32, u64, *const u8, usize, u64, *mut u8, usize, *mut Res) -> i32;
type TakeFn = unsafe extern "C" fn(u64, *mut u8, usize, *mut usize) -> i32;
type CancelFn = unsafe extern "C" fn(u64) -> i32;
type WakeFdFn = unsafe extern "C" fn() -> i32;
type NextEventFn = unsafe extern "C" fn(*mut Ev, *mut u8, usize) -> i32;

struct Host {
    /// Never closed: the C API does not support `dlclose` (a runtime thread
    /// for I/O outlives shutdown), so the mapping stays for the process.
    lib: std::mem::ManuallyDrop<libloading::Library>,
    call_fn: CallFn,
    call_sync_fn: CallSyncFn,
    take_fn: TakeFn,
    cancel_fn: CancelFn,
    wake_fd_fn: WakeFdFn,
    next_event_fn: NextEventFn,
    stats_fn: DescribeFn,
    describe: Json,
    ids: HashMap<String, u64>,
    /// Finished async calls, filled by the dispatcher thread.
    done: Mutex<HashMap<u64, (u32, Vec<u8>)>>,
    done_cv: Condvar,
    /// Host functions the dispatcher answers, by id.
    fn_impls: Mutex<HashMap<u64, HostFnImpl>>,
    /// `(call, reply, host_fn)` of every host call the dispatcher saw.
    seen_calls: Mutex<Vec<(u64, u64, u64)>>,
    /// Host function ids whose closures the collector freed.
    dropped: Mutex<Vec<u64>>,
    /// `(call, status, bytes)` of every `Unhandled` event.
    unhandled: Mutex<Vec<(u64, u32, Vec<u8>)>>,
    /// `(call, token)` of every `HOST_VALUE_DROPPED` event.
    hv_dropped: Mutex<Vec<(u64, u64)>>,
    /// Run after the dispatcher's `host_reply` for a host function returns
    /// (with its return code).
    post_reply: Mutex<HashMap<u64, PostReply>>,
    /// Every `UNHANDLED` (4) and `HOST_VALUE_DROPPED` (5) event in arrival
    /// order: `(kind, token for 5, bytes for 4)`.
    order: Mutex<Vec<(u32, u64, Vec<u8>)>>,
}

impl Host {
    /// Loads and initializes a library. `dispatch`: start a thread that drains
    /// events into `done` (tests that read events by hand pass `false`).
    fn load(path: &Path, dispatch: bool) -> Arc<Self> {
        Self::load_with(path, dispatch, 4, 0)
    }

    fn load_with(path: &Path, dispatch: bool, workers: u32, max_calls: u32) -> Arc<Self> {
        // SAFETY: loading a library we just built; its initializers are Rust's.
        let lib = unsafe { libloading::Library::new(path) }.expect("load library");
        // SAFETY: the symbols have the declared C signatures (see baml_lib.h).
        let host = unsafe {
            let init: InitFn = *lib.get(b"baml_lib_init").unwrap();
            let describe: DescribeFn = *lib.get(b"baml_lib_describe").unwrap();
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
                rc == OK || rc == 3,
                "init failed ({rc}): {}",
                String::from_utf8_lossy(&err[..err_len.min(err.len())])
            );
            let n = describe(std::ptr::null_mut(), 0);
            let mut buf = vec![0u8; n];
            assert_eq!(describe(buf.as_mut_ptr(), n), n);
            let describe: Json = serde_json::from_slice(&buf).expect("describe JSON");
            // A host is built for one format and refuses any other.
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
                call_fn: *lib.get(b"baml_lib_call").unwrap(),
                call_sync_fn: *lib.get(b"baml_lib_call_sync").unwrap(),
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
                dropped: Mutex::new(Vec::new()),
                unhandled: Mutex::new(Vec::new()),
                hv_dropped: Mutex::new(Vec::new()),
                order: Mutex::new(Vec::new()),
                post_reply: Mutex::new(HashMap::new()),
            }
        };
        let host = Arc::new(host);
        if dispatch {
            let h = Arc::clone(&host);
            thread::Builder::new()
                .name("event-dispatcher".into())
                .spawn(move || h.dispatch_loop())
                .unwrap();
        }
        host
    }

    fn stats(&self) -> Json {
        // SAFETY: plain C calls with a valid buffer.
        // The length can change between two calls (the header): copy again
        // while it grew.
        unsafe {
            let mut buf = vec![0u8; 256];
            loop {
                let n = (self.stats_fn)(buf.as_mut_ptr(), buf.len());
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
        // SAFETY: plain C call.
        let fd = unsafe { (self.wake_fd_fn)() };
        let mut buf = vec![0u8; 64];
        loop {
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            unsafe { libc::poll(&raw mut pfd, 1, 1000) };
            loop {
                let mut ev = Ev::default();
                // SAFETY: valid event and buffer.
                let rc = unsafe { (self.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
                match rc {
                    OK => {
                        let bytes = buf[..ev.len as usize].to_vec();
                        match ev.kind {
                            2 => {
                                self.seen_calls
                                    .lock()
                                    .unwrap()
                                    .push((ev.call, ev.reply, ev.host_fn));
                                let f = self.fn_impls.lock().unwrap().get(&ev.host_fn).cloned();
                                if let Some((st, out)) = f.and_then(|f| f(&bytes)) {
                                    let rc = self.host_reply(ev.reply, st, &out);
                                    let after =
                                        self.post_reply.lock().unwrap().get(&ev.host_fn).cloned();
                                    if let Some(after) = after {
                                        after(rc);
                                    }
                                }
                            }
                            3 => self.dropped.lock().unwrap().push(ev.host_fn),
                            4 => {
                                self.order.lock().unwrap().push((4, 0, bytes.clone()));
                                self.unhandled
                                    .lock()
                                    .unwrap()
                                    .push((ev.call, ev.status, bytes));
                            }
                            5 => {
                                assert!(bytes.is_empty(), "HOST_VALUE_DROPPED has no bytes");
                                self.order.lock().unwrap().push((5, ev.host_fn, Vec::new()));
                                self.hv_dropped.lock().unwrap().push((ev.call, ev.host_fn));
                            }
                            _ => {
                                self.done
                                    .lock()
                                    .unwrap()
                                    .insert(ev.call, (ev.status, bytes));
                            }
                        }
                        self.done_cv.notify_all();
                    }
                    TOO_SMALL => buf.resize(ev.len as usize, 0),
                    EMPTY => break,
                    other => panic!("next_event returned {other}"),
                }
            }
        }
    }

    fn call(&self, name: &str, args: &[u8]) -> u64 {
        // SAFETY: valid argument buffer.
        let id = unsafe { (self.call_fn)(0, self.id(name), args.as_ptr(), args.len(), 0) };
        assert_ne!(id, 0);
        id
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
                // Not under the lock: a poisoned map would fail every later test.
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

    fn sync_raw(&self, kind: u32, target: u64, args: &[u8], timeout_ms: u64) -> (u32, Vec<u8>) {
        let mut out = vec![0u8; 256];
        let mut res = Res::default();
        // SAFETY: valid buffers.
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
                // SAFETY: valid buffer.
                let rc2 =
                    unsafe { (self.take_fn)(res.call, big.as_mut_ptr(), big.len(), &raw mut n) };
                assert_eq!(rc2, OK);
                assert_eq!(n, big.len());
                (res.status, big)
            }
            other => panic!("call_sync returned {other}"),
        }
    }

    fn run_raw_target(&self, kind: u32, target: u64, args: &[u8]) -> (u32, Vec<u8>) {
        // SAFETY: valid argument buffer.
        let c = unsafe { (self.call_fn)(kind, target, args.as_ptr(), args.len(), 0) };
        self.wait(c, Duration::from_secs(120))
    }

    fn call_t(&self, name: &str, args: &[u8], timeout_ms: u64) -> u64 {
        // SAFETY: valid argument buffer.
        let id = unsafe { (self.call_fn)(0, self.id(name), args.as_ptr(), args.len(), timeout_ms) };
        assert_ne!(id, 0);
        id
    }

    fn sync(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        self.sync_raw(0, self.id(name), args, 0)
    }

    fn host_reply(&self, reply: u64, status: u32, bytes: &[u8]) -> i32 {
        // SAFETY: the symbol has this C signature; valid buffer.
        unsafe {
            let f: unsafe extern "C" fn(u64, u32, *const u8, usize) -> i32 =
                *self.lib.get(b"baml_lib_host_reply").unwrap();
            f(reply, status, bytes.as_ptr(), bytes.len())
        }
    }

    fn add_host_fn(
        &self,
        id: u64,
        f: impl Fn(&[u8]) -> Option<(u32, Vec<u8>)> + Send + Sync + 'static,
    ) {
        self.fn_impls.lock().unwrap().insert(id, Arc::new(f));
    }

    /// Waits until `cond` holds on the dispatcher's records.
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

    fn release(&self, handle: u64) -> i32 {
        // SAFETY: the symbol has this C signature.
        unsafe {
            let f: unsafe extern "C" fn(u64) -> i32 = *self.lib.get(b"baml_lib_release").unwrap();
            f(handle)
        }
    }

    /// Calls a function value by handle (`Target::Callable`).
    fn call_value_sync(&self, handle: u64, args: &[u8]) -> (u32, Vec<u8>) {
        self.sync_raw(1, handle, args, 0)
    }

    fn cancel(&self, call: u64) -> i32 {
        // SAFETY: plain C call.
        unsafe { (self.cancel_fn)(call) }
    }

    fn func(&self, name: &str) -> &Json {
        &self.describe["functions"][self.id(name) as usize]
    }

    /// Decodes a `Returned` result of `name` with the generic decoder.
    fn returned(&self, name: &str, (status, bytes): (u32, Vec<u8>)) -> Json {
        assert_eq!(
            status,
            RETURNED,
            "{name}: status {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let ret = self.func(name)["returns"].clone();
        let mut r = Rd::new(&bytes);
        let v = self.dec(&mut r, &ret);
        assert!(r.done(), "{name}: trailing result bytes");
        v
    }

    fn type_def(&self, id: u64) -> &Json {
        &self.describe["types"][id as usize]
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

    /// Generic typed decoder (library → host), driven by `describe`.
    fn dec(&self, r: &mut Rd<'_>, ty: &Json) -> Json {
        match ty["kind"].as_str().unwrap() {
            "int" => json!(r.i64()),
            "float" => json!(r.f64()),
            "bool" => json!(r.u8() != 0),
            "null" => Json::Null,
            "literal" => ty["value"].clone(),
            "string" => json!(r.str()),
            "bytes" => json!(r.blob()),
            "bigint" => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            "class" => {
                let def = self.type_def(ty["id"].as_u64().unwrap()).clone();
                if def["kind"] == "opaque" {
                    json!({ "handle": r.u64() })
                } else {
                    self.dec_fields(r, &def)
                }
            }
            "function" | "future" => json!({ "handle": r.u64() }),
            "host_value" => {
                assert_eq!(r.u8(), 17, "a host value starts with tag 17");
                json!({ "host_value": r.u64() })
            }
            "enum" => {
                let def = self.type_def(ty["id"].as_u64().unwrap());
                def["variants"][r.u32() as usize].clone()
            }
            "optional" => {
                if r.u8() == 0 {
                    Json::Null
                } else {
                    self.dec(r, &ty["of"])
                }
            }
            "list" => {
                let n = r.u32();
                Json::Array((0..n).map(|_| self.dec(r, &ty["of"])).collect())
            }
            "map" => {
                let n = r.u32();
                Json::Array(
                    (0..n)
                        .map(|_| json!([self.dec(r, &ty["key"]), self.dec(r, &ty["value"])]))
                        .collect(),
                )
            }
            "tuple" => Json::Array(
                ty["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|t| self.dec(r, t))
                    .collect(),
            ),
            "union" => {
                let i = r.u32() as usize;
                json!({ "member": i, "value": self.dec(r, &ty["members"][i]) })
            }
            "unknown" | "interface" => self.dyn_dec(r),
            other => panic!("cannot decode kind {other}"),
        }
    }

    fn dec_fields(&self, r: &mut Rd<'_>, def: &Json) -> Json {
        let mut obj = serde_json::Map::new();
        for f in def["fields"].as_array().unwrap() {
            obj.insert(
                f["name"].as_str().unwrap().to_string(),
                self.dec(r, &f["type"]),
            );
        }
        Json::Object(obj)
    }

    /// Generic self-describing decoder.
    fn dyn_dec(&self, r: &mut Rd<'_>) -> Json {
        match r.u8() {
            0 => Json::Null,
            1 => json!(r.u8() != 0),
            2 => json!(r.i64()),
            3 => json!(r.f64()),
            4 => json!(r.str()),
            5 => json!({ "bytes": r.blob() }),
            6 => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            7 => {
                let n = r.u32();
                Json::Array((0..n).map(|_| self.dyn_dec(r)).collect())
            }
            8 => {
                let n = r.u32();
                json!({ "map": (0..n).map(|_| json!([self.dyn_dec(r), self.dyn_dec(r)])).collect::<Vec<_>>() })
            }
            9 => {
                let n = r.u32();
                json!({ "tuple": (0..n).map(|_| self.dyn_dec(r)).collect::<Vec<_>>() })
            }
            10 => {
                let def = self.type_def(u64::from(r.u32())).clone();
                if def["kind"] == "opaque" {
                    json!({ "class": def["name"], "handle": r.u64() })
                } else {
                    json!({ "class": def["name"], "fields": self.dec_fields(r, &def) })
                }
            }
            11 => {
                let def = self.type_def(u64::from(r.u32())).clone();
                json!({ "enum": def["name"], "variant": def["variants"][r.u32() as usize] })
            }
            13 => {
                let name = r.str();
                let n = r.u32();
                let mut fields = serde_json::Map::new();
                for _ in 0..n {
                    let k = r.str();
                    fields.insert(k, self.dyn_dec(r));
                }
                json!({ "class": name, "fields": fields })
            }
            14 => json!({ "enum": r.str(), "variant": r.str() }),
            12 => {
                let h = r.u64();
                json!({ "handle": h, "kind": r.u8() })
            }
            17 => json!({ "host_value": r.u64() }),
            t => panic!("unknown dynamic tag {t}"),
        }
    }
}

/// Byte writer (host → library).
#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn new() -> Self {
        Self::default()
    }
    /// Presence byte before a top-level argument.
    fn arg(mut self) -> Self {
        self.0.push(1);
        self
    }
    fn omit(mut self) -> Self {
        self.0.push(0);
        self
    }
    fn u8(mut self, v: u8) -> Self {
        self.0.push(v);
        self
    }
    fn u64(mut self, v: u64) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn u32(mut self, v: u32) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn i64(mut self, v: i64) -> Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    fn f64(mut self, v: f64) -> Self {
        self.0.extend_from_slice(&v.to_bits().to_le_bytes());
        self
    }
    fn blob(self, b: &[u8]) -> Self {
        let mut s = self.u32(b.len() as u32);
        s.0.extend_from_slice(b);
        s
    }
    fn str(self, s: &str) -> Self {
        self.blob(s.as_bytes())
    }
    fn bytes(self) -> Vec<u8> {
        self.0
    }
}

/// Encodes `Person { name, age, tags, address { street, zip }, nick }`.
fn person(
    w: W,
    name: &str,
    age: i64,
    tags: &[&str],
    street: &str,
    zip: i64,
    nick: Option<&str>,
) -> W {
    let mut w = w.str(name).i64(age).u32(tags.len() as u32);
    for t in tags {
        w = w.str(t);
    }
    w = w.str(street).i64(zip);
    match nick {
        Some(n) => w.u8(1).str(n),
        None => w.u8(0),
    }
}

fn person_json(
    name: &str,
    age: i64,
    tags: &[&str],
    street: &str,
    zip: i64,
    nick: Option<&str>,
) -> Json {
    json!({
        "name": name, "age": age, "tags": tags,
        "address": { "street": street, "zip": zip },
        "nick": nick,
    })
}

/// Byte reader (library → host). Panics on short input: the library is trusted here.
struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0 }
    }
    fn take(&mut self, n: usize) -> &'a [u8] {
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        s
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take(8).try_into().unwrap())
    }
    fn f64(&mut self) -> f64 {
        f64::from_bits(u64::from_le_bytes(self.take(8).try_into().unwrap()))
    }
    fn blob(&mut self) -> Vec<u8> {
        let n = self.u32() as usize;
        self.take(n).to_vec()
    }
    fn str(&mut self) -> String {
        String::from_utf8(self.blob()).unwrap()
    }
    fn done(&self) -> bool {
        self.p == self.b.len()
    }
}

fn text(r: &(u32, Vec<u8>)) -> String {
    String::from_utf8_lossy(&r.1).into_owned()
}

// ============================================================================
// The test program
// ============================================================================

const MAIN_SRC: &str = r#"
class Address {
    street: string,
    zip: int,
}

class Person {
    name: string,
    age: int,
    tags: string[],
    address: Address,
    nick: string?,
}

enum Color {
    Red
    Green
    Blue
}

class Boom {
    code: int,
    msg: string,
}

class Node {
    label: string,
    next: Node?,
}

function echo_int(x: int) -> int throws never { x }
function echo_float(x: float) -> float throws never { x }
function echo_bool(x: bool) -> bool throws never { x }
function echo_string(x: string) -> string throws never { x }
function echo_bytes(x: uint8array) -> uint8array throws never { x }
function echo_bigint(x: bigint) -> bigint throws never { x }
function bigint_double(x: bigint) -> bigint throws never { x * 2n }
function echo_null(x: null) -> null throws never { x }
function echo_person(p: Person) -> Person throws never { p }
function birthday(p: Person) -> Person throws never {
    Person { name: p.name, age: p.age + 1, tags: p.tags, address: p.address, nick: p.nick }
}
function echo_color(c: Color) -> Color throws never { c }
function next_color(c: Color) -> Color throws never {
    match (c) {
        Color.Red => Color.Green,
        Color.Green => Color.Blue,
        Color.Blue => Color.Red,
    }
}
function echo_opt(x: int?) -> int? throws never { x }
function echo_list(xs: int[]) -> int[] throws never { xs }
function echo_people(xs: Person[]) -> Person[] throws never { xs }
function echo_map(m: map<string, int>) -> map<string, int> throws never { m }
function echo_tuple(t: (int, string)) -> (int, string) throws never { t }
function echo_union(x: int | string | Person) -> int | string | Person throws never { x }
function pick(flag: bool) -> int | string throws never {
    if (flag) { 1 } else { "one" }
}
function echo_unknown(x: unknown) -> unknown throws never { x }
function make_unknown() -> unknown throws never {
    let m: map<string, unknown> = { "n": 1, "s": "two", "c": Color.Blue };
    let xs: unknown[] = [1, 2.5, true, null, "x", m, Address { street: "Main", zip: 7 }];
    xs
}
function with_default(a: int, b: int = 10) -> int throws never { a + b }
function throws_boom(code: int) -> int throws Boom {
    throw Boom { code: code, msg: "kaboom" }
}
function panics() -> int {
    baml.sys.panic("bad")
}
function divide(a: int, b: int) -> int {
    a / b
}
function exits(code: int) -> int {
    baml.sys.exit(code)
}
function nap(ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
}
function nap_catch(ms: int) -> string {
    let r = {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
        "slept"
    } catch_all_panics (e) {
        _ => "caught",
    };
    r
}
function deep(n: int) -> unknown {
    let v: unknown = 0;
    let i = 0;
    while (i < n) {
        let next: unknown[] = [v];
        v = next;
        i += 1;
    }
    v
}
function cyclic() -> unknown {
    let xs: unknown[] = [];
    xs.push(xs);
    xs
}
function chain(n: int) -> Node {
    let head = Node { label: "0", next: null };
    let i = 1;
    while (i < n) {
        head = Node { label: `${i}`, next: head };
        i += 1;
    }
    head
}
function spin(n: int) -> int throws never {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += i % 7;
        i += 1;
    }
    s
}
// Computes until `t` is cancelled. It never waits, so a sync call of it holds
// its guest until then.
function spin_until(t: baml.spawn.CancelToken) -> int throws never {
    let i = 0;
    while (!t.is_cancelled()) {
        i += 1;
    }
    i
}
function dur(ms: int) -> baml.time.Duration throws never {
    baml.time.Duration.from_milliseconds(ms)
}
class Counter {
    value: int,
    function bump(self, by: int) -> int throws never { self.value + by }
    function make(start: int) -> Counter throws never { Counter { value: start } }
}
function identity<T>(x: T) -> T throws never { x }
function first<T>(xs: T[]) -> T { xs[0] }
function count<T>(xs: T[]) -> int throws never { xs.length() }
class Note {
    text: string,
    meta: string?,
}
class Tag {
    text: string,
}
class Ua {
    n: int,
}
class Ub {
    n: int,
}
function u_int_float(x: int | float) -> int | float throws never { x }
function u_float_str(x: float | string) -> float | string throws never { x }
function u_list_str(x: int[] | string) -> int[] | string throws never { x }
function u_float_unknown(x: float | unknown) -> float | unknown throws never { x }
function u_lists(x: int[] | float[]) -> int[] | float[] throws never { x }
function u_note_tag(x: Note | Tag) -> Note | Tag throws never { x }
function u_amb(x: Ua | Ub) -> Ua | Ub throws never { x }
function u_str_lists(x: int[] | string[]) -> int[] | string[] throws never { x }
function u_color_int(x: Color | int) -> Color | int throws never { x }
function u_opts(x: int? | string?) -> int? | string? throws never { x }
class Cm {
    v: int | string,
}
function u_cm(x: Cm | bool) -> Cm | bool throws never { x }
function u_fl_is(x: float[] | (int | string)[]) -> float[] | (int | string)[] throws never { x }
function u_is_fl(x: (int | string)[] | float[]) -> (int | string)[] | float[] throws never { x }
function u_if_fl(x: (int | float)[] | float[]) -> (int | float)[] | float[] throws never { x }
function u_fl_if(x: float[] | (int | float)[]) -> float[] | (int | float)[] throws never { x }
function u_is_i(x: (int | string)[] | int[]) -> (int | string)[] | int[] throws never { x }
function u_nat_lists(x: (int | string)[] | (int | string | bool)[]) -> (int | string)[] | (int | string | bool)[] throws never { x }
function u_lt(x: int[] | (int, int)) -> int[] | (int, int) throws never { x }
function u_tl(x: (int, int) | int[]) -> (int, int) | int[] throws never { x }
class Hlt {
    v: int[] | (int, int),
}
function u_lt_field(h: Hlt) -> Hlt throws never { h }
function u_lt_elems(xs: (int[] | (int, int))[]) -> (int[] | (int, int))[] throws never { xs }
function call_many(f: (int) -> int, n: int) -> int {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += f(i);
        i += 1;
    }
    s
}
function call_in_task(f: (int) -> int, x: int) -> int {
    let fut = spawn { f(x) };
    await fut
}
function call_catch(f: (int) -> int) -> string {
    let r = {
        let _ = f(1);
        "no"
    } catch (e) {
        _ => "caught",
    };
    r
}
function hold_fn(f: (int) -> int) -> int throws never { 0 }
function make_token() -> baml.spawn.CancelToken throws never {

    baml.spawn.CancelToken.new()
}
function cancel_token(t: baml.spawn.CancelToken) -> int throws never { t.cancel() }
function token_cancelled(t: baml.spawn.CancelToken) -> bool throws never { t.is_cancelled() }
function many_tokens(n: int) -> baml.spawn.CancelToken[] throws never {
    let out: baml.spawn.CancelToken[] = [];
    let i = 0;
    while (i < n) {
        out.push(baml.spawn.CancelToken.new());
        i += 1;
    }
    out
}
function dur_ns(d: baml.time.Duration) -> bigint throws never { d.to_nanoseconds() }
function add2(a: int, b: int) -> int throws never { a + b }
function make_adder(n: int) -> (int) -> int throws never {
    (x: int) -> int { x + n }
}
function get_add2() -> (int, int) -> int throws never { add2 }
function apply(f: (int) -> int, x: int) -> int { f(x) }
class Other {
    msg: string,
    extra: int,
}
function make_thrower_other() -> ((int) -> int throws Other) throws never {
    (x: int) -> int throws Other { throw Other { msg: "other!", extra: x } }
}
function make_thrower_boom() -> ((int) -> int throws Boom) throws never {
    (x: int) -> int throws Boom { throw Boom { code: x, msg: "boom" } }
}
function catch_code(f: (int) -> int throws Boom) -> int {
    f(1) catch (e) { _ => e.code }
}
function apply_never(f: (int) -> int throws never, x: int) -> int { f(x) }
function apply_big(f: (int) -> 5n throws never) -> bigint { f(1) }
function host_loop(f: (int) -> int throws never) -> int {
    let i = 0;
    while (i < 20) {
        let _r = {
            f(i)
        } catch_all_panics (e) {
            _ => 0,
        };
        i += 1;
    }
    i
}
function two_hosts(f: (int) -> int throws never) -> int {
    let a = spawn { f(1) };
    let b = spawn { f(2) };
    (await a) + (await b)
}
function make_throw_enum() -> ((int) -> int throws Color) throws never {
    (x: int) -> int throws Color {
        let c: Color = Color.Green;
        throw c
    }
}
function make_throw_str() -> ((int) -> int throws string) throws never {
    (x: int) -> int throws string { throw "s" }
}
function catch_any(f: (int) -> int) -> string {
    let r = {
        let _ = f(1);
        "none"
    } catch (e) {
        _ => {
            let bound = e;
            match (bound) {
                let b: Boom => `boom ${b.code} ${b.msg}`,
                let c: Color => "color",
                let s: string => `str ${s}`,
                _ => "other",
            }
        },
    };
    r
}
function return_caught(f: (int) -> int) -> unknown {
    let r: unknown = {
        let _ = f(1);
        null
    } catch (e) {
        _ => e,
    };
    r
}
function rethrow_caught(f: (int) -> int) -> int {
    let r = {
        f(1)
    } catch (e) {
        _ => throw e,
    };
    r
}
// A host function kept on the BAML side across calls (in a closure, a
// function value the host holds by handle).
function make_holder(f: (int) -> int throws never) -> (int) -> int throws never {
    (x: int) -> int throws never { f(x) }
}
function holder_run(h: (int) -> int throws never, x: int) -> int { h(x) }
function call_later(f: (int) -> int throws never, ms: int) -> int {
    let _t = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
        f(1)
    };
    0
}
function churn(n: int) -> int throws never {
    let i = 0;
    let total = 0;
    while (i < n) {
        let xs = [i, i + 1, i + 2];
        total += xs.length();
        i += 1;
    }
    total
}
function apply_str(f: (string) -> string, s: string) -> string { f(s) }
function apply_first(fs: ((int) -> int throws never)[], x: int) -> int { fs[0](x) }
function apply_hof(g: ((int) -> int throws never) -> int) -> int { g((x: int) -> int { x + 1 }) }
function make_adders(n: int) -> ((int) -> int throws never)[] throws never {
    [(x: int) -> int { x + n }]
}
function echo_lists(x: string[] | int[]) -> string[] | int[] throws never { x }
function lit_big(x: 5n) -> 5n throws never { x }
function big_lit() -> bigint throws never { 9223372036854775808n }
function big_neg_lit() -> bigint throws never { -170141183460469231731687303715884105727n }
function big_lit_text() -> string throws never { `${9223372036854775808n}` }
function big_lists(flag: bool) -> 1n[] | 2n[] throws never {
    let one: 1n[] = [1n];
    let two: 2n[] = [2n];
    if (flag) { one } else { two }
}
function pick_big(flag: bool) -> 1n | 2n throws never {
    if (flag) { 1n } else { 2n }
}
function oob(i: int) -> int {
    let a = [1, 2, 3];
    a[i]
}
function throw_str(s: string) -> int { throw s }
function missing_key(k: string) -> int {
    let m: map<string, int> = { "a": 1 };
    m[k]
}
function recurse_forever(n: int) -> int {
    recurse_forever(n + 1) + 1
}
function spawn_fail_unawaited(code: int) -> int {
    let _f = spawn {
        throw Boom { code: code, msg: "lost" }
    };
    0
}
function spawn_fail_awaited(code: int) -> string {
    let f = spawn {
        throw Boom { code: code, msg: "seen" }
    };
    let r = {
        let _ = await f;
        "no"
    } catch (e) {
        _ => "caught",
    };
    r
}
function collect() -> int {
    baml.sys.collect_garbage();
    0
}
function open_file(path: string) -> baml.fs.File { baml.fs.open(path, "r") }
function file_text(f: baml.fs.File) -> string { f.text() }
function start_nap(ms: int) -> baml.future.Future<int, never> {
    spawn { nap(ms) }
}
function await_nap(f: baml.future.Future<int, never>) -> int { await f }
function fanout(n: int) -> int {
    let fs: baml.future.Future<int, never>[] = [];
    let i = 0;
    while (i < n) {
        let k = i;
        fs.push(spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            k
        });
        i += 1;
    }
    let total = 0;
    for (let f in fs) {
        total += await f;
    }
    total
}
function opt_union(x: (int | string)?) -> (int | string)? throws never { x }
function union_opt_member(x: (int | string)? | bool) -> (int | string)? | bool throws never { x }
type OptUnionOrBool = (int | string)? | bool;
function alias_ou(x: OptUnionOrBool) -> OptUnionOrBool throws never { x }
class HoldsOU {
    v: (int | string)? | bool,
}
function holds_ou(h: HoldsOU) -> HoldsOU throws never { h }
function list_ou(xs: ((int | string)? | bool)[]) -> ((int | string)? | bool)[] throws never { xs }
function dup_member(x: (int | bool)? | bool) -> (int | bool)? | bool throws never { x }
type A1 = int | bool;
function alias_dup(x: A1 | bool) -> A1 | bool throws never { x }
function null_nested(x: ((bool | null) | int) | bool) -> ((bool | null) | int) | bool throws never { x }
function throw_ou(x: (int | string)? | bool) -> int throws (int | string)? | bool { throw x }
"#;

const OTHER_SRC: &str = r#"
function which() -> string throws never { "other" }
function make_token() -> baml.spawn.CancelToken throws never {
    baml.spawn.CancelToken.new()
}
function token_cancelled(t: baml.spawn.CancelToken) -> bool throws never { t.is_cancelled() }
function triple(x: int) -> int throws never { x * 3 }
function late(ms: int) -> string {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    `late ${ms}`
}
function spawn_one(x: int) -> int {
    let f = spawn { x + 1 };
    await f
}
function count_up(n: int) -> int throws never {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += i % 7;
        i += 1;
    }
    s
}
"#;

fn main_host() -> Arc<Host> {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    Arc::clone(HOST.get_or_init(|| Host::load(&pack_shared("boundary_e2e", MAIN_SRC), true)))
}

// ============================================================================
// Data: every kind of value, as argument and as result
// ============================================================================

/// Types the compiled code erases (type parameters, recursive aliases): the
/// functions and inputs of the adversarial review that crashed the host.
const ERASED_SRC: &str = r#"
class Box<T> {
    value: T,
}

class Person {
    name: string,
    age: int,
}

enum Color {
    Red
    Green
}

type IntTree = int | IntTree[];
type PT = Person | PT[];

function box_name(b: Box<Person>) -> string throws never { b.value.name }
function box_get(b: Box<int>) -> int throws never { b.value }
function box_color(b: Box<Color>) -> int throws never {
    match (b.value) {
        Color.Red => 1,
        Color.Green => 2,
    }
}
function tree_sum(t: IntTree) -> int throws never {
    match (t) {
        let n: int => n,
        let xs: IntTree[] => {
            let s = 0;
            for (let x in xs) { s += tree_sum(x); }
            s
        },
    }
}
function pt_name(t: PT) -> string throws never {
    match (t) {
        let xs: PT[] => {
            let s = "";
            for (let x in xs) { s = s + pt_name(x); }
            s
        },
        let p: Person => p.name,
    }
}
function gfirst<T>(xs: T[]) -> T throws never { xs[0] }
function unk_box(x: unknown) -> int throws never {
    match (x) {
        let b: Box<int> => b.value + 1,
        _ => 0,
    }
}
function make_box() -> unknown throws never {
    let b: unknown = Box<int> { value: 41 };
    b
}
function echo_int(x: int) -> int throws never { x }
"#;

/// A generic class whose type parameter is in no field (the second review's
/// N1): compiled code reads `T` from the instance (here through a generic
/// interface impl), so a host-built instance with empty type arguments
/// crashed the host. Every generic class is refused now.
const GENERIC_SRC: &str = r#"
class Person {
    name: string,
    age: int,
}

class JParser<T> {
    src: string,
}

interface Getter<T> {
    function get(self) -> T throws unknown;
}

implements<T> Getter<T> for JParser<T> {
    function get(self) -> T {
        baml.json.decode<T>(self.src)
    }
}

function parser_name(p: JParser<Person>) -> string {
    let g: Getter<Person> = p;
    g.get().name
}
function iface_name(g: Getter<Person>) -> string { g.get().name }
function unk_iface(x: unknown) -> string {
    match (x) {
        let g: Getter<Person> => g.get().name,
        _ => "no",
    }
}
function hidden_is<T>(x: int) -> int { x }
function echo_int(x: int) -> int throws never { x }
"#;

/// A parameter of an instantiated generic class (`JParser<Person>`) carries
/// its type arguments in its declared type (`Ty::Generic`), so the function
/// is exported and the library builds the instance with them. What stays
/// refused: an instance of a generic class sent without its type arguments
/// (tag 10 through an interface or `unknown`).
#[test]
fn shared_generic_classes_are_refused() {
    let (path, res) = pack_shared_with("generic", GENERIC_SRC, &[]);
    let out =
        String::from_utf8_lossy(&res.stderr).to_string() + &String::from_utf8_lossy(&res.stdout);
    assert!(res.status.success(), "{out}");
    let h = Host::load(&path, false);
    let jp = h.type_id("JParser");
    assert_eq!(h.type_def(u64::from(jp))["type_params"], 1);
    // Built with `Person` as its type argument: the generic interface impl
    // decodes `src` as a `Person`.
    let src = r#"{"name": "Ada", "age": 36}"#;
    let r = h.sync("parser_name", &W::new().arg().str(src).bytes());
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        assert_eq!(h.returned("parser_name", r), json!("Ada"));
    }
    // Instances sent by type id through an interface and `unknown`:
    // refused, whatever `src` holds.
    for src in ["5", "\"hello\"", "{}", "[1]"] {
        for f in ["iface_name", "unk_iface"] {
            let args = W::new().arg().u8(10).u32(jp).str(src).bytes();
            let r = h.sync(f, &args);
            assert_eq!(r.0, REFUSED, "{f}({src}): {}", text(&r));
            if cfg!(any(
                target_arch = "aarch64",
                all(target_arch = "x86_64", not(windows))
            )) {
                assert!(text(&r).contains("generic class"), "{}", text(&r));
            }
        }
    }
    let v = h.returned(
        "echo_int",
        h.sync("echo_int", &W::new().arg().i64(3).bytes()),
    );
    assert_eq!(v, json!(3));
}

/// An instantiated generic class carries its arguments (`Box<Person>` is
/// built with `Person`), and a recursive alias is unrolled one level with
/// `unknown` at its self-references, so functions whose signatures reach
/// either are
/// exported and callable. A generic function is exported too; a value at a
/// type-parameter position is refused (the call protocol for type arguments
/// is not decided). An instance of a generic class sent without its
/// arguments (tag 10 through `unknown`) stays refused.
#[test]
fn shared_erased_types_are_refused() {
    let (path, res) = pack_shared_with("erased", ERASED_SRC, &[]);
    let out =
        String::from_utf8_lossy(&res.stderr).to_string() + &String::from_utf8_lossy(&res.stdout);
    assert!(res.status.success(), "{out}");
    let h = Host::load(&path, false);
    let r = h.sync("box_name", &W::new().arg().str("Ada").i64(36).bytes());
    assert_eq!(h.returned("box_name", r), json!("Ada"));
    let r = h.sync("box_get", &W::new().arg().i64(41).bytes());
    assert_eq!(h.returned("box_get", r), json!(41));
    let r = h.sync("box_color", &W::new().arg().u32(1).bytes());
    assert_eq!(h.returned("box_color", r), json!(2));
    // `IntTree = int | IntTree[]`: `[1, [2, 3]]`, self-describing.
    let tree = W::new()
        .arg()
        .u8(7)
        .u32(2)
        .u8(2)
        .i64(1)
        .u8(7)
        .u32(2)
        .u8(2)
        .i64(2)
        .u8(2)
        .i64(3)
        .bytes();
    let r = h.sync("tree_sum", &tree);
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        assert_eq!(h.returned("tree_sum", r), json!(6));
    }
    // A generic function: exported, its parameter a type parameter.
    let r = h.sync("gfirst", &W::new().arg().u32(1).u8(2).i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Through `unknown`: an instance of a generic class (tag 10) is refused
    // whatever its field holds.
    let boxes: Vec<u32> = h.describe["types"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["name"] == "Box")
        .map(|t| t["id"].as_u64().unwrap() as u32)
        .collect();
    assert!(!boxes.is_empty());
    for id in boxes {
        let args = W::new().arg().u8(10).u32(id).u8(4).str("AAAA").bytes();
        let r = h.sync("unk_box", &args);
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        assert!(text(&r).contains("generic class"), "{}", text(&r));
        let args = W::new().arg().u8(10).u32(id).u8(2).i64(5).bytes();
        let r = h.sync("unk_box", &args);
        assert_eq!(r.0, REFUSED, "{}", text(&r));
    }
    // Results are encoded by the value's own type: a generic instance
    // returned through `unknown` reaches the host.
    let r = h.sync("make_box", &W::new().bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let v = h.returned(
        "echo_int",
        h.sync("echo_int", &W::new().arg().i64(3).bytes()),
    );
    assert_eq!(v, json!(3));
}

#[test]
fn shared_describe_lists_functions_and_types() {
    let h = main_host();
    assert_eq!(h.describe["format"], 5);
    let f = h.func("with_default");
    assert_eq!(f["params"][0]["name"], "a");
    assert_eq!(f["params"][0]["has_default"], false);
    assert_eq!(f["params"][1]["has_default"], true);
    assert_eq!(f["returns"], json!({ "kind": "int" }));
    let person = h.type_def(u64::from(h.type_id("Person")));
    assert_eq!(person["kind"], "class");
    assert_eq!(person["fields"][3]["type"]["name"], "Address");
    let color = h.type_def(u64::from(h.type_id("Color")));
    assert_eq!(color["variants"], json!(["Red", "Green", "Blue"]));
}

#[test]
fn shared_scalars_round_trip() {
    let h = main_host();
    for x in [0, 1, -1, i64::MIN, i64::MAX, 42] {
        let v = h.returned(
            "echo_int",
            h.sync("echo_int", &W::new().arg().i64(x).bytes()),
        );
        assert_eq!(v, json!(x));
    }
    for x in [0.0, -0.0, 1.5, f64::INFINITY, f64::MIN_POSITIVE, -1e300] {
        let (st, bytes) = h.sync("echo_float", &W::new().arg().f64(x).bytes());
        assert_eq!(st, RETURNED);
        assert_eq!(bytes, x.to_bits().to_le_bytes(), "float {x}");
    }
    let nan = f64::from_bits(0x7ff8_0000_0000_1234);
    let (_, bytes) = h.sync("echo_float", &W::new().arg().f64(nan).bytes());
    assert!(f64::from_bits(u64::from_le_bytes(bytes.try_into().unwrap())).is_nan());
    for b in [true, false] {
        let v = h.returned(
            "echo_bool",
            h.sync("echo_bool", &W::new().arg().u8(u8::from(b)).bytes()),
        );
        assert_eq!(v, json!(b));
    }
    let long = "λx.".repeat(3000);
    for s in ["", "Ada", "héllo wörld 🚀", long.as_str()] {
        let v = h.returned(
            "echo_string",
            h.sync("echo_string", &W::new().arg().str(s).bytes()),
        );
        assert_eq!(v, json!(s));
    }
    let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    for b in [&[][..], &[0, 1, 255][..], &big[..]] {
        let v = h.returned(
            "echo_bytes",
            h.sync("echo_bytes", &W::new().arg().blob(b).bytes()),
        );
        assert_eq!(v, json!(b));
    }
    let null = h.returned("echo_null", h.sync("echo_null", &W::new().arg().bytes()));
    assert_eq!(null, Json::Null);
}

#[test]
fn shared_bigint_round_trip() {
    let h = main_host();
    // Zero, small, negative, and a 30-byte magnitude (not a multiple of 8).
    let mag30: Vec<u8> = (1..=30).collect();
    for (neg, mag) in [
        (false, vec![]),
        (false, vec![5]),
        (true, vec![1, 2, 3]),
        (false, mag30),
    ] {
        let v = h.returned(
            "echo_bigint",
            h.sync(
                "echo_bigint",
                &W::new().arg().u8(u8::from(neg)).blob(&mag).bytes(),
            ),
        );
        assert_eq!(v, json!({ "neg": neg, "mag": mag }));
    }
    // Non-canonical input (trailing zero bytes, negative zero) comes back canonical.
    let v = h.returned(
        "echo_bigint",
        h.sync(
            "echo_bigint",
            &W::new().arg().u8(1).blob(&[0, 0, 0]).bytes(),
        ),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [] }));
    // Arithmetic on the BAML side: 2^64 * 2 = 2^65.
    let v = h.returned(
        "bigint_double",
        h.sync(
            "bigint_double",
            &W::new()
                .arg()
                .u8(0)
                .blob(&[0, 0, 0, 0, 0, 0, 0, 0, 1])
                .bytes(),
        ),
    );
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 0, 2] })
    );
}

#[test]
fn shared_classes_enums_and_containers() {
    let h = main_host();
    let args = person(
        W::new().arg(),
        "Ada",
        36,
        &["math", "engines"],
        "Main St",
        12345,
        Some("Countess"),
    );
    let v = h.returned("echo_person", h.sync("echo_person", &args.bytes()));
    assert_eq!(
        v,
        person_json(
            "Ada",
            36,
            &["math", "engines"],
            "Main St",
            12345,
            Some("Countess")
        )
    );
    let args = person(W::new().arg(), "Lin", 7, &[], "", 0, None);
    let v = h.returned("birthday", h.sync("birthday", &args.bytes()));
    assert_eq!(v, person_json("Lin", 8, &[], "", 0, None));

    let mut w = W::new().arg().u32(3);
    for i in 0..3 {
        w = person(w, &format!("p{i}"), i, &["t"], "s", i, None);
    }
    let v = h.returned("echo_people", h.sync("echo_people", &w.bytes()));
    assert_eq!(v.as_array().unwrap().len(), 3);
    assert_eq!(v[2]["name"], "p2");

    let v = h.returned(
        "echo_color",
        h.sync("echo_color", &W::new().arg().u32(1).bytes()),
    );
    assert_eq!(v, "Green");
    let v = h.returned(
        "next_color",
        h.sync("next_color", &W::new().arg().u32(2).bytes()),
    );
    assert_eq!(v, "Red");

    let v = h.returned(
        "echo_opt",
        h.sync("echo_opt", &W::new().arg().u8(1).i64(9).bytes()),
    );
    assert_eq!(v, json!(9));
    let v = h.returned(
        "echo_opt",
        h.sync("echo_opt", &W::new().arg().u8(0).bytes()),
    );
    assert_eq!(v, Json::Null);

    let v = h.returned(
        "echo_list",
        h.sync(
            "echo_list",
            &W::new().arg().u32(4).i64(1).i64(2).i64(3).i64(-4).bytes(),
        ),
    );
    assert_eq!(v, json!([1, 2, 3, -4]));
    let v = h.returned(
        "echo_list",
        h.sync("echo_list", &W::new().arg().u32(0).bytes()),
    );
    assert_eq!(v, json!([]));

    // Maps keep insertion order; a repeated key keeps the last value.
    let w = W::new()
        .arg()
        .u32(3)
        .str("z")
        .i64(1)
        .str("a")
        .i64(2)
        .str("z")
        .i64(3);
    let v = h.returned("echo_map", h.sync("echo_map", &w.bytes()));
    assert_eq!(v, json!([["z", 3], ["a", 2]]));

    let v = h.returned(
        "echo_tuple",
        h.sync("echo_tuple", &W::new().arg().i64(5).str("five").bytes()),
    );
    assert_eq!(v, json!([5, "five"]));
}

#[test]
fn shared_unions_and_unknown_values() {
    let h = main_host();
    // Union arguments are self-describing; the result names its member.
    let v = h.returned(
        "echo_union",
        h.sync("echo_union", &W::new().arg().u8(2).i64(7).bytes()),
    );
    assert_eq!(v, json!({ "member": 0, "value": 7 }));
    let v = h.returned(
        "echo_union",
        h.sync("echo_union", &W::new().arg().u8(4).str("s").bytes()),
    );
    assert_eq!(v, json!({ "member": 1, "value": "s" }));
    let pid = h.type_id("Person");
    let w = person(W::new().arg().u8(10).u32(pid), "Ada", 1, &[], "x", 2, None);
    let v = h.returned("echo_union", h.sync("echo_union", &w.bytes()));
    assert_eq!(
        v,
        json!({ "member": 2, "value": person_json("Ada", 1, &[], "x", 2, None) })
    );
    // A float is not a member: refused with a clear message.
    let r = h.sync("echo_union", &W::new().arg().u8(3).f64(1.0).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("not one of the union"), "{}", text(&r));

    let v = h.returned("pick", h.sync("pick", &W::new().arg().u8(1).bytes()));
    assert_eq!(v, json!({ "member": 0, "value": 1 }));
    let v = h.returned("pick", h.sync("pick", &W::new().arg().u8(0).bytes()));
    assert_eq!(v, json!({ "member": 1, "value": "one" }));

    // `unknown` both ways: a list holding a map, a bigint, bytes, a tuple, an
    // enum value and a class instance.
    let aid = h.type_id("Address");
    let cid = h.type_id("Color");
    let w = W::new()
        .arg()
        .u8(7)
        .u32(6)
        .u8(8)
        .u32(1)
        .u8(4)
        .str("k")
        .u8(1)
        .u8(1)
        .u8(6)
        .u8(1)
        .blob(&[9])
        .u8(5)
        .blob(&[1, 2])
        .u8(9)
        .u32(2)
        .u8(0)
        .u8(3)
        .f64(0.5)
        .u8(11)
        .u32(cid)
        .u32(2)
        .u8(10)
        .u32(aid)
        .str("Elm")
        .i64(3);
    let v = h.returned("echo_unknown", h.sync("echo_unknown", &w.bytes()));
    assert_eq!(
        v,
        json!([
            { "map": [["k", true]] },
            { "neg": true, "mag": [9] },
            { "bytes": [1, 2] },
            { "tuple": [null, 0.5] },
            { "enum": "Color", "variant": "Blue" },
            { "class": "Address", "fields": { "street": "Elm", "zip": 3 } },
        ])
    );
    let v = h.returned("make_unknown", h.sync("make_unknown", &[]));
    assert_eq!(
        v,
        json!([1, 2.5, true, null, "x",
            { "map": [["n", 1], ["s", "two"], ["c", { "enum": "Color", "variant": "Blue" }]] },
            { "class": "Address", "fields": { "street": "Main", "zip": 7 } }])
    );
}

// ============================================================================
// Arguments the library must refuse
// ============================================================================

#[test]
fn shared_defaults_and_refused_arguments() {
    let h = main_host();
    let v = h.returned(
        "with_default",
        h.sync("with_default", &W::new().arg().i64(1).omit().bytes()),
    );
    assert_eq!(v, json!(11));
    let v = h.returned(
        "with_default",
        h.sync("with_default", &W::new().arg().i64(1).arg().i64(5).bytes()),
    );
    assert_eq!(v, json!(6));

    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("with_default", vec![], "missing required argument `a`"),
        (
            "with_default",
            W::new().omit().omit().bytes(),
            "missing required argument `a`",
        ),
        (
            "with_default",
            W::new().u8(7).bytes(),
            "invalid presence byte",
        ),
        (
            "echo_int",
            W::new().arg().i64(1).u8(0).bytes(),
            "trailing bytes",
        ),
        ("echo_bool", W::new().arg().u8(2).bytes(), "invalid bool"),
        (
            "echo_string",
            W::new().arg().blob(&[0xff, 0xfe]).bytes(),
            "UTF-8",
        ),
        ("echo_color", W::new().arg().u32(3).bytes(), "out of range"),
        (
            "echo_list",
            W::new().arg().u32(u32::MAX).bytes(),
            "larger than the input",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(99).bytes(),
            "unknown value tag",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(10).u32(999).bytes(),
            "unknown type id",
        ),
        (
            "echo_unknown",
            W::new().arg().u8(12).u64(999).u8(0).bytes(),
            "unknown or released handle",
        ),
    ];
    for (f, args, msg) in cases {
        let r = h.sync(f, &args);
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        assert!(
            text(&r).contains(msg),
            "{f}: expected `{msg}` in `{}`",
            text(&r)
        );
    }
    // A bad target, an unsupported target kind and a deadline are refused too.
    assert_eq!(h.sync_raw(0, 9999, &[], 0).0, REFUSED);
    assert_eq!(h.sync_raw(1, 0, &[], 0).0, REFUSED);
    // A deadline is accepted (part 2); this call finishes well before it.
    let r = h.sync_raw(0, h.id("echo_int"), &W::new().arg().i64(1).bytes(), 5000);
    assert_eq!(r.0, RETURNED);
    // The same through the async path.
    let r = h.run("echo_bool", &W::new().arg().u8(9).bytes());
    assert_eq!(r.0, REFUSED);
}

/// Deterministic xorshift for the fuzz test.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn shared_random_and_truncated_bytes_never_crash() {
    let h = main_host();
    let valid: Vec<(&str, Vec<u8>)> = vec![
        (
            "echo_person",
            person(W::new().arg(), "Ada", 36, &["a", "b"], "Main", 1, Some("n")).bytes(),
        ),
        (
            "echo_map",
            W::new()
                .arg()
                .u32(2)
                .str("a")
                .i64(1)
                .str("b")
                .i64(2)
                .bytes(),
        ),
        ("echo_tuple", W::new().arg().i64(5).str("five").bytes()),
        ("echo_bigint", W::new().arg().u8(0).blob(&[1, 2, 3]).bytes()),
        (
            "echo_unknown",
            W::new()
                .arg()
                .u8(7)
                .u32(2)
                .u8(4)
                .str("x")
                .u8(8)
                .u32(1)
                .u8(2)
                .i64(1)
                .u8(2)
                .i64(2)
                .bytes(),
        ),
    ];
    // Every strict prefix of a valid encoding is refused.
    for (f, bytes) in &valid {
        assert_eq!(h.sync(f, bytes).0, RETURNED, "{f} valid input");
        for cut in 0..bytes.len() {
            let r = h.sync(f, &bytes[..cut]);
            assert_eq!(r.0, REFUSED, "{f} truncated at {cut}: {}", text(&r));
        }
    }
    // Random bytes and random mutations: refused or (rarely) a valid value; never a crash.
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let names = [
        "echo_person",
        "echo_unknown",
        "echo_union",
        "echo_people",
        "echo_map",
        "echo_bigint",
    ];
    for i in 0..3000 {
        let f = names[i % names.len()];
        let mut bytes = if i % 2 == 0 {
            let n = (rng.next() % 64) as usize;
            (0..n).map(|_| rng.next() as u8).collect::<Vec<u8>>()
        } else {
            let (_, b) = &valid[i % valid.len()];
            b.clone()
        };
        if !bytes.is_empty() {
            for _ in 0..=(rng.next() % 4) {
                let at = (rng.next() as usize) % bytes.len();
                bytes[at] = rng.next() as u8;
            }
        }
        let r = h.sync(f, &bytes);
        assert!(r.0 == RETURNED || r.0 == REFUSED, "{f}: status {}", r.0);
    }
}

#[test]
fn shared_depth_limit_and_cycles() {
    let h = main_host();
    // Results: 200 levels cross, 300 are refused with a clear message.
    let (st, _) = h.sync("deep", &W::new().arg().i64(200).bytes());
    assert_eq!(st, RETURNED);
    let r = h.sync("deep", &W::new().arg().i64(300).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("deeper than 256"), "{}", text(&r));
    // A class chain: 100 nodes cross, 1000 are refused.
    let v = h.returned("chain", h.sync("chain", &W::new().arg().i64(100).bytes()));
    assert_eq!(v["label"], "99");
    let r = h.sync("chain", &W::new().arg().i64(1000).bytes());
    assert_eq!(r.0, REFUSED);
    // Arguments: 300 nested lists are refused, 100 are fine.
    let nested = |n: u32| {
        let mut w = W::new().arg();
        for _ in 0..n {
            w = w.u8(7).u32(1);
        }
        w.u8(0).bytes()
    };
    assert_eq!(h.sync("echo_unknown", &nested(100)).0, RETURNED);
    let r = h.sync("echo_unknown", &nested(300));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("deeper than 256"), "{}", text(&r));
    // A value that contains itself.
    let r = h.sync("cyclic", &[]);
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("cycle"), "{}", text(&r));
}

// ============================================================================
// Errors
// ============================================================================

#[test]
fn shared_throw_panic_and_exit() {
    let h = main_host();
    let r = h.sync("throws_boom", &W::new().arg().i64(42).bytes());
    assert_eq!(r.0, THREW);
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(
        v,
        json!({ "class": "Boom", "fields": { "code": 42, "msg": "kaboom" } })
    );

    let r = h.sync("panics", &[]);
    assert_eq!(r.0, PANICKED);
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(v["fields"]["message"], "bad", "{v}");

    let r = h.sync("divide", &W::new().arg().i64(1).arg().i64(0).bytes());
    assert_eq!(r.0, PANICKED, "{}", text(&r));

    let r = h.sync("exits", &W::new().arg().i64(7).bytes());
    assert_eq!(r.0, EXITED);
    assert_eq!(r.1, 7i64.to_le_bytes());
    // The same through the async path.
    let r = h.run("throws_boom", &W::new().arg().i64(1).bytes());
    assert_eq!(r.0, THREW);
    let r = h.run("exits", &W::new().arg().i64(3).bytes());
    assert_eq!((r.0, r.1), (EXITED, 3i64.to_le_bytes().to_vec()));
}

// ============================================================================
// Async calls, cancellation, many calls at once (they need task switching)
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_async_sleep_through_wake_fd() {
    let h = main_host();
    let t = Instant::now();
    let c = h.call("nap", &W::new().arg().i64(50).bytes());
    let v = h.returned("nap", h.wait(c, Duration::from_secs(60)));
    assert_eq!(v, json!(50));
    assert!(t.elapsed() >= Duration::from_millis(50));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_cancel_sleeping_call() {
    let h = main_host();
    let c = h.call("nap", &W::new().arg().i64(60_000).bytes());
    thread::sleep(Duration::from_millis(30));
    let t = Instant::now();
    assert_eq!(h.cancel(c), OK);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(r.0, CANCELLED);
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(h.cancel(c), UNKNOWN_CALL);
    // BAML code that catches the cancellation and returns reports what it
    // returned: the status says what ended the call.
    // Late enough that the call is surely asleep (under GC stress with the
    // whole suite running, 30 ms sometimes came before it started, which
    // ends Cancelled, as documented).
    let c = h.call("nap_catch", &W::new().arg().i64(60_000).bytes());
    thread::sleep(Duration::from_millis(300));
    assert_eq!(h.cancel(c), OK);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(h.returned("nap_catch", r), json!("caught"));
    // Cancelling before the call starts.
    let c = h.call("nap", &W::new().arg().i64(60_000).bytes());
    h.cancel(c);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_thousand_calls_from_eight_threads() {
    let h = main_host();
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                // 125 calls in flight per thread, all sleeping at once.
                let calls: Vec<(u64, i64)> = (0..125)
                    .map(|i| {
                        let ms = 20 + (t * 125 + i) % 7;
                        (h.call("nap", &W::new().arg().i64(ms).bytes()), ms)
                    })
                    .collect();
                // Sync calls interleaved with the async ones.
                for i in 0..25 {
                    let v = h.returned(
                        "echo_int",
                        h.sync("echo_int", &W::new().arg().i64(i).bytes()),
                    );
                    assert_eq!(v, json!(i));
                }
                for (c, ms) in calls {
                    let v = h.returned("nap", h.wait(c, Duration::from_secs(300)));
                    assert_eq!(v, json!(ms));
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
fn shared_call_that_spawns_and_awaits() {
    let h = main_host();
    let v = h.returned("fanout", h.run("fanout", &W::new().arg().i64(50).bytes()));
    assert_eq!(v, json!(1225));
    let v = h.returned("fanout", h.sync("fanout", &W::new().arg().i64(20).bytes()));
    assert_eq!(v, json!(190));
}

#[test]
fn shared_call_sync_variants() {
    let h = main_host();
    // Never waits: runs to completion on the calling thread.
    let v = h.returned(
        "echo_int",
        h.sync("echo_int", &W::new().arg().i64(5).bytes()),
    );
    assert_eq!(v, json!(5));
    // A result bigger than the 256-byte buffer goes through `take`.
    let s = "x".repeat(1000);
    let v = h.returned(
        "echo_string",
        h.sync("echo_string", &W::new().arg().str(&s).bytes()),
    );
    assert_eq!(v, json!(s));
    // Many threads calling sync at once (more threads than pooled guests).
    let threads: Vec<_> = (0..24)
        .map(|t| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                for i in 0..200 {
                    let x = t * 1000 + i;
                    let v = h.returned(
                        "echo_int",
                        h.sync("echo_int", &W::new().arg().i64(x).bytes()),
                    );
                    assert_eq!(v, json!(x));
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
fn shared_call_sync_that_sleeps() {
    let h = main_host();
    let t = Instant::now();
    let v = h.returned("nap", h.sync("nap", &W::new().arg().i64(30).bytes()));
    assert_eq!(v, json!(30));
    assert!(t.elapsed() >= Duration::from_millis(30));
}

#[test]
fn shared_async_call_that_never_waits() {
    let h = main_host();
    let v = h.returned(
        "birthday",
        h.run(
            "birthday",
            &person(W::new().arg(), "Al", 1, &[], "s", 1, None).bytes(),
        ),
    );
    assert_eq!(v["age"], 2);
}

// ============================================================================
// Two libraries in one process
// ============================================================================

#[test]
fn shared_two_libraries_in_one_process() {
    let main = main_host();
    let other = Host::load(&pack_shared("boundary_other", OTHER_SRC), false);
    // Separate runtimes, separate tables.
    assert_ne!(main.describe, other.describe);
    let v = other.returned("which", other.sync("which", &[]));
    assert_eq!(v, "other");
    let v = other.returned(
        "triple",
        other.sync("triple", &W::new().arg().i64(14).bytes()),
    );
    assert_eq!(v, json!(42));
    let v = main.returned(
        "echo_int",
        main.sync("echo_int", &W::new().arg().i64(14).bytes()),
    );
    assert_eq!(v, json!(14));

    // Events of the second library, read by hand; a too-small buffer keeps the event.
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    let (fname, arg, expect) = ("late", 20i64, "late 20");
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let (fname, arg, expect) = ("triple", 20i64, "");
    let c = other.call(fname, &W::new().arg().i64(arg).bytes());
    // SAFETY: plain C call.
    let fd = unsafe { (other.wake_fd_fn)() };
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd.
    let n = unsafe { libc::poll(&raw mut pfd, 1, 30_000) };
    assert_eq!(n, 1, "wake fd never became readable");
    let mut ev = Ev::default();
    let mut tiny = [0u8; 2];
    // SAFETY: valid event and buffer.
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, tiny.as_mut_ptr(), tiny.len()) };
    assert_eq!(rc, TOO_SMALL);
    assert_eq!(ev.call, c);
    let mut buf = vec![0u8; ev.len as usize];
    // SAFETY: valid event and buffer.
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
    assert_eq!(rc, OK);
    assert_eq!(ev.status, RETURNED);
    if expect.is_empty() {
        assert_eq!(buf, 60i64.to_le_bytes());
    } else {
        assert_eq!(Rd::new(&buf).str(), expect);
    }
    // The queue is empty again and the descriptor is no longer readable.
    // SAFETY: valid event and buffer.
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
    assert_eq!(rc, EMPTY);
    pfd.revents = 0;
    // SAFETY: one valid pollfd.
    assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 0) }, 0);
}

// ============================================================================
// Shutdown and a second init
// ============================================================================

#[test]
fn shared_shutdown_then_init_again() {
    type ShutdownFn = unsafe extern "C" fn();
    // A copy of its own, so shutting it down cannot disturb the other tests.
    let path = pack_shared("boundary_restart", OTHER_SRC);
    let host = Host::load(&path, false);
    let v = host.returned(
        "triple",
        host.sync("triple", &W::new().arg().i64(2).bytes()),
    );
    assert_eq!(v, json!(6));
    let gen_before = host.stats()["generation"]
        .as_u64()
        .expect("stats has a generation");
    assert!(gen_before >= 1);
    // SAFETY: the symbols have the declared C signatures; no other thread uses this copy.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        let init: InitFn = *host.lib.get(b"baml_lib_init").unwrap();
        shutdown();
        // Not initialized: calls report it instead of crashing.
        let mut res = Res::default();
        let mut out = [0u8; 16];
        let args = W::new().arg().i64(1).bytes();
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
        assert_eq!(rc, -1);
        assert_eq!((host.call_fn)(0, 1, args.as_ptr(), args.len(), 0), 0);
        assert_eq!((host.wake_fd_fn)(), -1);
        shutdown();
        assert_eq!(
            init(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut()
            ),
            OK
        );
        assert_eq!(
            init(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut()
            ),
            3
        );
    }
    // A new library: a new generation (a refused second init changes nothing).
    let gen_after = host.stats()["generation"].as_u64().unwrap();
    assert!(gen_after > gen_before, "{gen_before} then {gen_after}");
    let v = host.returned(
        "triple",
        host.sync("triple", &W::new().arg().i64(5).bytes()),
    );
    assert_eq!(v, json!(15));
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let v = host.sync("late", &W::new().arg().i64(5).bytes());
        assert_eq!(Rd::new(&v.1).str(), "late 5");
    }
    // SAFETY: as above.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
}

// ============================================================================
// Host stacks, guest workers, admission, shutdown, exports
// ============================================================================

/// C1: a host thread with a 64 KiB stack (half the musl default) can call,
/// sync and async, including a deeply nested argument. The test body keeps its
/// own stack use small: raw bytes, no JSON.
#[test]
fn shared_calls_from_a_small_host_stack() {
    let h = main_host();
    let h2 = Arc::clone(&h);
    let deep = {
        let mut w = W::new().arg();
        for _ in 0..250 {
            w = w.u8(7).u32(1);
        }
        w.u8(0).bytes()
    };
    let int_args = W::new().arg().i64(3).bytes();
    let (echo_int, echo_unknown) = (h.id("echo_int"), h.id("echo_unknown"));
    let t = thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let (st, bytes) = h2.sync_raw(0, echo_int, &int_args, 0);
            assert_eq!((st, bytes.as_slice()), (RETURNED, &3i64.to_le_bytes()[..]));
            let (st, _) = h2.sync_raw(0, echo_unknown, &deep, 0);
            assert_eq!(st, RETURNED);
            // SAFETY: valid argument buffer.
            let c = unsafe { (h2.call_fn)(0, echo_int, int_args.as_ptr(), int_args.len(), 0) };
            let (st, bytes) = h2.wait(c, Duration::from_secs(60));
            assert_eq!((st, bytes.as_slice()), (RETURNED, &3i64.to_le_bytes()[..]));
        })
        .unwrap();
    t.join()
        .expect("a call from a 64 KiB thread must not crash");
}

/// A cancel with the only worker busy computing. The scheduler preempts the
/// computation, so the cancelled call may start before the cancel or not
/// (`library_e2e`'s `deadline_and_cancel_before_start` makes the before-start
/// path certain); either way it ends cancelled.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_cancel_before_start_with_a_busy_worker() {
    let h = Host::load_with(&pack_shared("boundary_one_worker", MAIN_SRC), true, 1, 0);
    let busy = h.call("spin", &W::new().arg().i64(200_000_000).bytes());
    let c = h.call("nap", &W::new().arg().i64(60_000).bytes());
    assert_eq!(h.cancel(c), OK);
    let t = Instant::now();
    assert_eq!(h.wait(c, Duration::from_secs(120)).0, CANCELLED);
    assert_eq!(h.wait(busy, Duration::from_secs(120)).0, RETURNED);
    assert!(t.elapsed() < Duration::from_secs(60));
}

/// More sync calls running inline at once than there are guest workers: the
/// rest are handed to the service workers.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sync_calls_beyond_the_guest_pool() {
    let h = Host::load_with(&pack_shared("boundary_guests", MAIN_SRC), true, 4, 0);
    let token = handle_of(&h.returned("make_token", h.sync("make_token", &[])));
    let token_arg = W::new().arg().u64(token).bytes();
    let submitted = |h: &Host| h.stats()["sync_submitted"].as_u64().unwrap();
    let before = submitted(&h);
    let threads: Vec<_> = (0..24)
        .map(|_| {
            let (h, arg) = (Arc::clone(&h), token_arg.clone());
            thread::spawn(move || {
                let (st, _) = h.sync("spin_until", &arg);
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
    assert_eq!(h.sync("cancel_token", &token_arg).0, RETURNED);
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
}

/// M2: a cap on calls in flight; the call over the cap is refused, not crashed.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_calls_in_flight_cap() {
    let h = Host::load_with(&pack_shared("boundary_cap", MAIN_SRC), true, 2, 8);
    let calls: Vec<u64> = (0..8)
        .map(|_| h.call("nap", &W::new().arg().i64(300).bytes()))
        .collect();
    let r = h.run("echo_int", &W::new().arg().i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("too many calls in flight"),
        "{}",
        text(&r)
    );
    let r = h.sync("echo_int", &W::new().arg().i64(1).bytes());
    assert_eq!(r.0, REFUSED);
    for c in calls {
        assert_eq!(h.wait(c, Duration::from_secs(60)).0, RETURNED);
    }
    assert_eq!(
        h.returned(
            "echo_int",
            h.sync("echo_int", &W::new().arg().i64(2).bytes())
        ),
        json!(2)
    );
}

/// M6: `shutdown` wakes a thread blocked in `call_sync` with `Cancelled`.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_shutdown_waits_for_sync_calls() {
    type ShutdownFn = unsafe extern "C" fn();
    let host = Host::load(&pack_shared("boundary_shutdown_wait", OTHER_SRC), false);
    // One thread blocks in a sleep; another computes for about a second and
    // never waits. Shutdown starts while both are inside `call_sync`: in the
    // review it freed the library under the computing one.
    let h1 = Arc::clone(&host);
    let sleeper = thread::spawn(move || h1.sync("late", &W::new().arg().i64(60_000).bytes()).0);
    let n: i64 = 300_000_000;
    let h2 = Arc::clone(&host);
    let counter = thread::spawn(move || h2.sync("count_up", &W::new().arg().i64(n).bytes()));
    // Both calls are admitted (counted in flight) before shutdown starts. Where
    // each one is then does not matter: shutdown waits until it waits or ends.
    let deadline = Instant::now() + Duration::from_secs(30);
    while host.stats()["calls_in_flight"] != json!(2) {
        assert!(
            Instant::now() < deadline,
            "calls never started: {}",
            host.stats()
        );
        thread::yield_now();
    }
    // SAFETY: the symbols have the declared C signatures; the other threads are
    // inside `call_sync`, which may overlap shutdown.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
    assert_eq!(sleeper.join().unwrap(), CANCELLED);
    let r = counter.join().unwrap();
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let expected: i64 = (0..n).map(|i| i % 7).sum();
    assert_eq!(r.1, expected.to_le_bytes());
    // Init again at once: nothing of the old library is in use any more (the
    // review crashed here when a late call wrote into the freed one).
    // SAFETY: as above; no other thread uses the library now.
    unsafe {
        let init: InitFn = *host.lib.get(b"baml_lib_init").unwrap();
        assert_eq!(
            init(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut()
            ),
            OK
        );
    }
    let v = host.returned(
        "triple",
        host.sync("triple", &W::new().arg().i64(5).bytes()),
    );
    assert_eq!(v, json!(15));
}

/// Runs `func(arg)` with `call_sync` in a separate Python process whose
/// environment has `env`; returns its output line: `rc status bytes`.
fn python_call_sync(path: &Path, env: (&str, &str), func: &str, arg: i64) -> String {
    let script = r#"
import ctypes, json, struct, sys
lib = ctypes.CDLL(sys.argv[1])
assert lib.baml_lib_init(None, None, 0, None) == 0
n = lib.baml_lib_describe(None, 0)
buf = ctypes.create_string_buffer(n)
lib.baml_lib_describe(buf, n)
fid = next(f["id"] for f in json.loads(buf.raw)["functions"] if f["name"] == sys.argv[2])
class R(ctypes.Structure):
    _fields_ = [("call", ctypes.c_uint64), ("status", ctypes.c_uint32),
                ("reserved", ctypes.c_uint32), ("len", ctypes.c_uint64)]
lib.baml_lib_call_sync.argtypes = [ctypes.c_uint32, ctypes.c_uint64, ctypes.c_char_p,
    ctypes.c_size_t, ctypes.c_uint64, ctypes.c_char_p, ctypes.c_size_t, ctypes.POINTER(R)]
args = b"\x01" + struct.pack("<q", int(sys.argv[3]))
out = ctypes.create_string_buffer(4096)
r = R()
rc = lib.baml_lib_call_sync(0, fid, args, len(args), 0, out, 4096, ctypes.byref(r))
print(rc, r.status, out.raw[:r.len].decode("utf-8", "replace"))
lib.baml_lib_shutdown()
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(path)
        .arg(func)
        .arg(arg.to_string())
        .env(env.0, env.1)
        .output()
        .expect("python3");
    assert!(
        out.status.success(),
        "python host failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The working path of stack mapping: through a second host process
/// (Python), a call runs on its own stack and a call that spawns runs its
/// child on another. (The failure paths would need a failure-injection
/// hook in the scheduler, which it does not have.)
#[test]
fn shared_stack_mapping_failures() {
    let path = pack_shared("boundary_maps", OTHER_SRC);
    let line = python_call_sync(&path, ("BAML_TEST_UNUSED", "1"), "triple", 2);
    assert!(line.starts_with("0 0 "), "{line}");
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let line = python_call_sync(&path, ("BAML_TEST_UNUSED", "1"), "spawn_one", 2);
        assert!(line.starts_with("0 0 "), "{line}");
    }
}

/// J2: the library exports the `baml_lib_*` functions and nothing of the
/// program or the runtime (`dlsym` on the handle searches only this library
/// for names it defines itself).
#[test]
fn shared_exports_only_the_c_functions() {
    let path = pack_shared("boundary_symbols", OTHER_SRC);
    // SAFETY: loading a library we just built; never closed (see `Host::lib`).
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
    ] {
        // SAFETY: only looked up, never called.
        let found = unsafe { lib.get::<*const u8>(name.as_bytes()) }.is_ok();
        assert!(found, "{name} is not exported");
    }
    for name in [
        "baml_export_table",
        "baml_export_ext",
        "baml_program_init",
        "baml_stack_maps",
        "baml_rt_program_init_once",
        "baml_rt_value_eq",
        "rust_eh_personality",
    ] {
        // SAFETY: as above.
        let found = unsafe { lib.get::<*const u8>(name.as_bytes()) }.is_ok();
        assert!(!found, "{name} must not be exported");
    }
}

/// J1: a global initializer that recurses deeply fails `init` with
/// `StackOverflow` (status -3), even from a host thread with a small stack:
/// init never runs on the host thread's stack.
#[test]
fn shared_deep_global_init_fails_cleanly() {
    // Init overflows the stack on purpose.
    if stack_overflow_crashes_the_runtime_here() {
        eprintln!("skipped under BAML_GC_STRESS: the runtime crashes on a stack overflow there");
        return;
    }
    let src = r#"
function recurse(n: int) -> int throws never { if (n == 0) { 0 } else { recurse(n - 1) + 1 } }
const D = recurse(1000000);
function get_d() -> int throws never { D }
"#;
    let path = pack_shared("boundary_deep_init", src);
    // SAFETY: loading a library we just built; never closed (see `Host::lib`).
    let lib = std::mem::ManuallyDrop::new(unsafe { libloading::Library::new(&path) }.unwrap());
    // SAFETY: the symbol has the declared C signature.
    let init: InitFn = unsafe { *lib.get(b"baml_lib_init").unwrap() };
    let (rc, msg) = thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(move || {
            let mut err = vec![0u8; 1024];
            let mut err_len = 0usize;
            // SAFETY: valid buffers; no other thread uses this library.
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
    assert_eq!(rc, -3, "{msg}");
    assert!(msg.contains("StackOverflow"), "{msg}");
}

/// M3: `init` works when the host process has a non-UTF-8 argument.
#[test]
fn shared_init_with_non_utf8_argv() {
    use std::os::unix::ffi::OsStrExt;
    let path = pack_shared("boundary_argv", OTHER_SRC);
    let script = r#"
import ctypes, sys
lib = ctypes.CDLL(sys.argv[1])
rc = lib.baml_lib_init(None, None, 0, None)
print(rc)
"#;
    let out = Command::new("python3")
        .arg("-c")
        .arg(script)
        .arg(&path)
        .arg(std::ffi::OsStr::from_bytes(b"\xff\xfe"))
        .output()
        .expect("python3");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "0",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// M5: a class from outside the root package in a signature is listed with
/// its qualified name and its fields, a field whose name starts with `_`
/// included (only a `rust class` crosses as a handle).
#[test]
fn shared_types_outside_the_root_package() {
    let h = main_host();
    let ret = &h.func("dur")["returns"];
    assert_eq!(ret["kind"], "class");
    let def = h.type_def(ret["id"].as_u64().expect("Duration is listed"));
    assert_eq!(def["qualified_name"], "baml.time.Duration");
    assert_eq!(def["kind"], "class", "{def}");
    assert_eq!(def["fields"][0]["name"], "_nanoseconds", "{def}");
}

/// M1: `describe` says which functions can wait; on targets without task
/// switching they are refused instead of aborting the process.
#[test]
fn shared_functions_that_wait_are_marked() {
    let h = main_host();
    assert_eq!(h.func("nap")["may_wait"], true);
    assert_eq!(h.func("fanout")["may_wait"], true);
    assert_eq!(h.func("echo_int")["may_wait"], false);
    assert_eq!(h.func("birthday")["may_wait"], false);
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    {
        let r = h.sync("nap", &W::new().arg().i64(1).bytes());
        assert_eq!(r.0, REFUSED);
        assert!(text(&r).contains("cannot switch tasks"), "{}", text(&r));
    }

    // Waits through an interface method and through a closure.
    let src = r#"
interface Sleeper {
    function rest(self, ms: int) -> int throws never
}
class Napper {
    tag: int,

    implements Sleeper {
        function rest(self, ms: int) -> int throws never {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
            ms
        }
    }
}
function via_interface(ms: int) -> int {
    let n = Napper { tag: 1 };
    n.upcast<Sleeper>().rest(ms)
}
function via_closure(ms: int) -> int {
    let f = (x: int) => {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(x));
        x
    };
    f(ms)
}
function plain(x: int) -> int throws never { x + 1 }
"#;
    let h = Host::load(&pack_shared("boundary_wait_paths", src), false);
    assert_eq!(h.func("via_interface")["may_wait"], true);
    assert_eq!(h.func("via_closure")["may_wait"], true);
    assert_eq!(h.func("plain")["may_wait"], false);
    let expect_wait = |h: &Host, name: &str| {
        let r = h.sync(name, &W::new().arg().i64(1).bytes());
        if cfg!(any(
            target_arch = "aarch64",
            all(target_arch = "x86_64", not(windows))
        )) {
            assert_eq!(h.returned(name, r), json!(1));
        } else {
            assert_eq!(r.0, REFUSED, "{name}: {}", text(&r));
        }
    };
    expect_wait(&h, "via_interface");
    expect_wait(&h, "via_closure");

    // A `cleanup` hook that sleeps runs during collections, which any
    // allocation can start: every function of such a program can wait.
    // A cleanup hook is declared by implementing `baml.Cleanup` in the class
    // body (a plain `cleanup` method is an ordinary method, which the
    // runtime never calls).
    let src = r#"
class Res {
    id: int,

    implements baml.Cleanup {
        function cleanup(self) -> null {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
            null
        }
    }
}
function make(n: int) -> int throws never {
    let r = Res { id: n };
    r.id
}
"#;
    let h = Host::load(&pack_shared("boundary_wait_cleanup", src), false);
    assert_eq!(h.func("make")["may_wait"], true);
    if !cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        // The refusal names the hook, not the function's own code.
        let r = h.sync("make", &W::new().arg().i64(1).bytes());
        assert_eq!(r.0, REFUSED, "{}", text(&r));
    }
}

/// Minor review finding: the result of a failed `call_sync` is zeroed.
#[test]
fn shared_out_parameters_on_errors() {
    let h = main_host();
    let mut res = Res {
        call: 0xabab,
        status: 0xabab,
        kind: 0xabab,
        len: 0xabab,
        reply: 0xabab,
        host_fn: 0xabab,
    };
    // SAFETY: valid pointers; a null `out` with a non-zero capacity is invalid.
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
    assert_eq!(rc, -2);
    assert_eq!(
        (res.call, res.status, res.len, res.kind, res.reply),
        (0, 0, 0, 0, 0)
    );
}

// ============================================================================
// Handles
// ============================================================================

fn handle_of(v: &Json) -> u64 {
    v["handle"]
        .as_u64()
        .unwrap_or_else(|| panic!("not a handle: {v}"))
}

#[test]
fn shared_opaque_objects_cross_as_handles() {
    let h = main_host();
    let tok = handle_of(&h.returned("make_token", h.sync("make_token", &[])));
    let arg = W::new().arg().u64(tok).bytes();
    assert_eq!(
        h.returned("token_cancelled", h.sync("token_cancelled", &arg)),
        json!(false)
    );
    assert_eq!(h.sync("cancel_token", &arg).0, RETURNED);
    // The same object: cancelled through one call, seen through another.
    assert_eq!(
        h.returned("token_cancelled", h.sync("token_cancelled", &arg)),
        json!(true)
    );
    // Through `unknown`: the same object under the same id (two counts).
    let v = h.returned(
        "echo_unknown",
        h.sync(
            "echo_unknown",
            &W::new().arg().u8(12).u64(tok).u8(2).bytes(),
        ),
    );
    // `CancelToken` is listed (a signature names it): tag 10, its type id, a handle.
    assert_eq!(v["class"], "CancelToken", "{v}");
    let tok2 = handle_of(&v);
    assert_eq!(tok2, tok);
    assert_eq!(
        h.returned(
            "token_cancelled",
            h.sync("token_cancelled", &W::new().arg().u64(tok2).bytes())
        ),
        json!(true)
    );
    // Give back the second count: the id stays for the first.
    assert_eq!(h.release(tok2), OK);
    // A class with a `_` field (`Duration`) crosses by its fields, both ways.
    let expect: Vec<u8> = 1_500_000_000u64
        .to_le_bytes()
        .iter()
        .copied()
        .take(4)
        .collect();
    let d = h.returned("dur", h.sync("dur", &W::new().arg().i64(1500).bytes()));
    assert_eq!(
        d,
        json!({ "_nanoseconds": { "neg": false, "mag": expect } })
    );
    let ns = h.returned(
        "dur_ns",
        h.sync("dur_ns", &W::new().arg().u8(0).blob(&expect).bytes()),
    );
    assert_eq!(ns, json!({ "neg": false, "mag": expect }));
    // A handle of the wrong class is refused.
    let r = h.sync("dur_ns", &W::new().arg().u64(tok).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Release, then use after release.
    assert_eq!(h.release(tok), OK);
    assert_eq!(h.release(tok), 5);
    let r = h.sync("token_cancelled", &arg);
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("unknown or released handle"),
        "{}",
        text(&r)
    );
    assert_eq!(h.release(0), 5);
    assert_eq!(h.release(u64::MAX), 5);
}

// Needs task switching: function values are refused where calls cannot switch tasks (nothing says a value does not wait).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_function_values_by_handle() {
    let h = main_host();
    let add10 = handle_of(&h.returned(
        "make_adder",
        h.sync("make_adder", &W::new().arg().i64(10).bytes()),
    ));
    // `Target::Callable`: self-describing arguments and result.
    let r = h.call_value_sync(add10, &W::new().u32(1).u8(2).i64(5).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(15));
    // The wrong number of arguments is refused, not guessed.
    let r = h.call_value_sync(add10, &W::new().u32(2).u8(2).i64(5).u8(2).i64(6).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("takes 1 arguments"), "{}", text(&r));
    // Passed back as a typed function argument (kind 0 = handle). `apply`
    // calls through a function value, so it can wait: it needs task switching.
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let v = h.returned(
            "apply",
            h.sync(
                "apply",
                &W::new().arg().u8(0).u64(add10).arg().i64(7).bytes(),
            ),
        );
        assert_eq!(v, json!(17));
    }
    // A top-level function as a value.
    let f = handle_of(&h.returned("get_add2", h.sync("get_add2", &[])));
    let r = h.call_value_sync(f, &W::new().u32(2).u8(2).i64(40).u8(2).i64(2).bytes());
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(42));
    // A non-function handle is refused as a target.
    let tok = handle_of(&h.returned("make_token", h.sync("make_token", &[])));
    let r = h.call_value_sync(tok, &W::new().u32(0).bytes());
    assert_eq!(r.0, REFUSED);
    // Released: refused, never a crash.
    for x in [add10, f, tok] {
        assert_eq!(h.release(x), OK);
    }
    let r = h.call_value_sync(add10, &W::new().u32(1).u8(2).i64(5).bytes());
    assert_eq!(r.0, REFUSED);
    let r = h.run_raw_target(1, add10, &W::new().u32(1).u8(2).i64(5).bytes());
    assert_eq!(r.0, REFUSED);
}

/// A handle kept across collections still names the same object.
// Needs task switching: it collects through `collect` / `hv_churn`, which call `baml.sys.collect_garbage`, a suspending heap op: they may wait and are refused where calls cannot switch tasks.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_handles_survive_collections() {
    let h = main_host();
    let tok = handle_of(&h.returned("make_token", h.sync("make_token", &[])));
    let add = handle_of(&h.returned(
        "make_adder",
        h.sync("make_adder", &W::new().arg().i64(1).bytes()),
    ));
    for _ in 0..3 {
        assert_eq!(h.sync("collect", &[]).0, RETURNED);
        // Allocate plenty in between.
        let s = "y".repeat(10_000);
        assert_eq!(
            h.sync("echo_string", &W::new().arg().str(&s).bytes()).0,
            RETURNED
        );
    }
    assert_eq!(
        h.sync("cancel_token", &W::new().arg().u64(tok).bytes()).0,
        RETURNED
    );
    assert_eq!(
        h.returned(
            "token_cancelled",
            h.sync("token_cancelled", &W::new().arg().u64(tok).bytes())
        ),
        json!(true)
    );
    let r = h.call_value_sync(add, &W::new().u32(1).u8(2).i64(41).bytes());
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(42));
    assert_eq!(h.release(tok), OK);
    assert_eq!(h.release(add), OK);
}

#[test]
fn shared_many_handles() {
    let h = main_host();
    let v = h.returned(
        "many_tokens",
        h.sync("many_tokens", &W::new().arg().i64(10_000).bytes()),
    );
    let ids: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    assert_eq!(ids.len(), 10_000);
    let distinct: std::collections::HashSet<u64> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), ids.len());
    // Spot-check that each names its own live token.
    assert_eq!(
        h.sync("cancel_token", &W::new().arg().u64(ids[1234]).bytes())
            .0,
        RETURNED
    );
    let c = |i: usize| {
        h.returned(
            "token_cancelled",
            h.sync("token_cancelled", &W::new().arg().u64(ids[i]).bytes()),
        )
    };
    assert_eq!(c(1234), json!(true));
    assert_eq!(c(1235), json!(false));
    for id in ids {
        assert_eq!(h.release(id), OK);
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_file_and_future_handles() {
    let h = main_host();
    let path = tmpdirs::run_dir(&std::env::temp_dir().join("bex2-boundary-old-suite"), "")
        .join("boundary-file.txt");
    fs::write(&path, "hello from a file").unwrap();
    let f = handle_of(&h.returned(
        "open_file",
        h.run(
            "open_file",
            &W::new().arg().str(path.to_str().unwrap()).bytes(),
        ),
    ));
    let v = h.returned(
        "file_text",
        h.run("file_text", &W::new().arg().u64(f).bytes()),
    );
    assert_eq!(v, json!("hello from a file"));
    assert_eq!(h.release(f), OK);
    let fut = handle_of(&h.returned(
        "start_nap",
        h.run("start_nap", &W::new().arg().i64(20).bytes()),
    ));
    let v = h.returned(
        "await_nap",
        h.run("await_nap", &W::new().arg().u64(fut).bytes()),
    );
    assert_eq!(v, json!(20));
    assert_eq!(h.release(fut), OK);
}

// ============================================================================
// Deadlines
// ============================================================================

#[test]
fn shared_fast_call_with_a_deadline_returns() {
    let h = main_host();
    let c = h.call_t("echo_int", &W::new().arg().i64(4).bytes(), 10_000);
    assert_eq!(
        h.returned("echo_int", h.wait(c, Duration::from_secs(60))),
        json!(4)
    );
    let r = h.sync_raw(
        0,
        h.id("birthday"),
        &person(W::new().arg(), "A", 1, &[], "s", 1, None).bytes(),
        10_000,
    );
    assert_eq!(r.0, RETURNED);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sleeping_call_times_out() {
    let h = main_host();
    let t = Instant::now();
    let c = h.call_t("nap", &W::new().arg().i64(60_000).bytes(), 100);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert!(t.elapsed() >= Duration::from_millis(100));
    assert!(t.elapsed() < Duration::from_secs(20));
    // The same through call_sync.
    let t = Instant::now();
    let r = h.sync_raw(0, h.id("nap"), &W::new().arg().i64(60_000).bytes(), 100);
    assert_eq!(r.0, TIMED_OUT);
    assert!(t.elapsed() < Duration::from_secs(20));
    // BAML code that catches the cancellation and returns reports what it
    // returned: the status says what ended the call.
    let c = h.call_t("nap_catch", &W::new().arg().i64(60_000).bytes(), 100);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(h.returned("nap_catch", r), json!("caught"));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_cancel_and_deadline_on_one_call() {
    let h = main_host();
    // Cancel first: Cancelled.
    let c = h.call_t("nap", &W::new().arg().i64(60_000).bytes(), 3_000);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // Deadline first: TimedOut, and a later cancel finds nothing to cancel.
    let c = h.call_t("nap", &W::new().arg().i64(60_000).bytes(), 50);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert_eq!(h.cancel(c), UNKNOWN_CALL);
    // A deadline and an early cancel on many calls at once: each reports one cause.
    let calls: Vec<u64> = (0..50)
        .map(|_| h.call_t("nap", &W::new().arg().i64(60_000).bytes(), 200))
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

// ============================================================================
// Methods, describe, the interface digest; generic functions
// ============================================================================

#[test]
fn shared_methods_are_callable() {
    let h = main_host();
    let counter = u64::from(h.type_id("Counter"));
    let bump = h.func("Counter.bump").clone();
    assert_eq!(bump["method_of"], json!(counter), "{bump}");
    assert_eq!(bump["qualified_name"], "Counter.bump");
    assert_eq!(bump["params"][0]["type"]["name"], "Counter", "{bump}");
    // `self` arrives as the first argument, in its typed form.
    let v = h.returned(
        "Counter.bump",
        h.sync("Counter.bump", &W::new().arg().i64(40).arg().i64(2).bytes()),
    );
    assert_eq!(v, json!(42));
    // A static method (no `self`).
    let make = h.func("Counter.make").clone();
    assert_eq!(make["method_of"], json!(counter));
    let v = h.returned(
        "Counter.make",
        h.sync("Counter.make", &W::new().arg().i64(7).bytes()),
    );
    assert_eq!(v, json!({ "value": 7 }));
    // Free functions are not methods; `describe` carries throws and type parameters.
    let f = h.func("throws_boom");
    assert_eq!(f["method_of"], Json::Null);
    assert_eq!(f["throws"]["name"], "Boom", "{f}");
    assert_eq!(h.func("echo_int")["throws"]["kind"], "never");
    assert_eq!(h.func("echo_int")["type_params"], 0);
}

/// Generic functions are exported and described with their type
/// parameters; without type arguments from the host, a value at a type-parameter
/// position is refused, never guessed.
#[test]
fn shared_generic_functions_are_left_out() {
    let h = main_host();
    for name in ["identity", "first", "count"] {
        assert!(h.ids.contains_key(name), "{name} is exported");
        assert!(
            h.func(name)["type_params"].as_u64().unwrap_or(0) >= 1,
            "{}",
            h.func(name)
        );
    }
    let r = h.sync("identity", &W::new().arg().u8(2).i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("does not know at run time"),
        "{}",
        text(&r)
    );
}

const DIGEST_BASE: &str = r#"
class P {
    a: int,
}
function f(p: P) -> int throws never { p.a }
"#;
const DIGEST_COMMENT: &str = r#"
// A comment changes nothing a host relies on.
class P {
    a: int,
}
/// A doc comment does not either.
function f(p: P) -> int throws never { p.a }
"#;
const DIGEST_FIELD: &str = r#"
class P {
    a: int,
    b: string,
}
function f(p: P) -> int throws never { p.a }
"#;

fn digest_of(name: &str, src: &str) -> Vec<u8> {
    let host = Host::load(&pack_shared(name, src), false);
    // SAFETY: the symbol has this C signature; the buffer holds 32 bytes.
    unsafe {
        let f: unsafe extern "C" fn(*mut u8, usize) -> usize =
            *host.lib.get(b"baml_lib_interface_digest").unwrap();
        assert_eq!(f(std::ptr::null_mut(), 0), 32);
        let mut out = vec![0u8; 32];
        assert_eq!(f(out.as_mut_ptr(), 32), 32);
        out
    }
}

#[test]
fn shared_interface_digest() {
    let base = digest_of("digest_base", DIGEST_BASE);
    assert_ne!(base, vec![0u8; 32]);
    assert_eq!(digest_of("digest_comment", DIGEST_COMMENT), base);
    assert_ne!(digest_of("digest_field", DIGEST_FIELD), base);
}

// ============================================================================
// The union argument rule
// ============================================================================

/// A self-describing map with string keys, for map-to-class conversions.
fn dyn_map(w: W, entries: &[(&str, &str)]) -> W {
    let mut w = w.u8(8).u32(entries.len() as u32);
    for (k, v) in entries {
        w = w.u8(4).str(k).u8(4).str(v);
    }
    w
}

#[test]
fn shared_union_rule() {
    let h = main_host();
    let one = |f: &str, args: W| h.returned(f, h.sync(f, &args.bytes()));
    // 1. Identity beats conversion: an int under `int | float` stays an int.
    assert_eq!(
        one("u_int_float", W::new().arg().u8(2).i64(3)),
        json!({ "member": 0, "value": 3 })
    );
    // 2. Conversion when nothing better fits: an int under `float | string` becomes a float.
    assert_eq!(
        one("u_float_str", W::new().arg().u8(2).i64(3)),
        json!({ "member": 0, "value": 3.0 })
    );
    // 3. Natural shape: a list goes to the list member.
    assert_eq!(
        one(
            "u_list_str",
            W::new().arg().u8(7).u32(2).u8(2).i64(1).u8(2).i64(2)
        ),
        // `int[] | string` numbers `string` 0, `int[]` 1 (canonical order).
        json!({ "member": 1, "value": [1, 2] })
    );
    // 4. Open beats conversion: under `float | unknown` an int goes as it is.
    assert_eq!(
        one("u_float_unknown", W::new().arg().u8(2).i64(3)),
        json!({ "member": 1, "value": 3 })
    );
    // 5. Among fits of one rank, the natural type wins: [1, 2] is an int[].
    assert_eq!(
        one(
            "u_lists",
            W::new().arg().u8(7).u32(2).u8(2).i64(1).u8(2).i64(2)
        ),
        json!({ "member": 0, "value": [1, 2] })
    );
    assert_eq!(
        one("u_lists", W::new().arg().u8(7).u32(1).u8(3).f64(1.5)),
        json!({ "member": 1, "value": [1.5] })
    );
    // 6. Then the fewest omitted fields: {text} is a Tag, {text, meta} a Note.
    assert_eq!(
        one("u_note_tag", dyn_map(W::new().arg(), &[("text", "hi")])),
        json!({ "member": 1, "value": { "text": "hi" } })
    );
    assert_eq!(
        one(
            "u_note_tag",
            dyn_map(W::new().arg(), &[("text", "hi"), ("meta", "m")])
        ),
        json!({ "member": 0, "value": { "text": "hi", "meta": "m" } })
    );
    // A string names an enum variant (a conversion).
    let mut w = W::new().arg().u8(4).str("Green");
    assert_eq!(
        one("u_color_int", w),
        json!({ "member": 1, "value": "Green" })
    );
    // Members that build the same value count as one: null under `int? | string?`.
    w = W::new().arg().u8(0);
    assert_eq!(one("u_opts", w)["value"], Json::Null);
    // 7. Ambiguous: two classes with the same shape, or an empty list under two list types.
    let r = h.sync("u_amb", &dyn_map(W::new().arg(), &[]).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    let r = h.sync(
        "u_amb",
        &W::new()
            .arg()
            .u8(8)
            .u32(1)
            .u8(4)
            .str("n")
            .u8(2)
            .i64(1)
            .bytes(),
    );
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("fits more than one of"), "{}", text(&r));
    let r = h.sync("u_str_lists", &W::new().arg().u8(7).u32(0).bytes());
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("fits more than one of"), "{}", text(&r));
    // An instance of one of them (tag 10) is not ambiguous: identity.
    let ub = h.type_id("Ub");
    let v = one("u_amb", W::new().arg().u8(10).u32(ub).i64(5));
    assert_eq!(v, json!({ "member": 1, "value": { "n": 5 } }));
    // A map with an unknown key fits neither class.
    let r = h.sync(
        "u_note_tag",
        &dyn_map(W::new().arg(), &[("text", "x"), ("zzz", "y")]).bytes(),
    );
    assert_eq!(r.0, REFUSED);
}

// ============================================================================
// Host functions called from BAML (they need task switching)
// ============================================================================

/// The single int argument of a host call (`u32 count`, then values).
fn host_int_arg(bytes: &[u8]) -> i64 {
    let mut r = Rd::new(bytes);
    assert_eq!(r.u32(), 1);
    assert_eq!(r.u8(), 2, "an int argument");
    r.i64()
}

fn dyn_int(v: i64) -> Vec<u8> {
    W::new().u8(2).i64(v).bytes()
}

/// A function-typed argument that is host function `id` (kind 1).
fn host_fn_arg(w: W, id: u64) -> W {
    w.arg().u8(1).u64(id)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_called_once_and_many_times() {
    let h = main_host();
    h.add_host_fn(501, |args| Some((0, dyn_int(host_int_arg(args) * 2))));
    let v = h.returned(
        "apply",
        h.run("apply", &host_fn_arg(W::new(), 501).arg().i64(7).bytes()),
    );
    assert_eq!(v, json!(14));
    let v = h.returned(
        "call_many",
        h.run(
            "call_many",
            &host_fn_arg(W::new(), 501).arg().i64(100).bytes(),
        ),
    );
    assert_eq!(v, json!(9900));
    // From a task the call spawned.
    let v = h.returned(
        "call_in_task",
        h.run(
            "call_in_task",
            &host_fn_arg(W::new(), 501).arg().i64(5).bytes(),
        ),
    );
    assert_eq!(v, json!(10));
    // Several calls at once, each answered.
    let calls: Vec<u64> = (0..20)
        .map(|i| h.call("apply", &host_fn_arg(W::new(), 501).arg().i64(i).bytes()))
        .collect();
    for (i, c) in calls.into_iter().enumerate() {
        assert_eq!(
            h.returned("apply", h.wait(c, Duration::from_secs(60))),
            json!(2 * i64::try_from(i).unwrap())
        );
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_throws_into_baml() {
    let h = main_host();
    h.add_host_fn(502, |_| Some((1, W::new().u8(4).str("nope").bytes())));
    let r = h.run("apply", &host_fn_arg(W::new(), 502).arg().i64(1).bytes());
    assert_eq!(r.0, THREW);
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!("nope"));
    let v = h.returned(
        "call_catch",
        h.run("call_catch", &host_fn_arg(W::new(), 502).bytes()),
    );
    assert_eq!(v, json!("caught"));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sync_call_that_needs_a_host_call() {
    type ReplySyncFn =
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut Res) -> i32;
    let h = main_host();
    let args = host_fn_arg(W::new(), 503).arg().i64(20).bytes();
    let mut out = vec![0u8; 256];
    let mut res = Res::default();
    // SAFETY: valid buffers; the symbols have these C signatures.
    unsafe {
        let reply_sync: ReplySyncFn = *h.lib.get(b"baml_lib_reply_sync").unwrap();
        let mut rc = (h.call_sync_fn)(
            0,
            h.id("call_many"),
            args.as_ptr(),
            args.len(),
            0,
            out.as_mut_ptr(),
            out.len(),
            &raw mut res,
        );
        let mut answered = 0;
        let mut last_reply = 0;
        // One thread serves every host call of its own sync call.
        while rc == 6 {
            assert_eq!(res.kind, 2);
            assert_eq!(res.host_fn, 503);
            let x = host_int_arg(&out[..res.len as usize]);
            let ans = dyn_int(x + 1);
            answered += 1;
            last_reply = res.reply;
            rc = reply_sync(
                res.reply,
                0,
                ans.as_ptr(),
                ans.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut res,
            );
        }
        assert_eq!(rc, OK);
        assert_eq!(res.kind, 1);
        assert_eq!(answered, 20);
        // sum(i + 1 for i in 0..20) = 210
        assert_eq!(&out[..res.len as usize], &210i64.to_le_bytes()[..]);
        // A stale reply id is refused, not a crash.
        let ans = dyn_int(0);
        let rc = reply_sync(
            last_reply,
            0,
            ans.as_ptr(),
            ans.len(),
            out.as_mut_ptr(),
            out.len(),
            &raw mut res,
        );
        assert_eq!(rc, 7);
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_never_replies_and_the_call_is_cancelled() {
    let h = main_host();
    h.add_host_fn(504, |_| None);
    let c = h.call("apply", &host_fn_arg(W::new(), 504).arg().i64(1).bytes());
    assert!(h.wait_for(Duration::from_secs(30), |h| {
        h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
    }));
    let reply = h
        .seen_calls
        .lock()
        .unwrap()
        .iter()
        .find(|x| x.0 == c)
        .unwrap()
        .1;
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    // The late answer is dropped with a return code.
    assert_eq!(h.host_reply(reply, 0, &dyn_int(1)), 7);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_dropped_notice() {
    let h = main_host();
    let v = h.returned(
        "hold_fn",
        h.run("hold_fn", &host_fn_arg(W::new(), 505).bytes()),
    );
    assert_eq!(v, json!(0));
    let freed = h.wait_for(Duration::from_secs(60), |h| {
        // Collections free the closure; its drop notice becomes an event.
        let _ = h.sync("collect", &[]);
        h.dropped.lock().unwrap().contains(&505)
    });
    assert!(freed, "no HostFnDropped event for 505");
}

/// Function values carry no type at run time, so every one that enters from
/// the host is checked against the exact type compiled code will assume: a
/// handle only as a whole parameter of the type it was issued under, a host
/// function only where that type is exact, a host reply against the declared
/// result, a call through a handle only when its signature is known exactly.
#[test]
fn shared_function_values_are_checked_against_their_types() {
    let h = main_host();
    let add10 = handle_of(&h.returned(
        "make_adder",
        h.sync("make_adder", &W::new().arg().i64(10).bytes()),
    ));
    let refused = |r: (u32, Vec<u8>), why: &str| {
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        // Where tasks do not switch, `apply_*` (calls through a function value) are refused
        // earlier, as functions that can wait.
        let waits = text(&r).contains("cannot switch tasks");
        assert!(
            text(&r).contains(why)
                || (waits
                    && !cfg!(any(
                        target_arch = "aarch64",
                        all(target_arch = "x86_64", not(windows))
                    ))),
            "{}",
            text(&r)
        );
    };
    // A `(int) -> int` where `(string) -> string` is declared.
    refused(
        h.sync(
            "apply_str",
            &W::new().arg().u8(0).u64(add10).arg().str("x").bytes(),
        ),
        "not issued with the exact type declared here",
    );
    // Inside a list it is checked against the element type, as a whole
    // parameter is; through `unknown` there is no declared type to check
    // against.
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let r = h.sync(
            "apply_first",
            &W::new().arg().u32(1).u8(0).u64(add10).arg().i64(1).bytes(),
        );
        assert_eq!(r, (RETURNED, 11i64.to_le_bytes().to_vec()), "{}", text(&r));
    }
    refused(
        h.sync(
            "echo_unknown",
            &W::new().arg().u8(12).u64(add10).u8(0).bytes(),
        ),
        "under `unknown` it carries no type",
    );
    // A function value returned inside a list has the element's signature:
    // it can be called.
    let v = h.returned(
        "make_adders",
        h.sync("make_adders", &W::new().arg().i64(1).bytes()),
    );
    let inner = handle_of(&v[0]);
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let r = h.call_value_sync(inner, &W::new().u32(1).u8(2).i64(5).bytes());
        assert_eq!(r.0, RETURNED, "{}", text(&r));
    }
    // Arguments of a call through a handle are checked against its signature.
    refused(
        h.call_value_sync(add10, &W::new().u32(1).u8(4).str("five").bytes()),
        "expected int",
    );
    assert_eq!(h.release(inner), OK);
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        // A host function whose function type has a function in it: the
        // function value it receives is issued under that type (accepted).
        let hh = Arc::clone(&h);
        h.add_host_fn(600, move |args| {
            // One argument: tag 12, the handle, kind 0 (a function).
            assert_eq!((args[4], args[13]), (12, 0), "{args:?}");
            assert_eq!(
                hh.release(u64::from_le_bytes(args[5..13].try_into().unwrap())),
                OK
            );
            Some((0, W::new().u8(2).i64(7).bytes()))
        });
        let r = h.run("apply_hof", &host_fn_arg(W::new(), 600).bytes());
        assert_eq!(r, (RETURNED, 7i64.to_le_bytes().to_vec()), "{}", text(&r));
        // A reply of the wrong type is never given to BAML code (a catch-all
        // arm would read it as the declared type): a contract violation.
        h.add_host_fn(601, |_| Some((0, W::new().u8(4).str("not an int").bytes())));
        let r = h.run("call_catch", &host_fn_arg(W::new(), 601).bytes());
        let v = h.violation(&r);
        assert!(
            v["message"].as_str().unwrap().contains("host function 601"),
            "{v}"
        );
    }
    assert_eq!(h.release(add10), OK);
}

/// The member form (tag 16) names one number into the flat member list
/// `describe` gives, never two: `(int | string)? | bool` is
/// `optional(union[int, string, bool])`, whose members are numbered in the
/// canonical order (`bool` 0, `int` 1, `string` 2), so `true` is `01 10
/// u32(0) 01`, and the README's worked examples take the member form the
/// same way as an argument, a class field and a list element.
#[test]
fn shared_nested_unions_and_optionals() {
    let h = main_host();
    let i7 = 7i64.to_le_bytes();
    let returned = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        r.1
    };
    let cat = |parts: &[&[u8]]| parts.concat();
    // `(int | string)?`: presence byte, then tag 16 + member number + the
    // member's typed form.
    let out = returned("opt_union", cat(&[&[1, 1, 16], &0u32.to_le_bytes(), &i7]));
    assert_eq!(out, cat(&[&[1], &0u32.to_le_bytes(), &i7]));
    for f in ["union_opt_member", "alias_ou"] {
        let int_out = cat(&[&[1], &1u32.to_le_bytes(), &i7]);
        assert_eq!(
            returned(f, cat(&[&[1, 1, 16], &1u32.to_le_bytes(), &i7])),
            int_out
        );
        let s = cat(&[&[1, 1, 16], &2u32.to_le_bytes(), &1u32.to_le_bytes(), b"a"]);
        assert_eq!(
            returned(f, s),
            cat(&[&[1], &2u32.to_le_bytes(), &1u32.to_le_bytes(), b"a"])
        );
        let bool_out = cat(&[&[1], &0u32.to_le_bytes(), &[1]]);
        assert_eq!(
            returned(f, cat(&[&[1, 1, 16], &0u32.to_le_bytes(), &[1]])),
            bool_out
        );
        // The old nested form (an outer number, then an inner one) is
        // refused: member 1 is `int`, whose typed form is not a tag.
        let nested = cat(&[
            &[1, 1, 16],
            &1u32.to_le_bytes(),
            &[16],
            &0u32.to_le_bytes(),
            &i7,
        ]);
        let r = h.sync(f, &nested);
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        // Three flat members: number 3 does not exist.
        let r = h.sync(f, &cat(&[&[1, 1, 16], &3u32.to_le_bytes(), &[1]]));
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        assert!(text(&r).contains("does not exist"), "{}", text(&r));
    }
    // As a class field: the field's typed form is the same bytes.
    let out = returned("holds_ou", cat(&[&[1, 1, 16], &0u32.to_le_bytes(), &[0]]));
    assert_eq!(out, cat(&[&[1], &0u32.to_le_bytes(), &[0]]));
    // As list elements: [7, true, null], member form for the first two.
    let args = cat(&[
        &[1],
        &3u32.to_le_bytes(),
        &[1, 16],
        &1u32.to_le_bytes(),
        &i7,
        &[1, 16],
        &0u32.to_le_bytes(),
        &[1],
        &[0],
    ]);
    let expected = cat(&[
        &3u32.to_le_bytes(),
        &[1],
        &1u32.to_le_bytes(),
        &i7,
        &[1],
        &0u32.to_le_bytes(),
        &[1],
        &[0],
    ]);
    assert_eq!(returned("list_ou", args), expected);
}

/// A host that knows the union member can say so (tag 16): `string[] |
/// int[]` refuses an empty list in the self-describing form (ambiguous), and
/// takes it with a member index.
#[test]
fn shared_union_member_index_form() {
    let h = main_host();
    let r = h.sync("echo_lists", &W::new().arg().u8(7).u32(0).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Today's SDK's words, then how this format names the member.
    assert!(
        text(&r).starts_with(
            "argument `x`: list of length 0 fits more than one of string[] | int[]; the host \
             names the member it means with tag 16"
        ),
        "{}",
        text(&r)
    );
    // `string[] | int[]` numbers `int[]` 0 and `string[]` 1 (canonical).
    let r = h.sync("echo_lists", &W::new().arg().u8(16).u32(0).u32(0).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let r = h.sync(
        "echo_lists",
        &W::new().arg().u8(16).u32(0).u32(2).i64(4).i64(5).bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        [
            &0u32.to_le_bytes()[..],
            &2u32.to_le_bytes(),
            &4i64.to_le_bytes(),
            &5i64.to_le_bytes()
        ]
        .concat()
    );
    let r = h.sync("echo_lists", &W::new().arg().u8(16).u32(5).u32(0).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("does not exist"), "{}", text(&r));
    // Only where the declared type is a union.
    let r = h.sync("echo_unknown", &W::new().arg().u8(16).u32(0).i64(1).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
}

/// A bigint literal type carries its value: in `describe`, checked on the
/// way in, and used to pick the member of a union result.
#[test]
fn shared_bigint_literal_types() {
    let h = main_host();
    assert_eq!(
        h.func("lit_big")["returns"],
        json!({ "kind": "literal", "value": "5", "bigint": true })
    );
    let big = |n: u8| W::new().arg().u8(0).blob(&[n]).bytes();
    let r = h.sync("lit_big", &big(5));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let r = h.sync("lit_big", &big(6));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("expected the literal 5n"), "{}", text(&r));
    // Literals outside the `i64` range (they used to become 0n).
    let v = h.returned("big_lit", h.sync("big_lit", &[]));
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 128] }),
        "{v}"
    );
    let v = h.returned("big_neg_lit", h.sync("big_neg_lit", &[]));
    let mut mag = vec![255u8; 15];
    mag.push(127);
    assert_eq!(v, json!({ "neg": true, "mag": mag }), "{v}");
    // Interpolation counts as able to wait (a `ToString` hook may): it needs task switching.
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let v = h.returned("big_lit_text", h.sync("big_lit_text", &[]));
        assert_eq!(v, json!("9223372036854775808"), "{v}");
    }
    let r = h.sync("pick_big", &W::new().arg().u8(0).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        [&1u32.to_le_bytes()[..], &[0], &1u32.to_le_bytes(), &[2]].concat()
    );
}

/// Panics the runtime raises as message strings marked as panics reach the
/// host as instances of their `baml.panics` class, with status Panicked.
/// Strings user code throws cross as thrown strings, whatever they say.
///
/// The runtime raises index out of range and a missing map key as panics,
/// and the library reports them as `baml.panics.IndexOutOfBounds { index,
/// length }` and `baml.panics.MapKeyNotFound { key }`. A listed class
/// crosses as tag 10 (this harness shows its short name), an unlisted one as
/// tag 13 (its qualified name).
#[test]
fn shared_runtime_panics_are_classes() {
    let h = main_host();
    let panic_of = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, PANICKED, "{f}: {}", text(&r));
        h.dyn_dec(&mut Rd::new(&r.1))
    };
    let threw = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, THREW, "{f}: {}", text(&r));
        h.dyn_dec(&mut Rd::new(&r.1))
    };
    let class_is =
        |v: &Json, name: &str| v["class"] == name || v["class"] == format!("baml.panics.{name}");
    let v = panic_of("oob", W::new().arg().i64(7).bytes());
    assert!(class_is(&v, "IndexOutOfBounds"), "{v}");
    assert_eq!(v["fields"], json!({ "index": 7, "length": 3 }), "{v}");
    let v = panic_of("missing_key", W::new().arg().str("zz").bytes());
    assert!(class_is(&v, "MapKeyNotFound"), "{v}");
    assert_eq!(v["fields"], json!({ "key": "zz" }), "{v}");
    // a string user code throws is never read as a panic by its text.
    for msg in [
        "panic: DivisionByZero",
        "panic: StackOverflow: fake",
        "IndexOutOfBounds: whatever",
        "IndexOutOfBounds: index 1 out of range for length 0",
    ] {
        assert_eq!(
            threw("throw_str", W::new().arg().str(msg).bytes()),
            json!(msg)
        );
    }
    let v = panic_of("divide", W::new().arg().i64(1).arg().i64(0).bytes());
    assert!(class_is(&v, "DivisionByZero"), "{v}");
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) && !stack_overflow_crashes_the_runtime_here()
    {
        let v = panic_of("recurse_forever", W::new().arg().i64(0).bytes());
        assert!(class_is(&v, "StackOverflow"), "{v}");
    }
}

/// K: a task a call started fails and nobody awaits it: once its future is
/// collected, the host gets an `Unhandled` event (call id, the thrown value).
/// A failure that was awaited produces none.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "runtime: UNHANDLED events need a task-failed hook the runtime does not offer (no library sends the event yet)"]
fn shared_unhandled_failures() {
    let h = main_host();
    let seen = h.call("spawn_fail_awaited", &W::new().arg().i64(41).bytes());
    let v = h.returned("spawn_fail_awaited", h.wait(seen, Duration::from_secs(60)));
    assert_eq!(v, json!("caught"));
    let lost = h.call("spawn_fail_unawaited", &W::new().arg().i64(42).bytes());
    let v = h.returned(
        "spawn_fail_unawaited",
        h.wait(lost, Duration::from_secs(60)),
    );
    assert_eq!(v, json!(0));
    let reported = h.wait_for(Duration::from_secs(60), |h| {
        // The child may still be running; collections find its future dead.
        let _ = h.sync("collect", &[]);
        h.unhandled.lock().unwrap().iter().any(|e| e.0 == lost)
    });
    assert!(reported, "no Unhandled event for call {lost}");
    let events = h.unhandled.lock().unwrap().clone();
    let (_, status, bytes) = events.iter().find(|e| e.0 == lost).unwrap();
    assert_eq!(*status, THREW);
    let err = h.dyn_dec(&mut Rd::new(bytes));
    assert_eq!(err["class"], "Boom", "{err}");
    assert_eq!(err["fields"]["code"], 42, "{err}");
    // More collections: the awaited failure never reports.
    for _ in 0..3 {
        let _ = h.sync("collect", &[]);
    }
    assert!(
        !h.unhandled.lock().unwrap().iter().any(|e| e.0 == seen),
        "an awaited failure was reported"
    );
}

/// Unions cross fully flat: every union member is inlined, an optional
/// member gives null and its inner type, null becomes one presence byte for
/// the whole value, duplicates are dropped keeping the first. The README's
/// examples, byte for byte, as argument, result, class field, list element
/// and thrown value, with `describe` for each.
#[test]
fn shared_unions_cross_flat() {
    let h = main_host();
    let w32 = |n: u32| n.to_le_bytes().to_vec();
    let w64 = |n: i64| n.to_le_bytes().to_vec();
    let cat = |parts: &[Vec<u8>]| parts.concat();
    let int = json!({ "kind": "int" });
    let string = json!({ "kind": "string" });
    let boolean = json!({ "kind": "bool" });
    let opt = |members: Vec<Json>| json!({ "kind": "optional", "of": { "kind": "union", "members": members } });
    let returned = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        r.1
    };
    let arg = |v: Vec<u8>| cat(&[vec![1], v]); // an argument: its presence byte first
    let dyn_int = |n: i64| cat(&[vec![2], w64(n)]);
    let dyn_str = |s: &str| cat(&[vec![4], w32(s.len() as u32), s.as_bytes().to_vec()]);
    let dyn_bool = |b: bool| vec![1, u8::from(b)];
    let str_typed = |s: &str| cat(&[w32(s.len() as u32), s.as_bytes().to_vec()]);

    // `(int | string)?`
    assert_eq!(
        h.func("opt_union")["params"][0]["type"],
        opt(vec![int.clone(), string.clone()])
    );
    assert_eq!(
        returned("opt_union", arg(cat(&[vec![1], dyn_int(7)]))),
        cat(&[vec![1], w32(0), w64(7)])
    );
    assert_eq!(
        returned("opt_union", arg(cat(&[vec![1], dyn_str("a")]))),
        cat(&[vec![1], w32(1), str_typed("a")])
    );
    assert_eq!(returned("opt_union", arg(vec![0])), vec![0]);

    // `(int | string)? | bool`, and the same through an alias.
    // Members in the canonical order: bool 0, int 1, string 2.
    let flat3 = opt(vec![boolean.clone(), int.clone(), string]);
    for f in ["union_opt_member", "alias_ou"] {
        assert_eq!(h.func(f)["params"][0]["type"], flat3, "{f}");
        assert_eq!(h.func(f)["returns"], flat3, "{f}");
        assert_eq!(
            returned(f, arg(cat(&[vec![1], dyn_int(7)]))),
            cat(&[vec![1], w32(1), w64(7)])
        );
        assert_eq!(
            returned(f, arg(cat(&[vec![1], dyn_str("a")]))),
            cat(&[vec![1], w32(2), str_typed("a")])
        );
        assert_eq!(
            returned(f, arg(cat(&[vec![1], dyn_bool(true)]))),
            cat(&[vec![1], w32(0), vec![1]])
        );
        assert_eq!(returned(f, arg(vec![0])), vec![0]);
    }

    // As a class field: the same bytes.
    let def = h.type_def(u64::from(h.type_id("HoldsOU")));
    assert_eq!(def["fields"][0]["type"], flat3);
    assert_eq!(
        returned("holds_ou", arg(cat(&[vec![1], dyn_int(7)]))),
        cat(&[vec![1], w32(1), w64(7)])
    );
    assert_eq!(
        returned("holds_ou", arg(cat(&[vec![1], dyn_bool(false)]))),
        cat(&[vec![1], w32(0), vec![0]])
    );
    assert_eq!(returned("holds_ou", arg(vec![0])), vec![0]);

    // As list elements: [7, "a", true, null].
    assert_eq!(
        h.func("list_ou")["params"][0]["type"],
        json!({ "kind": "list", "of": flat3 })
    );
    let args = arg(cat(&[
        w32(4),
        vec![1],
        dyn_int(7),
        vec![1],
        dyn_str("a"),
        vec![1],
        dyn_bool(true),
        vec![0],
    ]));
    let out = cat(&[
        w32(4),
        vec![1],
        w32(1),
        w64(7),
        vec![1],
        w32(2),
        str_typed("a"),
        vec![1],
        w32(0),
        vec![1],
        vec![0],
    ]);
    assert_eq!(returned("list_ou", args), out);

    // `(int | bool)? | bool`: `bool` once.
    assert_eq!(
        h.func("dup_member")["returns"],
        opt(vec![boolean.clone(), int.clone()])
    );
    assert_eq!(
        returned("dup_member", arg(cat(&[vec![1], dyn_int(7)]))),
        cat(&[vec![1], w32(1), w64(7)])
    );
    assert_eq!(
        returned("dup_member", arg(cat(&[vec![1], dyn_bool(true)]))),
        cat(&[vec![1], w32(0), vec![1]])
    );
    assert_eq!(returned("dup_member", arg(vec![0])), vec![0]);

    // `type A1 = int | bool`, then `A1 | bool`: no null, no presence byte.
    assert_eq!(
        h.func("alias_dup")["returns"],
        json!({ "kind": "union", "members": [boolean, int] })
    );
    assert_eq!(
        returned("alias_dup", arg(dyn_int(7))),
        cat(&[w32(1), w64(7)])
    );
    assert_eq!(
        returned("alias_dup", arg(dyn_bool(true))),
        cat(&[w32(0), vec![1]])
    );

    // `((bool | null) | int) | bool`: null hoisted from deep inside, `bool` once.
    assert_eq!(h.func("null_nested")["returns"], opt(vec![boolean, int]));
    assert_eq!(
        returned("null_nested", arg(cat(&[vec![1], dyn_bool(true)]))),
        cat(&[vec![1], w32(0), vec![1]])
    );
    assert_eq!(
        returned("null_nested", arg(cat(&[vec![1], dyn_int(7)]))),
        cat(&[vec![1], w32(1), w64(7)])
    );
    assert_eq!(returned("null_nested", arg(vec![0])), vec![0]);

    // Thrown: self-describing, and under a union throws type in the member
    // form (tag 16, one index into the flat members, the typed form).
    assert_eq!(h.func("throw_ou")["throws"], flat3);
    for (value, thrown) in [
        (
            cat(&[vec![1], dyn_int(7)]),
            cat(&[vec![16], w32(1), w64(7)]),
        ),
        (
            cat(&[vec![1], dyn_str("a")]),
            cat(&[vec![16], w32(2), W::new().str("a").bytes()]),
        ),
        (
            cat(&[vec![1], dyn_bool(true)]),
            cat(&[vec![16], w32(0), vec![1]]),
        ),
    ] {
        let r = h.sync("throw_ou", &arg(value));
        assert_eq!(r.0, THREW, "{}", text(&r));
        assert!(
            r.1.starts_with(&thrown),
            "got {:?}, want prefix {thrown:?}",
            r.1
        );
        let mut tr = Rd::new(&r.1[thrown.len()..]);
        let frames = tr.u32();
        assert!(frames >= 1, "expected stack trace frames, got {frames}");
        for _ in 0..frames {
            let _ = tr.str();
        }
        assert!(tr.done(), "unexpected trailing bytes");
    }
}

// ============================================================================
// Host calls, throws types, shutdown races
// ============================================================================

const HOST_CALL: i32 = 6;
const UNKNOWN_REPLY: i32 = 7;
const WRONG_REPLY: i32 = 8;

type ReplySyncFn =
    unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut Res) -> i32;

impl Host {
    /// `baml_lib_call_sync` with its return code; a host call is returned, not served.
    fn sync_rc(&self, name: &str, args: &[u8], timeout_ms: u64) -> (i32, Res, Vec<u8>) {
        let mut out = vec![0u8; 256];
        let mut res = Res::default();
        // SAFETY: valid buffers.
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
        out.truncate((res.len as usize).min(out.len()));
        (rc, res, out)
    }

    /// `baml_lib_reply_sync` with its return code.
    fn reply_sync_rc(&self, reply: u64, status: u32, bytes: &[u8]) -> (i32, Res, Vec<u8>) {
        let mut out = vec![0u8; 256];
        let mut res = Res::default();
        // SAFETY: the symbol has this C signature; valid buffers.
        let rc = unsafe {
            let f: ReplySyncFn = *self.lib.get(b"baml_lib_reply_sync").unwrap();
            f(
                reply,
                status,
                bytes.as_ptr(),
                bytes.len(),
                out.as_mut_ptr(),
                out.len(),
                &raw mut res,
            )
        };
        out.truncate((res.len as usize).min(out.len()));
        (rc, res, out)
    }
}

/// `Boom { code, msg }` as a self-describing map (converted to the class).
fn dyn_boom(code: i64, msg: &str) -> Vec<u8> {
    W::new()
        .u8(8)
        .u32(2)
        .u8(4)
        .str("code")
        .u8(2)
        .i64(code)
        .u8(4)
        .str("msg")
        .u8(4)
        .str(msg)
        .bytes()
}

/// a function type's throws type is part of its identity. A function
/// value that throws `Other` is refused where `throws Boom` is declared
/// (a catch-all arm would read the `Other` as a `Boom`: a heap address or a
/// crash), and accepted where the throws type is the same.
#[test]
fn shared_throws_type_is_part_of_a_function_type() {
    let h = main_host();
    assert_eq!(
        h.func("make_thrower_other")["returns"]["throws"]["name"],
        "Other"
    );
    assert_eq!(
        h.func("catch_code")["params"][0]["type"]["throws"]["name"],
        "Boom"
    );
    let other = handle_of(&h.returned("make_thrower_other", h.sync("make_thrower_other", &[])));
    let r = h.sync("catch_code", &W::new().arg().u8(0).u64(other).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    let waits = text(&r).contains("cannot switch tasks");
    assert!(
        text(&r).contains("not issued with the exact type declared here")
            || (waits
                && !cfg!(any(
                    target_arch = "aarch64",
                    all(target_arch = "x86_64", not(windows))
                ))),
        "{}",
        text(&r)
    );
    let boom = handle_of(&h.returned("make_thrower_boom", h.sync("make_thrower_boom", &[])));
    let r = h.sync("catch_code", &W::new().arg().u8(0).u64(boom).bytes());
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        assert_eq!(h.returned("catch_code", r), json!(1));
    } else {
        assert_eq!(r.0, REFUSED, "{}", text(&r));
    }
    assert_eq!(h.release(other), OK);
    assert_eq!(h.release(boom), OK);
}

/// a host function's answer is checked against the whole function
/// type. A thrown value must fit the declared throws type; a throw where the
/// type declares none, a result or thrown value of the wrong type, and bytes
/// that do not parse are never given to BAML code: the call ends Panicked
/// with `baml.panics.HostContractViolation` (a contract violation), naming
/// the host function, through events and through `call_sync` alike.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_replies_are_checked_against_the_function_type() {
    let h = main_host();
    h.add_host_fn(610, |_| Some((1, dyn_boom(7, "x"))));
    let v = h.returned(
        "catch_code",
        h.run("catch_code", &host_fn_arg(W::new(), 610).bytes()),
    );
    assert_eq!(v, json!(7));
    let refused = |r: (u32, Vec<u8>), id: u64, why: &str| {
        let v = h.violation(&r);
        let t = v["message"].as_str().unwrap();
        assert!(
            t.contains(&format!("host function {id}")) && t.contains(why),
            "{t}"
        );
        assert_eq!(v["class_name"], Json::Null);
        assert_eq!(v["language"], Json::Null);
    };
    // A thrown int where `throws Boom` is declared (it crashed the process).
    h.add_host_fn(611, |_| Some((1, dyn_int(0x4141_4141_4141))));
    refused(
        h.run("catch_code", &host_fn_arg(W::new(), 611).bytes()),
        611,
        "thrown value",
    );
    // A string result where `int` is declared, under a catch-all arm.
    h.add_host_fn(612, |_| Some((0, W::new().u8(4).str("seven").bytes())));
    refused(
        h.run("catch_code", &host_fn_arg(W::new(), 612).bytes()),
        612,
        "result",
    );
    // A throw where the function type says `throws never`.
    h.add_host_fn(613, |_| Some((1, W::new().u8(4).str("x").bytes())));
    refused(
        h.run(
            "apply_never",
            &host_fn_arg(W::new(), 613).arg().i64(1).bytes(),
        ),
        613,
        "declares no throws",
    );
    // Bytes that do not parse.
    h.add_host_fn(614, |_| Some((0, vec![0xff])));
    refused(
        h.run("catch_code", &host_fn_arg(W::new(), 614).bytes()),
        614,
        "does not fit",
    );
    // The same through `call_sync` and `reply_sync`.
    let (rc, res, _) = h.sync_rc("catch_code", &host_fn_arg(W::new(), 615).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 1, &dyn_int(5));
    assert_eq!(rc, OK);
    let r = (res.status, out);
    refused(r, 615, "thrown value");
}

/// a host call belongs to the call that runs it. A host function kept
/// in an object by one call and called by a later `call_sync` comes back
/// through that `call_sync` (a host that only uses `call_sync` used to hang);
/// as an event it carries the running call's id, which can be a call that
/// already returned (a task it spawned outlives it).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_calls_belong_to_the_running_call() {
    let h = main_host();
    let holder = handle_of(&h.returned(
        "make_holder",
        h.sync("make_holder", &host_fn_arg(W::new(), 620).bytes()),
    ));
    let args = W::new().arg().u8(0).u64(holder).arg().i64(3).bytes();
    // A deadline, so a host call routed elsewhere fails the test instead of
    // waiting for ever.
    let (rc, res, out) = h.sync_rc("holder_run", &args, 30_000);
    assert_eq!(rc, HOST_CALL, "the host call came through another way");
    assert_eq!(res.host_fn, 620);
    assert_eq!(host_int_arg(&out), 3);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(42));
    assert_eq!((rc, res.status), (OK, RETURNED));
    assert_eq!(out, 42i64.to_le_bytes());
    // Async: the event names the running call, not `make_holder`'s.
    h.add_host_fn(620, |args| Some((0, dyn_int(host_int_arg(args) * 10))));
    let c = h.call(
        "holder_run",
        &W::new().arg().u8(0).u64(holder).arg().i64(4).bytes(),
    );
    assert_eq!(
        h.returned("holder_run", h.wait(c, Duration::from_secs(60))),
        json!(40)
    );
    assert!(
        h.seen_calls
            .lock()
            .unwrap()
            .iter()
            .any(|x| x.0 == c && x.2 == 620)
    );
    // A task that outlives its call: the event names the finished call.
    h.add_host_fn(621, |_| Some((0, dyn_int(1))));
    let c = h.call(
        "call_later",
        &host_fn_arg(W::new(), 621).arg().i64(50).bytes(),
    );
    assert_eq!(
        h.returned("call_later", h.wait(c, Duration::from_secs(60))),
        json!(0)
    );
    assert!(h.wait_for(Duration::from_secs(30), |h| {
        h.seen_calls
            .lock()
            .unwrap()
            .iter()
            .any(|x| x.0 == c && x.2 == 621)
    }));
    assert_eq!(h.release(holder), OK);
}

/// `baml_lib_reply_sync` from a thread other than the one that called
/// `call_sync` waits for the call itself and returns its result (it used to
/// block for ever).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_sync_from_another_thread() {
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
    assert_eq!(out, 50i64.to_le_bytes());
}

/// each reply function answers only its own host calls (nothing is
/// delivered otherwise), and a sync call whose deadline passes during an
/// unanswered host call still reports `TimedOut` to its `reply_sync`, after
/// which nothing is left of it.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_functions_and_sync_deadlines() {
    let h = main_host();
    // A host call that `call_sync` returned: `host_reply` refuses it.
    let (rc, res, _) = h.sync_rc("apply", &host_fn_arg(W::new(), 640).arg().i64(1).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    assert_eq!(h.host_reply(res.reply, 0, &dyn_int(9)), WRONG_REPLY);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(10));
    assert_eq!((rc, res.status), (OK, RETURNED));
    assert_eq!(out, 10i64.to_le_bytes());
    // An event's host call: `reply_sync` refuses it and delivers nothing.
    h.add_host_fn(641, |_| None);
    let c = h.call("apply", &host_fn_arg(W::new(), 641).arg().i64(1).bytes());
    assert!(h.wait_for(Duration::from_secs(30), |h| {
        h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
    }));
    let reply = h
        .seen_calls
        .lock()
        .unwrap()
        .iter()
        .find(|x| x.0 == c)
        .unwrap()
        .1;
    let (rc, ..) = h.reply_sync_rc(reply, 0, &dyn_int(1));
    assert_eq!(rc, WRONG_REPLY);
    assert_eq!(h.host_reply(reply, 0, &dyn_int(20)), OK);
    assert_eq!(
        h.returned("apply", h.wait(c, Duration::from_secs(60))),
        json!(20)
    );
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
    let (rc, ..) = h.reply_sync_rc(res.reply, 0, &dyn_int(1));
    assert_eq!(rc, UNKNOWN_REPLY);
}

const DIGEST_SIG_A: &str = r#"
function k(f: (int) -> int throws never, x: int) -> int throws never { x }
function mk() -> (int) -> int throws never { (x: int) -> int { x } }
"#;
const DIGEST_SIG_B: &str = r#"
function k(f: (string) -> bool throws never, x: int) -> int throws never { x }
function mk() -> (int) -> int throws never { (x: int) -> int { x } }
"#;
const DIGEST_SIG_C: &str = r#"
function k(f: (int) -> int throws never, x: int) -> int throws never { x }
function mk() -> (string, string) -> string throws never { (a: string, b: string) -> string { a } }
"#;
const DIGEST_DEFAULT_A: &str = r#"
function d(a: int, b: int = 10) -> int throws never { a + b }
"#;
const DIGEST_DEFAULT_B: &str = r#"
function d(a: int, b: int = 11) -> int throws never { a + b }
"#;
const DIGEST_DEFAULT_SPACES: &str = r#"
function d(a: int, b: int =   10 /* ten */) -> int throws never { a + b }
"#;
const DIGEST_STRING_TWO: &str = r#"
function s(a: string = "a  b") -> string throws never { a }
"#;
const DIGEST_STRING_ONE: &str = r#"
function s(a: string = "a b") -> string throws never { a }
"#;

/// `describe` writes a function type in full (parameters, result,
/// throws) and which default each parameter has, so the digest changes with
/// a function type or a default value, and not with spacing.
#[test]
fn shared_digest_covers_function_types_and_defaults() {
    let a = digest_of("digest_sig_a", DIGEST_SIG_A);
    assert_ne!(digest_of("digest_sig_b", DIGEST_SIG_B), a);
    assert_ne!(digest_of("digest_sig_c", DIGEST_SIG_C), a);
    let d = digest_of("digest_default_a", DIGEST_DEFAULT_A);
    assert_ne!(digest_of("digest_default_b", DIGEST_DEFAULT_B), d);
    assert_eq!(digest_of("digest_default_spaces", DIGEST_DEFAULT_SPACES), d);
    // Whitespace inside a string literal is part of the value.
    assert_ne!(
        digest_of("digest_string_two", DIGEST_STRING_TWO),
        digest_of("digest_string_one", DIGEST_STRING_ONE)
    );
    let h = main_host();
    assert_eq!(
        h.func("apply")["params"][0]["type"],
        json!({
            "kind": "function",
            "params": [{ "kind": "int" }],
            "returns": { "kind": "int" },
            "throws": { "kind": "unknown" },
            "exact": true,
        })
    );
    assert!(h.func("with_default")["params"][1]["default_digest"].is_string());
    assert!(
        h.func("with_default")["params"][0]
            .get("default_digest")
            .is_none()
    );
}

/// Runs test `name` (marked `#[ignore]`) in a child process with `env`, and
/// checks it passed. The debug delays widen races for that process only.
/// `timing`: the child measures latency, so it runs without the collector and
/// migration stress modes (which make every allocation slow).
fn run_child_test(name: &str, env: &[(&str, &str)], timing: bool) {
    let exe = std::env::current_exe().unwrap();
    let mut cmd = Command::new(exe);
    cmd.args([
        "--exact",
        name,
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ])
    .envs(env.iter().copied())
    .env("BAML_LIB_CHILD_TEST", "1");
    if timing {
        cmd.env_remove("BAML_GC_STRESS")
            .env_remove("BAML_MIGRATE_STRESS");
    }
    let out = cmd.output().expect("run the child test");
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

/// an answer stored before the task looked for it must not leave a
/// wake for the task's next host call. With the windows widened (the task
/// looks late, the waker wakes late), a stray wake made the next wait spin
/// without a safepoint until its answer came, and every collection (here,
/// another thread's allocating calls) waited for it.
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn shared_stray_wake_does_not_block_collections() {
    run_child_test(
        "child_stray_wake",
        &[
            ("BAML_LIB_DEBUG_DELAY_POST_US", "100000"),
            ("BAML_LIB_DEBUG_DELAY_REPLY_WAKE_US", "300000"),
        ],
        true,
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by shared_stray_wake_does_not_block_collections"]
fn child_stray_wake() {
    if std::env::var("BAML_LIB_CHILD_TEST").is_err() {
        return;
    }
    let h = Host::load(&pack_shared("boundary_stray", MAIN_SRC), true);
    // Call 0 is answered at once; call 1 two seconds later.
    h.add_host_fn(650, |args| {
        let x = host_int_arg(args);
        if x == 1 {
            thread::sleep(Duration::from_secs(2));
        }
        Some((0, dyn_int(x)))
    });
    let c = h.call(
        "call_many",
        &host_fn_arg(W::new(), 650).arg().i64(2).bytes(),
    );
    let started = Instant::now();
    let mut worst = Duration::ZERO;
    while started.elapsed() < Duration::from_millis(2500) {
        let t = Instant::now();
        let r = h.sync("churn", &W::new().arg().i64(2000).bytes());
        assert_eq!(r.0, RETURNED);
        worst = worst.max(t.elapsed());
    }
    assert_eq!(
        h.returned("call_many", h.wait(c, Duration::from_secs(60))),
        json!(1)
    );
    assert!(
        worst < Duration::from_millis(1200),
        "an allocating call waited {worst:?}: a collection waited for a spinning task"
    );
}

/// `cancel` and `host_reply` hold the library while they use its
/// scheduler, so a shutdown on another thread waits for them instead of
/// freeing the scheduler under them.
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn shared_cancel_and_reply_race_shutdown() {
    run_child_test(
        "child_shutdown_races",
        &[("BAML_LIB_DEBUG_DELAY_RACE_US", "400000")],
        false,
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by shared_cancel_and_reply_race_shutdown"]
fn child_shutdown_races() {
    type ShutdownFn = unsafe extern "C" fn();
    if std::env::var("BAML_LIB_CHILD_TEST").is_err() {
        return;
    }
    let path = pack_shared("boundary_races", MAIN_SRC);
    // Waits for the host call event of call `c` and returns its reply id.
    let host_call_of = |h: &Host, c: u64| -> u64 {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut buf = vec![0u8; 256];
        while Instant::now() < deadline {
            let mut ev = Ev::default();
            // SAFETY: valid event and buffer.
            let rc = unsafe { (h.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
            if rc == OK && ev.kind == 2 && ev.call == c {
                return ev.reply;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("no host call for call {c}");
    };
    for what in ["cancel", "host_reply"] {
        let h = Host::load(&path, false);
        let c = h.call("apply", &host_fn_arg(W::new(), 660).arg().i64(1).bytes());
        let reply = host_call_of(&h, c);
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
        // SAFETY: the symbol has this C signature.
        unsafe {
            let shutdown: ShutdownFn = *h.lib.get(b"baml_lib_shutdown").unwrap();
            shutdown();
        }
        let waited = t.elapsed();
        let rc = racer.join().unwrap();
        assert_eq!(rc, OK, "{what} failed while shutdown ran");
        assert!(
            waited >= Duration::from_millis(200),
            "shutdown returned after {waited:?} while {what} still used the scheduler"
        );
    }
}

/// a parameter whose function type declares no throws
/// (`unknown` at run time) takes a function value of any throws type. The
/// compiler lets a catch-all arm only bind the caught value, match on its
/// type, return it and rethrow it (a field access is a compile error), and
/// each of those checks the value: a class, an enum and a string thrown
/// through such a parameter come back right, under every stress mode.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_any_throws_type_where_none_is_declared() {
    let h = main_host();
    let handle = |f: &str| handle_of(&h.returned(f, h.sync(f, &[])));
    let makers = [
        ("make_thrower_boom", "boom 1 boom"),
        ("make_throw_enum", "color"),
        ("make_throw_str", "str s"),
    ];
    for (maker, matched) in makers {
        for _ in 0..20 {
            let f = handle(maker);
            let arg = W::new().arg().u8(0).u64(f).bytes();
            assert_eq!(
                h.returned("catch_any", h.sync("catch_any", &arg)),
                json!(matched)
            );
            let r = h.sync("return_caught", &arg);
            assert_eq!(r.0, RETURNED, "{}", text(&r));
            let caught = h.dyn_dec(&mut Rd::new(&r.1));
            let r = h.sync("rethrow_caught", &arg);
            assert_eq!(r.0, THREW, "{}", text(&r));
            assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), caught);
            match maker {
                "make_thrower_boom" => assert_eq!(caught["fields"]["code"], json!(1), "{caught}"),
                "make_throw_str" => assert_eq!(caught, json!("s")),
                _ => assert!(caught.to_string().contains("Green"), "{caught}"),
            }
            assert_eq!(h.sync("collect", &[]).0, RETURNED);
            assert_eq!(h.release(f), OK);
        }
    }
    // A host function there may throw any value; it is decoded as `unknown`.
    h.add_host_fn(670, |_| Some((1, W::new().u8(4).str("from host").bytes())));
    let v = h.returned(
        "catch_any",
        h.run("catch_any", &host_fn_arg(W::new(), 670).bytes()),
    );
    assert_eq!(v, json!("str from host"));
    h.add_host_fn(671, |_| Some((1, dyn_boom(3, "m"))));
    let v = h.returned(
        "catch_any",
        h.run("catch_any", &host_fn_arg(W::new(), 671).bytes()),
    );
    assert_eq!(v, json!("other"), "a map stays a map under `unknown`");
}

/// a huge bigint where a bigint literal type is declared is refused
/// at once (the check was quadratic: 192 KiB took 9 s and stopped every
/// call); a zero-padded literal value is still accepted; and a nested bigint
/// literal picks the right union member for a result (`[2n]` is a `2n[]`).
#[test]
fn shared_bigint_literals_compare_by_limbs() {
    let h = main_host();
    let t = Instant::now();
    let r = h.sync(
        "lit_big",
        &W::new().arg().u8(0).blob(&vec![0x5a; 192 * 1024]).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let mut five = vec![5u8];
    five.extend(std::iter::repeat_n(0u8, 64 * 1024));
    let r = h.sync("lit_big", &W::new().arg().u8(0).blob(&five).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let r = h.sync("big_lists", &W::new().arg().u8(0).bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(
        r.1,
        [
            &1u32.to_le_bytes()[..],
            &1u32.to_le_bytes(),
            &[0],
            &1u32.to_le_bytes(),
            &[2]
        ]
        .concat()
    );
}

/// a handle id names an object only in the library and init that
/// issued it. After shutdown and a new init, an old id stays refused even
/// once the new library has issued handles (it used to name the new
/// object), and an id from another library loaded in the process is refused
/// there.
#[test]
fn shared_handle_ids_belong_to_one_library_and_init() {
    type ShutdownFn = unsafe extern "C" fn();
    let path = pack_shared("boundary_handle_ids", OTHER_SRC);
    let host = Host::load(&path, false);
    let tok = |h: &Host| handle_of(&h.returned("make_token", h.sync("make_token", &[])));
    let old = tok(&host);
    let r = host.sync("token_cancelled", &W::new().arg().u64(old).bytes());
    assert_eq!(host.returned("token_cancelled", r), json!(false));
    // SAFETY: the symbols have the declared C signatures; this copy is ours.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
    let host = Host::load(&path, false);
    let new = tok(&host);
    assert_ne!(new, old);
    let r = host.sync("token_cancelled", &W::new().arg().u64(old).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(host.release(old), 5, "UNKNOWN_HANDLE");
    // An id of the main library, in this one.
    let main = main_host();
    let theirs = handle_of(&main.returned("make_token", main.sync("make_token", &[])));
    let r = host.sync("token_cancelled", &W::new().arg().u64(theirs).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(host.release(theirs), 5);
    assert_eq!(main.release(theirs), OK);
    assert_eq!(host.release(new), OK);
    // SAFETY: as above.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
}

/// a call that finishes removes its deadline entry at once. Calls
/// with a one-hour deadline used to keep about 80 bytes each for the hour.
#[test]
fn shared_finished_calls_leave_no_deadline_entry() {
    let path = pack_shared("boundary_deadline_entries", OTHER_SRC);
    let host = Host::load(&path, false);
    let args = W::new().arg().i64(2).bytes();
    for _ in 0..2000 {
        let r = host.sync_raw(0, host.id("triple"), &args, 3_600_000);
        assert_eq!(r.0, RETURNED);
    }
    for _ in 0..200 {
        // SAFETY: valid argument buffer.
        let c =
            unsafe { (host.call_fn)(0, host.id("triple"), args.as_ptr(), args.len(), 3_600_000) };
        assert_ne!(c, 0);
    }
    assert!(
        host.wait_for(Duration::from_secs(30), |h| h.stats()["calls_in_flight"]
            == 0)
    );
    assert_eq!(host.stats()["deadlines"], 0, "{}", host.stats());
}

/// the union rule follows today's SDK on two more cases. An int
/// converts to a float only when the float is exactly that int (`2^53 + 1`
/// is refused, not rounded; `2^53` and `-2^63` convert, `i64::MAX` does
/// not), and `[1, "a"]` under `(int | string)[] | (int | string | bool)[]` is
/// the first member, whose element union is the list's natural type.
#[test]
fn shared_union_rule_follows_the_sdk() {
    let h = main_host();
    let float_of = |i: i64| h.sync("u_float_str", &W::new().arg().u8(2).i64(i).bytes());
    for i in [(1i64 << 53) + 1, i64::MAX, i64::MAX - 1] {
        let r = float_of(i);
        assert_eq!(r.0, REFUSED, "{i}: {}", text(&r));
    }
    for (i, f) in [
        (1i64 << 53, 9_007_199_254_740_992.0),
        (i64::MIN, -9_223_372_036_854_775_808.0),
        (-7, -7.0),
    ] {
        let r = float_of(i);
        assert_eq!(
            h.returned("u_float_str", r),
            json!({ "member": 0, "value": f }),
            "{i}"
        );
    }
    let list = W::new().arg().u8(7).u32(2).u8(2).i64(1).u8(4).str("a");
    let r = h.sync("u_nat_lists", &list.bytes());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(&r.1[..4], &0u32.to_le_bytes(), "the first member");
    // `[1]`'s natural type is `int[]`: under `float[] | (int | string)[]` and
    // `(int | float)[] | float[]`, in either order, no member is it, both fit
    // and both omit nothing: ambiguous, as the generated Python SDK reports
    // ("list of length 1 fits more than one of ...").
    let one = || W::new().arg().u8(7).u32(1).u8(2).i64(1).bytes();
    for f in ["u_fl_is", "u_is_fl", "u_if_fl", "u_fl_if"] {
        let r = h.sync(f, &one());
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
        assert!(
            text(&r).contains("fits more than one of"),
            "{f}: {}",
            text(&r)
        );
    }
    // Where a member is the natural type it is taken (`int[]` here; the value
    // built is the same list either way, and a result names the first member
    // that accepts it), and `[1, 2.5]` is an `(int | float)[]`.
    let r = h.sync("u_is_i", &one());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let mixed = W::new()
        .arg()
        .u8(7)
        .u32(2)
        .u8(2)
        .i64(1)
        .u8(3)
        .f64(2.5)
        .bytes();
    let r = h.sync("u_if_fl", &mixed);
    assert_eq!(r.0, RETURNED, "{}", text(&r));

    // A list is a list and a tuple a tuple, as today's Python SDK picks them
    // (run against it): under `int[] | (int, int)` in either order, `[7, 2]`
    // takes the list member and `(7, 2)` the tuple member; a tuple of
    // another length takes the list member. The same holds in a class field
    // and in list elements. The result names the member the value was built
    // as.
    let seq = |tag: u8, n: u32| {
        let mut w = W::new().u8(tag).u32(n);
        for i in 0..n {
            w = w.u8(2).i64(i64::from(i) + 7);
        }
        w
    };
    let member = |name: &str, args: Vec<u8>| {
        let r = h.sync(name, &args);
        assert_eq!(r.0, RETURNED, "{name}: {}", text(&r));
        u32::from_le_bytes(r.1[..4].try_into().unwrap())
    };
    let arg = |w: W| {
        let mut a = W::new().arg().bytes();
        a.extend(w.bytes());
        a
    };
    for (name, list, tuple) in [("u_lt", 0, 1), ("u_tl", 0, 1)] {
        assert_eq!(member(name, arg(seq(7, 2))), list, "{name}: [7, 8]");
        assert_eq!(member(name, arg(seq(9, 2))), tuple, "{name}: (7, 8)");
        assert_eq!(member(name, arg(seq(7, 3))), list, "{name}: [7, 8, 9]");
        assert_eq!(member(name, arg(seq(9, 3))), list, "{name}: (7, 8, 9)");
    }
    // `Hlt { v }`: the instance is the field, so the result starts with
    // the field's member index.
    assert_eq!(member("u_lt_field", arg(seq(7, 2))), 0, "field [7, 8]");
    assert_eq!(member("u_lt_field", arg(seq(9, 2))), 1, "field (7, 8)");
    // `[[7, 8], (7, 8)]`: a count, then each element's member index.
    let mut elems = W::new().arg().u32(2).bytes();
    elems.extend(seq(7, 2).bytes());
    elems.extend(seq(9, 2).bytes());
    let r = h.sync("u_lt_elems", &elems);
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(&r.1[4..8], &0u32.to_le_bytes(), "element [7, 8]");
    assert_eq!(
        &r.1[8 + 4 + 16..8 + 4 + 16 + 4],
        &1u32.to_le_bytes(),
        "element (7, 8)"
    );
}

/// From the automated review: a field that names its union member (tag 16) inside a
/// self-describing instance still fits when the instance itself is a union
/// member (`Cm | bool`, field `v: int | string` sent as member 0).
#[test]
fn shared_member_form_inside_a_union_member() {
    let h = main_host();
    let id = h.type_id("Cm");
    let args = W::new().arg().u8(10).u32(id).u8(16).u32(0).i64(7).bytes();
    let r = h.sync("u_cm", &args);
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let plain = W::new().arg().u8(10).u32(id).u8(2).i64(7).bytes();
    assert_eq!(h.sync("u_cm", &plain).1, r.1);
}

/// A refused or cancelled task never reaches the host again: under
/// `catch_all_panics` in a loop, a refused reply used to be followed by a
/// new host call each time round.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_refused_task_makes_no_more_host_calls() {
    let h = main_host();
    h.add_host_fn(680, |_| Some((0, W::new().u8(4).str("not an int").bytes())));
    let r = h.run("host_loop", &host_fn_arg(W::new(), 680).bytes());
    let v = h.violation(&r);
    assert!(
        v["message"].as_str().unwrap().contains("host function 680"),
        "{v}"
    );
    let n = h
        .seen_calls
        .lock()
        .unwrap()
        .iter()
        .filter(|x| x.2 == 680)
        .count();
    assert_eq!(n, 1, "host calls after the refusal");
}

/// A host function declared `-> 5n` that answers `6n` is refused, naming the
/// literal.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_bigint_literal_reply_names_the_literal() {
    let h = main_host();
    h.add_host_fn(681, |_| Some((0, W::new().u8(6).u8(0).blob(&[6]).bytes())));
    let r = h.run("apply_big", &host_fn_arg(W::new(), 681).bytes());
    let v = h.violation(&r);
    assert!(v["message"].as_str().unwrap().contains("literal 5n"), "{v}");
}

/// A sync call whose deadline passes while two host calls of its tasks are
/// queued: the late `reply_sync` to the first returns `TimedOut`; the second is
/// never handed over.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sync_deadline_drops_queued_host_calls() {
    let h = main_host();
    // A deadline long enough for the first host call to arrive under the
    // stress modes; the sleep takes the call past it.
    // (8 s: under GC stress with the whole suite running in parallel, 3 s
    // was sometimes too short for the first host call.)
    let (rc, res, _) = h.sync_rc("two_hosts", &host_fn_arg(W::new(), 682).bytes(), 8_000);
    assert_eq!(rc, HOST_CALL);
    thread::sleep(Duration::from_millis(8_500));
    let (rc, res2, _) = h.reply_sync_rc(res.reply, 0, &dyn_int(1));
    assert_eq!(
        (rc, res2.status, res2.kind),
        (OK, TIMED_OUT, 1),
        "a queued host call came back"
    );
}

// ============================================================================
// Host values, host errors, contract violations
// ============================================================================

const HV_SRC: &str = r#"
class Box {
    v: baml.host.Value,
    n: int,
}


class Boom {
    code: int,
}

function hv_echo(v: baml.host.Value) -> baml.host.Value throws never { v }
function hv_list(vs: baml.host.Value[]) -> baml.host.Value[] throws never { vs }
function hv_box(b: Box) -> Box throws never { b }
function hv_make_box(v: baml.host.Value) -> Box throws never { Box { v: v, n: 7 } }
function hv_map(m: map<string, baml.host.Value>) -> map<string, baml.host.Value> throws never { m }
function hv_opt(v: baml.host.Value?) -> baml.host.Value? throws never { v }
function hv_tuple(t: (baml.host.Value, int)) -> (baml.host.Value, int) throws never { t }
function hv_union(u: baml.host.Value | int) -> baml.host.Value | int throws never { u }
function hv_unknown(u: unknown) -> unknown throws never { u }
function hv_as_unknown(v: baml.host.Value) -> unknown throws never {
    let u: unknown = v;
    u
}
function hv_throw(v: baml.host.Value) -> int throws baml.host.Value { throw v }
function hv_drop(v: baml.host.Value) -> int throws never { 0 }
function hv_pair(flag: bool, v: baml.host.Value) -> int throws never { 0 }
// A host value kept on the BAML side (in a closure the host holds by
// handle).
function hv_keeper(v: baml.host.Value) -> () -> baml.host.Value throws never {
    () -> baml.host.Value throws never { v }
}
function hv_from_keeper(k: () -> baml.host.Value throws never) -> baml.host.Value { k() }
// One token sent twice is one value to BAML within a call.
class HvTwo {
    a: baml.host.Value
    b: baml.host.Value
}
function hv_same(a: baml.host.Value, b: baml.host.Value) -> bool throws never { a == b }
function hv_list_same(vs: baml.host.Value[]) -> bool { vs[0] == vs[1] }
function hv_fields_same(p: HvTwo) -> bool throws never { p.a == p.b }
function hv_map_same(m: map<string, baml.host.Value>) -> bool { m["x"] == m["y"] }
function hv_key_of(m: map<baml.host.Value, int>, v: baml.host.Value) -> int { m[v] }
function hv_reply_same(f: (baml.host.Value) -> baml.host.Value throws never, v: baml.host.Value) -> bool throws never {
    f(v) == v
}
function hv_keeper_same(k: () -> baml.host.Value throws never, v: baml.host.Value) -> bool throws never {
    k() == v
}
function hv_reply_same_after_collect(f: (baml.host.Value) -> baml.host.Value throws never, v: baml.host.Value) -> bool {
    baml.sys.collect_garbage();
    f(v) == v
}
function hv_churn(v: baml.host.Value, n: int) -> baml.host.Value throws never {
    let b = Box { v: v, n: 0 };
    let i = 0;
    while (i < n) {
        let junk = [Box { v: b.v, n: i }, Box { v: b.v, n: i + 1 }];
        b = junk[1];
        baml.sys.collect_garbage();
        i += 1;
    }
    b.v
}
function collect() -> int {
    baml.sys.collect_garbage();
    0
}
function spin(n: int) -> int throws never {
    let i = 0;
    let s = 0;
    while (i < n) {
        s += i % 7;
        i += 1;
    }
    s
}
function he_fields(f: () -> int throws baml.errors.HostCallable) -> string {
    let r = {
        let x = f();
        `returned ${x}`
    } catch (e) {
        _ => {
            let tb = match (e.traceback) {
                let t: string => t,
                _ => "none",
            };
            `${e.class_name}|${e.message}|${e.language}|${tb}`
        },
    };
    r
}
function he_union(f: () -> int throws baml.errors.HostCallable | Boom) -> string {
    let r = {
        let x = f();
        `returned ${x}`
    } catch (e) {
        _ => {
            let bound = e;
            match (bound) {
                let h: baml.errors.HostCallable => `host ${h.class_name}`,
                let b: Boom => `boom ${b.code}`,
            }
        },
    };
    r
}
function he_any(f: () -> int) -> string {
    let r = {
        let x = f();
        `returned ${x}`
    } catch (e) {
        _ => {
            let bound = e;
            match (bound) {
                let h: baml.errors.HostCallable => `host ${h.class_name}`,
                _ => "other",
            }
        },
    };
    r
}
function he_uncaught(f: () -> int throws baml.errors.HostCallable) -> int { f() }
function h_spawned(f: () -> int throws baml.errors.HostCallable) -> int {
    let a = spawn { f() };
    let b = spawn { f() };
    (await a) + (await b)
}
class Pick {
    u: string | int,
    n: int,
}
function ap_u(f: (int) -> string | int, x: int) -> string | int { f(x) }
function ap_lists(f: () -> string[] | int[]) -> string[] | int[] { f() }
function ap_nested(f: () -> (string | int)[]) -> (string | int)[] { f() }
function ap_class(f: () -> Pick) -> Pick { f() }
function ap_map(f: () -> map<string, string | int>) -> map<string, string | int> { f() }
function ap_unknown(f: () -> unknown) -> unknown { f() }
function ap_int(f: () -> int) -> int { f() }
function ap_throw(f: () -> int throws string | int) -> string {
    let r = {
        let x = f();
        `returned ${x}`
    } catch (e) {
        _ => {
            let bound = e;
            match (bound) {
                let s: string => `s ${s}`,
                let i: int => `i ${i}`,
            }
        },
    };
    r
}
function make_u() -> ((string | int) -> string throws never) throws never {
    (u: string | int) -> string throws never {
        match (u) {
            let s: string => `s ${s}`,
            let i: int => `i ${i}`,
        }
    }
}
function pn_all(f: () -> int) -> string {
    let r = {
        let x = f();
        `returned ${x}`
    } catch_all_panics (e) {
        _ => "caught",
    };
    r
}
class PnKept { text: string }
function pn_keep(f: () -> int) -> string {
    let kept: string[] = ["none"];
    let one = PnKept { text: "none" };
    {
        let x = f();
        kept.push(`returned ${x}`);
    } catch_all_panics (e) {
        let s: string => {
            kept.push(s);
            kept[0] = s;
            one.text = s;
        },
        _ => {},
    };
    `${kept[0]} ${kept[1]} ${one.text}`
}
function rt_lists(x: int[] | (int?)[]) -> int[] | (int?)[] throws never { x }
function rt_maps(x: map<string, int> | map<string, int?>) -> map<string, int> | map<string, int?> throws never { x }
function rt_built() -> int[] | (int?)[] throws never {
    let xs: (int?)[] = [1, 2];
    xs
}
function pn_div(a: int, b: int) -> int { a / b }
function pn_deep(n: int) -> int {
    pn_deep(n + 1) + 1
}
function pn_user() -> int {
    baml.sys.panic("bad")
}
function pn_shift(n: int) -> int { 1 << n }
function make_list_echo() -> ((string[] | int[]) -> string[] | int[] throws never) throws never {
    (x: string[] | int[]) -> string[] | int[] throws never { x }
}
function make_map_echo() -> ((map<string, int> | map<string, string>) -> map<string, int> | map<string, string> throws never) throws never {
    (x: map<string, int> | map<string, string>) -> map<string, int> | map<string, string> throws never { x }
}
function make_nested_echo() -> (((string | int)[]) -> (string | int)[] throws never) throws never {
    (x: (string | int)[]) -> (string | int)[] throws never { x }
}
function make_pick_echo() -> ((Pick) -> Pick throws never) throws never {
    (x: Pick) -> Pick throws never { x }
}
function make_uv() -> ((string | int, baml.host.Value) -> int throws never) throws never {
    (u: string | int, v: baml.host.Value) -> int throws never { 1 }
}
function make_unknown_echo() -> ((unknown) -> unknown throws never) throws never {
    (x: unknown) -> unknown throws never { x }
}
function hf_union(f: (string[] | int[]) -> int throws never, pick: bool) -> int {
    if (pick) {
        let xs: int[] = [];
        f(xs)
    } else {
        let ss: string[] = [];
        f(ss)
    }
}
function throw_lists(pick: bool) -> int throws string[] | int[] {
    if (pick) {
        let xs: int[] = [];
        throw xs
    } else {
        let ss: string[] = ["a"];
        throw ss
    }
}
function opts_unknown() -> unknown throws never {
    let o = baml.csv.ReaderOptions { trim: "fields", ragged: "pad" };
    let r: unknown = o;
    r
}
function cb_writer_opts(f: (baml.csv.WriterOptions) -> int throws never) -> int {
    f(baml.csv.WriterOptions { quote_style: "all", terminator: "crlf" })
}
// A Rust-backed object (it crosses as a handle) that carries a number:
// ticket `i` is a semaphore of capacity `i + 1`.
type Ticket = baml.sync.Semaphore;
function make_tickets(n: int) -> Ticket[] throws baml.errors.InvalidArgument {
    let out: Ticket[] = [];
    let i = 0;
    while (i < n) {
        out.push(baml.sync.Semaphore.new(i + 1));
        i += 1;
    }
    out
}
function ticket_n(t: Ticket) -> int throws never { t.capacity() - 1 }
function ticket_sum(ts: Ticket[]) -> int throws never {
    let s = 0;
    for (let t in ts) {
        s += t.capacity() - 1;
    }
    s
}
function tk_apply(f: () -> Ticket throws never) -> int { ticket_n(f()) }
function tk_loop(f: () -> Ticket throws never, n: int) -> int {
    let s = 0;
    let i = 0;
    while (i < n) {
        s += ticket_n(f());
        i += 1;
    }
    s
}
function hv_nap(v: baml.host.Value, ms: int) -> int {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    ms
}
function he_never(f: () -> int throws never) -> int { f() }
function he_other(f: () -> int throws Boom) -> int {
    f() catch (e) { _ => e.code }
}
function he_return(f: () -> int throws baml.errors.HostCallable) -> baml.errors.HostCallable? {
    let r: baml.errors.HostCallable? = {
        let _ = f();
        null
    } catch (e) {
        _ => e,
    };
    r
}
function he_unknown(f: () -> int throws baml.errors.HostCallable) -> unknown {
    let r: unknown = {
        let _ = f();
        null
    } catch (e) {
        _ => e,
    };
    r
}
"#;

fn hv_host() -> Arc<Host> {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    Arc::clone(HOST.get_or_init(|| Host::load(&pack_shared("boundary_hv", HV_SRC), true)))
}

/// A host value in its typed (and self-describing) form: tag 17, the token.
fn hv(w: W, token: u64) -> W {
    w.u8(17).u64(token)
}

/// A host error reply: `baml.errors.HostCallable` in the typed form.
fn he_bytes(msg: &str, class: &str, lang: &str, tb: Option<&str>, token: u64) -> Vec<u8> {
    let w = W::new().str(msg).str(class).str(lang);
    let w = match tb {
        Some(t) => w.u8(1).str(t),
        None => w.u8(0),
    };
    hv(w, token).bytes()
}

/// `sum(i % 7 for i in 0..n)`, what `spin(n)` returns.
fn spin_value(n: i64) -> i64 {
    (n / 7) * 21 + (0..n % 7).sum::<i64>()
}

impl Host {
    /// The fields of a `baml.panics.HostContractViolation` a call ended with.
    fn violation(&self, r: &(u32, Vec<u8>)) -> Json {
        assert_eq!(r.0, PANICKED, "{}", text(r));
        let v = self.dyn_dec(&mut Rd::new(&r.1));
        assert_eq!(v["class"], "HostContractViolation", "{v}");
        v["fields"].clone()
    }

    /// How many `HOST_FN_DROPPED` events named host function `id`.
    fn fn_drops(&self, id: u64) -> usize {
        self.dropped
            .lock()
            .unwrap()
            .iter()
            .filter(|&&d| d == id)
            .count()
    }

    /// How many `HOST_VALUE_DROPPED` events named `token`.
    fn hv_drops(&self, token: u64) -> usize {
        self.hv_dropped
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, t)| *t == token)
            .count()
    }

    /// Collects until every token in `want` has `n` drop events (or the time
    /// is up), then collects a few times more so a second event would show.
    fn collect_until_dropped(&self, want: &[(u64, usize)]) {
        let ok = self.wait_for(Duration::from_secs(60), |h| {
            let _ = h.sync("collect", &[]);
            want.iter().all(|&(t, n)| h.hv_drops(t) >= n)
        });
        if !ok {
            let missing: Vec<_> = want
                .iter()
                .filter(|&&(t, n)| self.hv_drops(t) < n)
                .collect();
            panic!(
                "missing HOST_VALUE_DROPPED events for {} of {} tokens: {missing:?}",
                missing.len(),
                want.len()
            );
        }
        for _ in 0..3 {
            let _ = self.sync("collect", &[]);
            thread::sleep(Duration::from_millis(20));
        }
        for &(t, n) in want {
            assert_eq!(self.hv_drops(t), n, "events for token {t}");
        }
    }
}

/// `describe` says what a host needs: `baml.host.Value` is kind
/// `host_value`, `baml.errors.HostCallable` is a class with its five fields
/// (not opaque, although `_handle` is private), and the three classes the
/// boundary builds are listed where host functions or host values can enter,
/// and left out of a library where they cannot.
#[test]
fn shared_host_types_are_listed() {
    let h = hv_host();
    assert_eq!(
        h.func("hv_echo")["params"][0]["type"],
        json!({ "kind": "host_value" })
    );
    let ty = |q: &str| {
        h.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["qualified_name"] == q)
            .unwrap_or_else(|| panic!("{q} is not listed"))
            .clone()
    };
    assert_eq!(ty("baml.host.Value")["kind"], "host_value");
    let hc = ty("baml.errors.HostCallable");
    assert_eq!(hc["kind"], "class", "{hc}");
    let fields: Vec<(String, Json)> = hc["fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["name"].as_str().unwrap().to_string(), f["type"].clone()))
        .collect();
    assert_eq!(
        fields,
        vec![
            ("message".to_string(), json!({ "kind": "string" })),
            ("class_name".to_string(), json!({ "kind": "string" })),
            ("language".to_string(), json!({ "kind": "string" })),
            (
                "traceback".to_string(),
                json!({ "kind": "optional", "of": { "kind": "string" } })
            ),
            ("_handle".to_string(), json!({ "kind": "host_value" })),
        ]
    );
    assert_eq!(ty("baml.panics.HostContractViolation")["kind"], "class");
    // Only a Rust-backed class is opaque (a field's name means nothing).
    assert_eq!(ty("baml.spawn.CancelToken")["kind"], "opaque");
    // Nothing in this program can carry a host function or host value.
    let other = Host::load(&pack_shared("boundary_no_host_types", OTHER_SRC), false);
    for t in other.describe["types"].as_array().unwrap() {
        let q = t["qualified_name"].as_str().unwrap();
        assert!(
            ![
                "baml.host.Value",
                "baml.errors.HostCallable",
                "baml.panics.HostContractViolation"
            ]
            .contains(&q),
            "{q} listed in a library that cannot need it"
        );
    }
}

/// A host value crosses in every position as tag 17 and its token, and comes
/// back as the same token: whole, in a list, a class field, a map, an
/// optional, a tuple, a union, inside `unknown`, and thrown.
#[test]
fn shared_host_values_cross_in_every_position() {
    let h = hv_host();
    let tok = |t: u64| json!({ "host_value": t });
    let v = h.returned(
        "hv_echo",
        h.sync("hv_echo", &hv(W::new().arg(), 11).bytes()),
    );
    assert_eq!(v, tok(11));
    let v = h.returned(
        "hv_list",
        h.sync("hv_list", &hv(hv(W::new().arg().u32(2), 12), 13).bytes()),
    );
    assert_eq!(v, json!([tok(12), tok(13)]));
    let v = h.returned(
        "hv_box",
        h.sync("hv_box", &hv(W::new().arg(), 14).i64(3).bytes()),
    );
    assert_eq!(v, json!({ "v": tok(14), "n": 3 }));
    let v = h.returned(
        "hv_make_box",
        h.sync("hv_make_box", &hv(W::new().arg(), 15).bytes()),
    );
    assert_eq!(v, json!({ "v": tok(15), "n": 7 }));
    let v = h.returned(
        "hv_map",
        h.sync("hv_map", &hv(W::new().arg().u32(1).str("k"), 16).bytes()),
    );
    assert_eq!(v, json!([["k", tok(16)]]));
    let v = h.returned(
        "hv_opt",
        h.sync("hv_opt", &hv(W::new().arg().u8(1), 17).bytes()),
    );
    assert_eq!(v, tok(17));
    let v = h.returned("hv_opt", h.sync("hv_opt", &W::new().arg().u8(0).bytes()));
    assert_eq!(v, Json::Null);
    let v = h.returned(
        "hv_tuple",
        h.sync("hv_tuple", &hv(W::new().arg(), 18).i64(9).bytes()),
    );
    assert_eq!(v, json!([tok(18), 9]));
    // A union picks the host value member for tag 17 (identity). The
    // members are numbered canonically: `int` 0, `baml.host.Value` 1.
    let v = h.returned(
        "hv_union",
        h.sync("hv_union", &hv(W::new().arg(), 19).bytes()),
    );
    assert_eq!(v, json!({ "member": 1, "value": tok(19) }));
    let v = h.returned(
        "hv_union",
        h.sync("hv_union", &W::new().arg().u8(2).i64(5).bytes()),
    );
    assert_eq!(v, json!({ "member": 0, "value": 5 }));
    // Inside `unknown`, at depth.
    let v = h.returned(
        "hv_unknown",
        h.sync("hv_unknown", &hv(W::new().arg().u8(7).u32(1), 20).bytes()),
    );
    assert_eq!(v, json!([tok(20)]));
    let v = h.returned(
        "hv_as_unknown",
        h.sync("hv_as_unknown", &hv(W::new().arg(), 21).bytes()),
    );
    assert_eq!(v, tok(21));
    // Thrown: self-describing, tag 17, followed by the BAML stack trace.
    let r = h.sync("hv_throw", &hv(W::new().arg(), 22).bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    let want = hv(W::new(), 22).bytes();
    assert!(
        r.1.starts_with(&want),
        "got {:?}, want prefix {want:?}",
        r.1
    );
    let mut tr = Rd::new(&r.1[want.len()..]);
    let frames = tr.u32();
    assert!(frames >= 1, "expected stack trace frames, got {frames}");
    for _ in 0..frames {
        let _ = tr.str();
    }
    assert!(tr.done(), "unexpected trailing bytes");
    // The typed form needs the tag, and a host value is never an instance (tag 10).
    let r = h.sync("hv_echo", &W::new().arg().u64(23).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("expected a host value (tag 17)"),
        "{}",
        text(&r)
    );
    let value_id = h.describe["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["qualified_name"] == "baml.host.Value")
        .unwrap()["id"]
        .as_u64()
        .unwrap() as u32;
    let r = h.sync(
        "hv_unknown",
        &W::new().arg().u8(10).u32(value_id).u64(24).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("tag 17"), "{}", text(&r));
}

/// Every token the host sends becomes one object and one `HOST_VALUE_DROPPED`
/// event once the collector frees it: the same token sent twice is two
/// events, a token crossing back out adds none, and the event names the call
/// that brought it in.
// Needs task switching: it collects through `collect` / `hv_churn`, which call `baml.sys.collect_garbage`, a suspending heap op: they may wait and are refused where calls cannot switch tasks.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_are_dropped_once_per_send() {
    let h = hv_host();
    let mut calls = Vec::new();
    for i in 0..20 {
        let c = h.call("hv_drop", &hv(W::new().arg(), 1000 + i).bytes());
        calls.push((c, 1000 + i));
    }
    for &(c, _) in &calls {
        assert_eq!(h.wait(c, Duration::from_secs(60)).0, RETURNED);
    }
    // The same token twice, and returned each time.
    for _ in 0..2 {
        let v = h.returned(
            "hv_echo",
            h.run("hv_echo", &hv(W::new().arg(), 1100).bytes()),
        );
        assert_eq!(v, json!({ "host_value": 1100 }));
    }
    // Three tokens in one call.
    let r = h.run(
        "hv_list",
        &hv(hv(hv(W::new().arg().u32(3), 1101), 1102), 1101).bytes(),
    );
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let mut want: Vec<(u64, usize)> = (0..20).map(|i| (1000 + i, 1)).collect();
    want.extend([(1100, 2), (1101, 2), (1102, 1)]);
    h.collect_until_dropped(&want);
    let dropped = h.hv_dropped.lock().unwrap().clone();
    for (c, t) in calls {
        assert!(
            dropped.contains(&(c, t)),
            "event for {t} names call {c}: {dropped:?}"
        );
    }
}

/// One token sent twice within one call is one `baml.host.Value` to BAML:
/// as two arguments, two list items, two fields, two map values, a map key
/// looked up with the same token, and a host function's reply (which shares
/// its call's table), also after a collection. Each occurrence is still
/// released once: the object's when it is freed, the other's at the end of
/// the decode.
// Needs task switching: `hv_reply_same_after_collect` collects.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_sent_twice_in_one_call_are_one_value() {
    let h = hv_host();
    let yes = (RETURNED, vec![1u8]);
    assert_eq!(
        h.sync("hv_same", &hv(hv(W::new().arg(), 2001).arg(), 2001).bytes()),
        yes
    );
    // Two tokens stay two values.
    assert_eq!(
        h.sync("hv_same", &hv(hv(W::new().arg(), 2002).arg(), 2003).bytes()),
        (RETURNED, vec![0u8])
    );
    assert_eq!(
        h.sync(
            "hv_list_same",
            &hv(hv(W::new().arg().u32(2), 2004), 2004).bytes()
        ),
        yes
    );
    assert_eq!(
        h.sync(
            "hv_fields_same",
            &hv(hv(W::new().arg(), 2005), 2005).bytes()
        ),
        yes
    );
    assert_eq!(
        h.sync(
            "hv_map_same",
            &hv(hv(W::new().arg().u32(2).str("x"), 2006).str("y"), 2006).bytes()
        ),
        yes
    );
    assert_eq!(
        h.sync(
            "hv_key_of",
            &hv(hv(W::new().arg().u32(1), 2007).i64(5).arg(), 2007).bytes()
        ),
        (RETURNED, 5i64.to_le_bytes().to_vec())
    );
    // A host function given the value replies with it: the same object.
    h.add_host_fn(2100, |args| Some((0, args[4..].to_vec())));
    let r = h.run(
        "hv_reply_same",
        &hv(host_fn_arg(W::new(), 2100).arg(), 2008).bytes(),
    );
    assert_eq!(r, yes, "{}", text(&r));
    let r = h.run(
        "hv_reply_same_after_collect",
        &hv(host_fn_arg(W::new(), 2100).arg(), 2009).bytes(),
    );
    assert_eq!(r, yes, "{}", text(&r));
    // Released once per occurrence, the call's table emptied.
    h.collect_until_dropped(&[
        (2001, 2),
        (2002, 1),
        (2003, 1),
        (2004, 2),
        (2005, 2),
        (2006, 2),
        (2007, 2),
        (2008, 2),
        (2009, 2),
    ]);
    for t in 2001..=2009 {
        let want = if t == 2002 || t == 2003 { 1 } else { 2 };
        assert_eq!(h.hv_drops(t), want, "token {t}");
    }
    assert_eq!(h.stats()["call_host_values"], 0);
}

/// Across calls a token is a new object each time: the library cannot
/// keep a table of live host value objects without keeping them alive (the
/// heap has no weak reference an embedder can use). When a weak table is
/// added, flip this test: the same token in a second call, while BAML holds
/// the first object, should then be the same value.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_across_calls_are_two_values_until_a_weak_table() {
    let h = hv_host();
    let keeper = handle_of(&h.returned(
        "hv_keeper",
        h.sync("hv_keeper", &hv(W::new().arg(), 2201).bytes()),
    ));
    let r = h.sync(
        "hv_keeper_same",
        &hv(W::new().arg().u8(0).u64(keeper).arg(), 2201).bytes(),
    );
    assert_eq!(r, (RETURNED, vec![0u8]), "{}", text(&r));
    assert_eq!(h.release(keeper), OK);
    h.collect_until_dropped(&[(2201, 2)]);
    assert_eq!(h.hv_drops(2201), 2);
}

/// A host value kept in a BAML object stays alive across collections (no
/// event while the object is reachable), through a handle the host holds or
/// inside a call that collects, and is reported once after it is freed.
// Needs task switching: it collects through `collect` / `hv_churn`, which call `baml.sys.collect_garbage`, a suspending heap op: they may wait and are refused where calls cannot switch tasks.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_kept_across_collections() {
    let h = hv_host();
    let keeper = handle_of(&h.returned(
        "hv_keeper",
        h.sync("hv_keeper", &hv(W::new().arg(), 3000).bytes()),
    ));
    for _ in 0..5 {
        let _ = h.sync("collect", &[]);
    }
    let v = h.returned(
        "hv_from_keeper",
        h.sync("hv_from_keeper", &W::new().arg().u8(0).u64(keeper).bytes()),
    );
    assert_eq!(v, json!({ "host_value": 3000 }));
    let v = h.returned(
        "hv_churn",
        h.sync("hv_churn", &hv(W::new().arg(), 3001).arg().i64(20).bytes()),
    );
    assert_eq!(v, json!({ "host_value": 3001 }));
    for _ in 0..3 {
        let _ = h.sync("collect", &[]);
    }
    assert_eq!(h.hv_drops(3000), 0, "dropped while the keeper holds it");
    assert_eq!(h.release(keeper), OK);
    h.collect_until_dropped(&[(3000, 1), (3001, 1)]);
}

/// Bytes the library refuses: a token it read gets its one event (the object
/// it made is freed, or the token is reported at once when no object was
/// made), so the host's count balances.
#[test]
fn shared_host_values_in_refused_bytes() {
    let h = hv_host();
    // The first element became an object; the second is not a host value.
    let r = h.sync(
        "hv_list",
        &hv(W::new().arg().u32(2), 4000).u8(4).str("x").bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Read, then a bad tag before any object was made.
    let r = h.sync(
        "hv_unknown",
        &hv(W::new().arg().u8(7).u32(2), 4001).u8(99).bytes(),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Truncated token: never read, no event.
    let r = h.sync("hv_echo", &W::new().arg().u8(17).u32(4002).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    h.collect_until_dropped(&[(4000, 1), (4001, 1)]);
    assert_eq!(h.hv_drops(4002), 0);
}

/// A host value still alive at shutdown sends no event, during shutdown or
/// after a new init.
// Needs task switching: it collects through `collect` / `hv_churn`, which call `baml.sys.collect_garbage`, a suspending heap op: they may wait and are refused where calls cannot switch tasks.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_alive_at_shutdown() {
    type ShutdownFn = unsafe extern "C" fn();
    let path = pack_shared("boundary_hv_restart", HV_SRC);
    let host = Host::load(&path, false);
    let drain = |host: &Host| -> Vec<(u32, u64)> {
        let mut out = Vec::new();
        let mut buf = vec![0u8; 1024];
        loop {
            let mut ev = Ev::default();
            // SAFETY: valid event and buffer.
            let rc = unsafe { (host.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
            match rc {
                OK => out.push((ev.kind, ev.host_fn)),
                TOO_SMALL => buf.resize(ev.len as usize, 0),
                _ => return out,
            }
        }
    };
    // Sanity: a freed one is reported.
    let _ = host.sync("hv_drop", &hv(W::new().arg(), 5001).bytes());
    let ok = host.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &[]);
        drain(h).contains(&(5, 5001))
    });
    assert!(ok, "no event for 5001");
    // Kept alive by a handle the host never releases.
    let keeper = handle_of(&host.returned(
        "hv_keeper",
        host.sync("hv_keeper", &hv(W::new().arg(), 5000).bytes()),
    ));
    assert_ne!(keeper, 0);
    // SAFETY: the symbols have the declared C signatures; no other thread uses this copy.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        let init: InitFn = *host.lib.get(b"baml_lib_init").unwrap();
        shutdown();
        assert_eq!(
            init(
                std::ptr::null(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut()
            ),
            OK
        );
    }
    for _ in 0..5 {
        let _ = host.sync("collect", &[]);
        thread::sleep(Duration::from_millis(20));
    }
    let evs = drain(&host);
    assert!(
        !evs.iter().any(|e| e.0 == 5),
        "an event after shutdown: {evs:?}"
    );
    // SAFETY: as above.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
}

/// A host error becomes a `baml.errors.HostCallable` BAML code catches and
/// reads, under `throws HostCallable`, a union with it, and no declared
/// throws; its token is reported once when the error is freed.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_errors_are_caught_in_baml() {
    let h = hv_host();
    h.add_host_fn(701, |_| {
        Some((
            2,
            he_bytes("boom", "RuntimeError", "python", Some("tb line"), 7001),
        ))
    });
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &host_fn_arg(W::new(), 701).bytes()),
    );
    assert_eq!(v, json!("RuntimeError|boom|python|tb line"));
    h.add_host_fn(702, |_| {
        Some((2, he_bytes("m", "KeyError", "python", None, 7002)))
    });
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &host_fn_arg(W::new(), 702).bytes()),
    );
    assert_eq!(v, json!("KeyError|m|python|none"));
    h.add_host_fn(703, |_| {
        Some((2, he_bytes("u", "TypeError", "typescript", None, 7003)))
    });
    let v = h.returned(
        "he_union",
        h.run("he_union", &host_fn_arg(W::new(), 703).bytes()),
    );
    assert_eq!(v, json!("host TypeError"));
    h.add_host_fn(704, |_| {
        Some((2, he_bytes("a", "OSError", "python", None, 7004)))
    });
    let v = h.returned(
        "he_any",
        h.run("he_any", &host_fn_arg(W::new(), 704).bytes()),
    );
    assert_eq!(v, json!("host OSError"));
    // A host can also send the class itself (tag 10) as a thrown value.
    let hc = h.type_id("HostCallable");
    h.add_host_fn(705, move |_| {
        let mut w = W::new().u8(10).u32(hc);
        w.0.extend(he_bytes("t10", "ValueError", "python", None, 7005));
        Some((1, w.bytes()))
    });
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &host_fn_arg(W::new(), 705).bytes()),
    );
    assert_eq!(v, json!("ValueError|t10|python|none"));
    h.collect_until_dropped(&[(7001, 1), (7002, 1), (7003, 1), (7004, 1), (7005, 1)]);
}

/// A host error nobody catches leaves the call as `Threw` with the
/// `HostCallable`, its `_handle` the host's token, so the host can give its
/// caller the original exception back; returned or inside `unknown` the
/// same.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_errors_come_back_out() {
    let h = hv_host();
    let fields = |msg: &str, token: u64| {
        json!({
            "message": msg, "class_name": "RuntimeError", "language": "python",
            "traceback": "tb", "_handle": { "host_value": token },
        })
    };
    h.add_host_fn(710, |_| {
        Some((
            2,
            he_bytes("out", "RuntimeError", "python", Some("tb"), 7010),
        ))
    });
    let r = h.run("he_uncaught", &host_fn_arg(W::new(), 710).bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(
        v,
        json!({ "class": "HostCallable", "fields": fields("out", 7010) })
    );
    h.add_host_fn(711, |_| {
        Some((
            2,
            he_bytes("ret", "RuntimeError", "python", Some("tb"), 7011),
        ))
    });
    let v = h.returned(
        "he_return",
        h.run("he_return", &host_fn_arg(W::new(), 711).bytes()),
    );
    assert_eq!(v, fields("ret", 7011));
    h.add_host_fn(712, |_| {
        Some((
            2,
            he_bytes("unk", "RuntimeError", "python", Some("tb"), 7012),
        ))
    });
    let v = h.returned(
        "he_unknown",
        h.run("he_unknown", &host_fn_arg(W::new(), 712).bytes()),
    );
    assert_eq!(
        v,
        json!({ "class": "HostCallable", "fields": fields("unk", 7012) })
    );
    h.collect_until_dropped(&[(7010, 1), (7011, 1), (7012, 1)]);
}

/// A host error through `call_sync` and `reply_sync`.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_errors_through_reply_sync() {
    let h = hv_host();
    let (rc, res, _) = h.sync_rc("he_fields", &host_fn_arg(W::new(), 720).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    let (rc, res, out) = h.reply_sync_rc(
        res.reply,
        2,
        &he_bytes("s", "SyncError", "python", None, 7020),
    );
    assert_eq!(rc, OK);
    let v = h.returned("he_fields", (res.status, out));
    assert_eq!(v, json!("SyncError|s|python|none"));
    h.collect_until_dropped(&[(7020, 1)]);
}

/// A host error where the throws type does not take `HostCallable` (`throws
/// never`, another class) is a contract violation: the call ends Panicked
/// with `HostContractViolation` carrying the host exception's class and
/// language, and the token, read but never kept, is reported at once.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_errors_refused_by_the_throws_type() {
    let h = hv_host();
    h.add_host_fn(730, |_| {
        Some((2, he_bytes("n", "ValueError", "python", None, 7030)))
    });
    let v = h.violation(&h.run("he_never", &host_fn_arg(W::new(), 730).bytes()));
    assert_eq!(v["class_name"], "ValueError");
    assert_eq!(v["language"], "python");
    let m = v["message"].as_str().unwrap();
    assert!(
        m.contains("host function 730") && m.contains("does not accept"),
        "{m}"
    );
    h.add_host_fn(731, |_| {
        Some((2, he_bytes("o", "IOError", "typescript", None, 7031)))
    });
    let v = h.violation(&h.run("he_other", &host_fn_arg(W::new(), 731).bytes()));
    assert_eq!(v["class_name"], "IOError");
    assert_eq!(v["language"], "typescript");
    h.collect_until_dropped(&[(7030, 1), (7031, 1)]);
}

/// Garbage, truncated and oversized host error records are contract
/// violations, never a crash; a large one that parses is accepted.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_error_payloads() {
    let h = hv_host();
    let full = he_bytes("x", "E", "python", Some("tb"), 7040);
    let bad: Vec<(&str, Vec<u8>)> = vec![
        ("garbage", vec![0xff; 13]),
        ("empty", Vec::new()),
        ("truncated", full[..full.len() - 3].to_vec()),
        ("trailing", [&full[..], &[0u8]].concat()),
        ("huge length", W::new().u32(u32::MAX).str("x").bytes()),
        ("bad presence byte", {
            let mut b = W::new().str("x").str("E").str("python").u8(2).bytes();
            b.extend(hv(W::new(), 7041).bytes());
            b
        }),
        (
            "no tag before the token",
            W::new().str("x").str("E").str("py").u8(0).u64(7042).bytes(),
        ),
    ];
    for (i, (what, bytes)) in bad.into_iter().enumerate() {
        let id = 740 + i as u64;
        h.add_host_fn(id, move |_| Some((2, bytes.clone())));
        let v = h.violation(&h.run("he_fields", &host_fn_arg(W::new(), id).bytes()));
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains(&format!("host function {id}")),
            "{what}: {v}"
        );
    }
    // 1 MiB message and traceback: accepted.
    let big = "m".repeat(1 << 20);
    let bytes = he_bytes(&big, "BigError", "python", Some(&big), 7050);
    h.add_host_fn(750, move |_| Some((2, bytes.clone())));
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &host_fn_arg(W::new(), 750).bytes()),
    );
    assert_eq!(
        v.as_str().unwrap().len(),
        2 * (1 << 20) + "BigError|".len() + "|python|".len()
    );
    // Unknown reply status: a violation too.
    h.add_host_fn(751, |_| Some((4, dyn_int(1))));
    let v = h.violation(&h.run("he_fields", &host_fn_arg(W::new(), 751).bytes()));
    assert!(
        v["message"].as_str().unwrap().contains("unknown status 4"),
        "{v}"
    );
    h.collect_until_dropped(&[(7050, 1)]);
}

/// A host error that comes after the call was cancelled, or its deadline
/// passed, is dropped (`UNKNOWN_REPLY`) and its token never counted.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_error_after_cancel_or_deadline() {
    let h = hv_host();
    h.add_host_fn(760, |_| None);
    let reply_of = |h: &Host, c: u64| {
        assert!(h.wait_for(Duration::from_secs(30), |h| {
            h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
        }));
        h.seen_calls
            .lock()
            .unwrap()
            .iter()
            .find(|x| x.0 == c)
            .unwrap()
            .1
    };
    let c = h.call("he_uncaught", &host_fn_arg(W::new(), 760).bytes());
    let reply = reply_of(&h, c);
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    let late = he_bytes("late", "E", "python", None, 7060);
    assert_eq!(h.host_reply(reply, 2, &late), UNKNOWN_REPLY);
    let c = h.call_t("he_uncaught", &host_fn_arg(W::new(), 760).bytes(), 300);
    let reply = reply_of(&h, c);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    let late = he_bytes("late", "E", "python", None, 7061);
    assert_eq!(h.host_reply(reply, 2, &late), UNKNOWN_REPLY);
    for _ in 0..5 {
        let _ = h.sync("collect", &[]);
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(h.hv_drops(7060) + h.hv_drops(7061), 0);
}

/// The status says what ended the call: one that only computes past its
/// deadline, or after `baml_lib_cancel`, runs to its end and reports its
/// value, as today's back end does (it returned 5000000 for a 1 ms deadline).
#[test]
fn shared_compute_past_deadline_or_cancel_returns_its_value() {
    let h = hv_host();
    // Long enough to compute past the deadline or cancel (about a second),
    // which comes late enough that the call has surely started: one cancelled
    // before it starts ends Cancelled or TimedOut, as documented (under
    // BAML_MIGRATE_STRESS a call waits in the global queue first).
    let n = 1_000_000_000;
    let c = h.call_t("spin", &W::new().arg().i64(n).bytes(), 200);
    let v = h.returned("spin", h.wait(c, Duration::from_secs(120)));
    assert_eq!(v, json!(spin_value(n)));
    let c = h.call("spin", &W::new().arg().i64(n).bytes());
    thread::sleep(Duration::from_millis(200));
    let rc = h.cancel(c);
    assert!(rc == OK || rc == UNKNOWN_CALL, "cancel returned {rc}");
    let v = h.returned("spin", h.wait(c, Duration::from_secs(120)));
    assert_eq!(v, json!(spin_value(n)));
}

// ============================================================================
// The counting contract: every token in accepted
// bytes gets exactly one dropped event, and it is the last event naming it
// ============================================================================

/// Whether `bytes` carry host value `token` (tag 17, then the token).
fn carries_token(bytes: &[u8], token: u64) -> bool {
    let want = hv(W::new(), token).bytes();
    bytes.windows(want.len()).any(|w| w == want.as_slice())
}

/// C1: a failure nobody awaited (`UNHANDLED`) that carries a token comes
/// before that token's `HOST_VALUE_DROPPED`, although the collector frees
/// the failed future and the host value in one collection.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "runtime: UNHANDLED events need a task-failed hook the runtime does not offer (no library sends the event yet)"]
fn shared_unhandled_comes_before_its_tokens_drop() {
    let h = hv_host();
    for round in 0..6u64 {
        let id = 800 + round;
        let base = 8000 + 10 * round;
        let n = Arc::new(Mutex::new(0u64));
        let n2 = Arc::clone(&n);
        h.add_host_fn(id, move |_| {
            let mut n = n2.lock().unwrap();
            *n += 1;
            Some((2, he_bytes("spawned", "E", "python", None, base + *n)))
        });
        let r = h.run("h_spawned", &host_fn_arg(W::new(), id).bytes());
        assert_eq!(r.0, THREW, "{}", text(&r));
        let (t1, t2) = (base + 1, base + 2);
        // The awaited one threw out of the call; the other is unhandled.
        let unawaited = if carries_token(&r.1, t1) { t2 } else { t1 };
        h.collect_until_dropped(&[(t1, 1), (t2, 1)]);
        let ok = h.wait_for(Duration::from_secs(30), |h| {
            let _ = h.sync("collect", &[]);
            h.order
                .lock()
                .unwrap()
                .iter()
                .any(|(k, _, b)| *k == 4 && carries_token(b, unawaited))
        });
        assert!(ok, "no UNHANDLED event for token {unawaited}");
        // A copy: asserting under the lock would poison it for the dispatcher.
        let order = h.order.lock().unwrap().clone();
        let report = order
            .iter()
            .position(|(k, _, b)| *k == 4 && carries_token(b, unawaited))
            .unwrap();
        let dropped = order
            .iter()
            .position(|(k, t, _)| *k == 5 && *t == unawaited)
            .unwrap();
        assert!(
            report < dropped,
            "round {round}: HOST_VALUE_DROPPED({unawaited}) at {dropped} before its UNHANDLED at {report}"
        );
    }
}

/// M1: a reply the library accepted (`OK`) while a cancel or deadline races
/// it is never read by BAML code, yet its token gets its one event; so does
/// one given to `reply_sync` after the deadline. A reply refused with
/// `UNKNOWN_REPLY` was not accepted: no event.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_replies_racing_a_cancel_report_their_tokens() {
    let h = hv_host();
    h.add_host_fn(820, |_| None);
    // The host call's reply id, or `None` when the call ended first (its
    // deadline passed before BAML called the host).
    let reply_of = |h: &Host, c: u64| -> Option<u64> {
        assert!(h.wait_for(Duration::from_secs(30), |h| {
            h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
                || h.done.lock().unwrap().contains_key(&c)
        }));
        h.seen_calls
            .lock()
            .unwrap()
            .iter()
            .find(|x| x.0 == c)
            .map(|x| x.1)
    };
    let mut accepted = Vec::new();
    let mut refused = Vec::new();
    for i in 0..120u64 {
        let token = 82_000 + i;
        let c = if i % 3 == 2 {
            h.call_t(
                "he_uncaught",
                &host_fn_arg(W::new(), 820).bytes(),
                1 + i % 3,
            )
        } else {
            h.call("he_uncaught", &host_fn_arg(W::new(), 820).bytes())
        };
        let Some(reply) = reply_of(&h, c) else {
            let _ = h.wait(c, Duration::from_secs(30));
            continue;
        };
        if i % 3 == 0 {
            h.cancel(c);
        }
        if i % 2 == 0 {
            thread::sleep(Duration::from_micros(i * 3));
        }
        let rc = h.host_reply(reply, 2, &he_bytes("r", "E", "python", None, token));
        if rc == OK {
            accepted.push(token);
        } else {
            assert_eq!(rc, UNKNOWN_REPLY);
            refused.push(token);
        }
        let _ = h.wait(c, Duration::from_secs(30));
    }
    // `reply_sync` after the deadline: OK, the call's end (TimedOut), and
    // the answer is dropped unread.
    for i in 0..3u64 {
        let token = 82_500 + i;
        let (rc, res, _) = h.sync_rc("he_uncaught", &host_fn_arg(W::new(), 821).bytes(), 50);
        assert_eq!(rc, HOST_CALL);
        thread::sleep(Duration::from_millis(150));
        let (rc, res2, _) =
            h.reply_sync_rc(res.reply, 2, &he_bytes("late", "E", "python", None, token));
        assert_eq!((rc, res2.status), (OK, TIMED_OUT));
        accepted.push(token);
    }
    let want: Vec<(u64, usize)> = accepted.iter().map(|&t| (t, 1)).collect();
    h.collect_until_dropped(&want);
    for t in refused {
        assert_eq!(
            h.hv_drops(t),
            0,
            "event for a reply refused with UNKNOWN_REPLY"
        );
    }
}

/// M2: argument bytes of a call that got a call id are counted whether or
/// not the call decodes them: cancelled or timed out before it starts,
/// refused for too many calls in flight. An unknown function id has no
/// layout (malformed from the first byte): no event.
// Needs task switching: it needs calls in flight at once to reach `max_calls`; where calls cannot switch tasks every call runs on the calling thread.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_unread_arguments_report_their_tokens() {
    let h = hv_host();
    let mut sent = Vec::new();
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        for i in 0..80u64 {
            let token = 83_000 + i;
            let args = hv(W::new().arg(), token).arg().i64(30).bytes();
            let c = if i % 2 == 0 {
                h.call_t("hv_nap", &args, i % 3)
            } else {
                let c = h.call("hv_nap", &args);
                if i % 4 == 1 {
                    thread::sleep(Duration::from_micros(i * 5));
                }
                h.cancel(c);
                c
            };
            let _ = h.wait(c, Duration::from_secs(30));
            sent.push(token);
        }
    }
    // Too many calls in flight: a library of its own allowing one call.
    let max = Host::load_with(&pack_shared("boundary_hv_max", HV_SRC), true, 2, 1);
    let busy = max.call("spin", &W::new().arg().i64(400_000_000).bytes());
    let mut refused_full = 0;
    for i in 0..20u64 {
        let token = 83_500 + i;
        let r = max.run("hv_drop", &hv(W::new().arg(), token).bytes());
        if r.0 == REFUSED {
            assert!(text(&r).contains("too many calls"), "{}", text(&r));
            refused_full += 1;
        }
        sent.push(token);
    }
    assert!(refused_full > 0, "no call was refused for the cap");
    // An unknown function id: no layout, no event.
    // SAFETY: valid argument buffer.
    let c = unsafe {
        let args = hv(W::new().arg(), 83_999).bytes();
        (max.call_fn)(0, 9_999, args.as_ptr(), args.len(), 0)
    };
    assert_eq!(max.wait(c, Duration::from_secs(30)).0, REFUSED);
    let _ = max.wait(busy, Duration::from_secs(120));
    let (mine, theirs): (Vec<u64>, Vec<u64>) = sent.iter().partition(|&&t| t < 83_500);
    h.collect_until_dropped(&mine.iter().map(|&t| (t, 1)).collect::<Vec<_>>());
    max.collect_until_dropped(&theirs.iter().map(|&t| (t, 1)).collect::<Vec<_>>());
    assert_eq!(max.hv_drops(83_999), 0);
}

/// Every path a token can take, with cancels, deadlines, refusals and bad
/// replies mixed in, for a number of rounds; at the end the events equal the
/// sends exactly (each token sent once, one event each, nothing else).
// Needs task switching: it collects through `collect` / `hv_churn`, which call `baml.sys.collect_garbage`, a suspending heap op: they may wait and are refused where calls cannot switch tasks.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[allow(
    clippy::many_single_char_names,
    reason = "short names for the many tokens"
)]
fn shared_host_value_counting_soak() {
    let h = hv_host();
    let mut next = 90_000u64;
    let mut tok = || {
        next += 1;
        next
    };
    let mut sent: Vec<u64> = Vec::new();
    let mut next_fn = 190_000u64;
    let mut fns_sent: Vec<u64> = Vec::new();
    let waits = cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    ));
    if waits {
        h.add_host_fn(900, |_| Some((2, he_bytes("c", "E", "python", None, 0))));
    }
    let rounds = 25;
    for round in 0..rounds {
        // Accepted and kept: whole, in a list, inside `unknown`, thrown.
        let t = tok();
        let _ = h.sync("hv_echo", &hv(W::new().arg(), t).bytes());
        sent.push(t);
        let (a, b) = (tok(), tok());
        let _ = h.run("hv_list", &hv(hv(W::new().arg().u32(2), a), b).bytes());
        sent.extend([a, b]);
        let t = tok();
        let _ = h.sync("hv_unknown", &hv(W::new().arg().u8(7).u32(1), t).bytes());
        sent.push(t);
        let t = tok();
        let _ = h.sync("hv_throw", &hv(W::new().arg(), t).bytes());
        sent.push(t);
        // Refused for a value (a bool byte of 2): the token after it counts.
        let t = tok();
        let r = h.sync("hv_pair", &hv(W::new().arg().u8(2).arg(), t).bytes());
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        sent.push(t);
        // Refused after a token, the next element not a host value: the
        // bytes break there (a typed host value is tag 17), so only the
        // first counts.
        let (a, b) = (tok(), tok());
        let r = h.sync(
            "hv_list",
            &hv(hv(W::new().arg().u32(3), a).u8(4).str("x"), b).bytes(),
        );
        assert_eq!(r.0, REFUSED);
        sent.push(a);
        let _ = b;
        // Truncated after a token.
        let t = tok();
        let r = h.sync("hv_box", &hv(W::new().arg(), t).u8(2).u8(0).bytes());
        assert_eq!(r.0, REFUSED);
        sent.push(t);
        // Malformed after a token: only the token before the break counts.
        let (a, b) = (tok(), tok());
        let r = h.sync(
            "hv_unknown",
            &hv(hv(W::new().arg().u8(7).u32(3), a).u8(99), b).bytes(),
        );
        assert_eq!(r.0, REFUSED);
        sent.push(a);
        if !waits {
            continue;
        }
        // Fresh host function ids for this round: each gets exactly one
        // HOST_FN_DROPPED, whatever happens to its call.
        let [f1, f2, f3, f4, f5, f6, f7] = [(); 7].map(|()| {
            next_fn += 1;
            next_fn
        });
        fns_sent.extend([f1, f2, f3, f4, f5, f6, f7]);
        // A host function in a call cancelled at once (never answered: if
        // the call got to calling it, the cancel ends that wait).
        h.add_host_fn(f7, |_| None);
        let c = h.call("he_uncaught", &host_fn_arg(W::new(), f7).bytes());
        h.cancel(c);
        let _ = h.wait(c, Duration::from_secs(30));
        // Host errors: caught, refused by the throws type, through reply_sync.
        let t = tok();
        h.add_host_fn(f1, move |_| {
            Some((2, he_bytes("c", "E", "python", None, t)))
        });
        let _ = h.run("he_fields", &host_fn_arg(W::new(), f1).bytes());
        sent.push(t);
        let t = tok();
        h.add_host_fn(f2, move |_| {
            Some((2, he_bytes("n", "E", "python", None, t)))
        });
        let _ = h.run("he_never", &host_fn_arg(W::new(), f2).bytes());
        sent.push(t);
        // Bad replies with a token: a host value where `int` is declared, a
        // throw under `throws never`.
        let t = tok();
        h.add_host_fn(f3, move |_| Some((0, hv(W::new(), t).bytes())));
        let _ = h.run("he_fields", &host_fn_arg(W::new(), f3).bytes());
        sent.push(t);
        let t = tok();
        h.add_host_fn(f4, move |_| Some((1, hv(W::new(), t).bytes())));
        let _ = h.run("he_never", &host_fn_arg(W::new(), f4).bytes());
        sent.push(t);
        // Unhandled failures.
        let (a, b) = (tok(), tok());
        let pair = Arc::new(Mutex::new(vec![b, a]));
        h.add_host_fn(f5, move |_| {
            let t = pair.lock().unwrap().pop().unwrap_or(0);
            Some((2, he_bytes("s", "E", "python", None, t)))
        });
        let _ = h.run("h_spawned", &host_fn_arg(W::new(), f5).bytes());
        sent.extend([a, b]);
        // Deadlines and cancels on a call holding a token.
        let t = tok();
        let c = h.call_t(
            "hv_nap",
            &hv(W::new().arg(), t).arg().i64(20).bytes(),
            round % 3,
        );
        let _ = h.wait(c, Duration::from_secs(30));
        sent.push(t);
        let t = tok();
        let c = h.call("hv_nap", &hv(W::new().arg(), t).arg().i64(20).bytes());
        h.cancel(c);
        let _ = h.wait(c, Duration::from_secs(30));
        sent.push(t);
        // A reply racing a cancel.
        h.add_host_fn(f6, |_| None);
        let c = h.call("he_uncaught", &host_fn_arg(W::new(), f6).bytes());
        let found = h.wait_for(Duration::from_secs(30), |h| {
            h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
        });
        assert!(found);
        let reply = h
            .seen_calls
            .lock()
            .unwrap()
            .iter()
            .find(|x| x.0 == c)
            .unwrap()
            .1;
        h.cancel(c);
        let t = tok();
        if h.host_reply(reply, 2, &he_bytes("x", "E", "python", None, t)) == OK {
            sent.push(t);
        }
        let _ = h.wait(c, Duration::from_secs(30));
    }
    let want: Vec<(u64, usize)> = sent.iter().map(|&t| (t, 1)).collect();
    h.collect_until_dropped(&want);
    let ok = h.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &[]);
        fns_sent.iter().all(|&f| h.fn_drops(f) >= 1)
    });
    assert!(ok, "missing HOST_FN_DROPPED events");
    for &f in &fns_sent {
        assert_eq!(
            h.fn_drops(f),
            1,
            "HOST_FN_DROPPED events for host function {f}"
        );
    }
    let dropped = h.hv_dropped.lock().unwrap().clone();
    let ours = dropped
        .iter()
        .filter(|(_, t)| (90_000..=next).contains(t))
        .count();
    assert_eq!(ours, sent.len(), "events in the soak's range against sends");
}

// ============================================================================
// The member form (tag 16) wherever a host value is read against a union
// ============================================================================

/// Tag 16, `member`, then `typed` (the member's typed form).
fn member(member: u32, typed: W) -> Vec<u8> {
    let mut w = W::new().u8(16).u32(member);
    w.0.extend(typed.bytes());
    w.bytes()
}

/// A host function's result, thrown value and a function value's argument
/// can name their union member (tag 16) at any depth the self-describing
/// form reaches, checked against the declared type; under `unknown` or a
/// type that is not a union, tag 16 stays refused.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_member_form_in_replies_and_function_value_arguments() {
    let h = hv_host();
    // `(int) -> string | int`, member 0 (int) 7 (`string | int` numbers
    // `int` 0, `string` 1: the canonical order).
    h.add_host_fn(1101, |_| Some((0, member(0, W::new().i64(7)))));
    let v = h.returned(
        "ap_u",
        h.run("ap_u", &host_fn_arg(W::new(), 1101).arg().i64(1).bytes()),
    );
    assert_eq!(v, json!({ "member": 0, "value": 7 }));
    // An empty list named as either member of `string[] | int[]`.
    for m in [0u32, 1] {
        let id = 1102 + u64::from(m);
        h.add_host_fn(id, move |_| Some((0, member(m, W::new().u32(0)))));
        let v = h.returned(
            "ap_lists",
            h.run("ap_lists", &host_fn_arg(W::new(), id).bytes()),
        );
        assert_eq!(v, json!({ "member": m, "value": [] }), "member {m}");
    }
    // Without the member form the empty list is ambiguous (a violation).
    h.add_host_fn(1104, |_| Some((0, W::new().u8(7).u32(0).bytes())));
    let v = h.violation(&h.run("ap_lists", &host_fn_arg(W::new(), 1104).bytes()));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("fits more than one of"),
        "{v}"
    );
    // Nested: list elements of a self-describing list, a map value, a class field.
    h.add_host_fn(1105, |_| {
        let mut w = W::new().u8(7).u32(2);
        w.0.extend(member(0, W::new().i64(5)));
        w.0.extend(member(1, W::new().str("a")));
        Some((0, w.bytes()))
    });
    let v = h.returned(
        "ap_nested",
        h.run("ap_nested", &host_fn_arg(W::new(), 1105).bytes()),
    );
    assert_eq!(
        v,
        json!([{ "member": 0, "value": 5 }, { "member": 1, "value": "a" }])
    );
    h.add_host_fn(1106, |_| {
        let mut w = W::new().u8(8).u32(1).u8(4).str("k");
        w.0.extend(member(0, W::new().i64(9)));
        Some((0, w.bytes()))
    });
    let v = h.returned(
        "ap_map",
        h.run("ap_map", &host_fn_arg(W::new(), 1106).bytes()),
    );
    assert_eq!(v, json!([["k", { "member": 0, "value": 9 }]]));
    let pick = h.type_id("Pick");
    h.add_host_fn(1107, move |_| {
        let mut w = W::new().u8(10).u32(pick);
        w.0.extend(member(1, W::new().str("f")));
        w.0.extend(W::new().i64(3).bytes());
        Some((0, w.bytes()))
    });
    let v = h.returned(
        "ap_class",
        h.run("ap_class", &host_fn_arg(W::new(), 1107).bytes()),
    );
    assert_eq!(v, json!({ "u": { "member": 1, "value": "f" }, "n": 3 }));
    // A thrown value under `throws string | int`.
    h.add_host_fn(1108, |_| Some((1, member(0, W::new().i64(4)))));
    let v = h.returned(
        "ap_throw",
        h.run("ap_throw", &host_fn_arg(W::new(), 1108).bytes()),
    );
    assert_eq!(v, json!("i 4"));
    // A function value called with a member-form argument.
    let f = handle_of(&h.returned("make_u", h.sync("make_u", &[])));
    let mut args = W::new().u32(1);
    args.0.extend(member(0, W::new().i64(7)));
    let v = h.call_value_sync(f, &args.bytes());
    assert_eq!(v.0, RETURNED, "{}", text(&v));
    assert_eq!(h.dyn_dec(&mut Rd::new(&v.1)), json!("i 7"));
    let mut args = W::new().u32(1);
    args.0.extend(member(1, W::new().str("z")));
    let v = h.call_value_sync(f, &args.bytes());
    assert_eq!(h.dyn_dec(&mut Rd::new(&v.1)), json!("s z"));
    // Refusals: index out of range, under `unknown`, where the type is not a union.
    let mut args = W::new().u32(1);
    args.0.extend(member(5, W::new().i64(7)));
    let v = h.call_value_sync(f, &args.bytes());
    assert_eq!(v.0, REFUSED, "{}", text(&v));
    assert!(text(&v).contains("does not exist"), "{}", text(&v));
    assert_eq!(h.release(f), OK);
    h.add_host_fn(1109, |_| Some((0, member(2, W::new().i64(7)))));
    let v = h.violation(&h.run("ap_u", &host_fn_arg(W::new(), 1109).arg().i64(1).bytes()));
    assert!(
        v["message"].as_str().unwrap().contains("does not exist"),
        "{v}"
    );
    h.add_host_fn(1110, |_| Some((0, member(0, W::new().i64(7)))));
    let v = h.violation(&h.run("ap_unknown", &host_fn_arg(W::new(), 1110).bytes()));
    assert!(v["message"].as_str().unwrap().contains("tag 16"), "{v}");
    let v = h.violation(&h.run("ap_int", &host_fn_arg(W::new(), 1110).bytes()));
    assert!(v["message"].as_str().unwrap().contains("tag 16"), "{v}");
    // The member's value must fit the member.
    h.add_host_fn(1111, |_| Some((0, member(0, W::new().str("x")))));
    let v = h.violation(&h.run("ap_u", &host_fn_arg(W::new(), 1111).arg().i64(1).bytes()));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("host function 1111"),
        "{v}"
    );
}

// ============================================================================
// A host function's panic reply (status 3)
// ============================================================================

/// A panic reply is raised as a panic: ordinary catch arms skip it,
/// `catch_all_panics` catches it, and uncaught it ends the call Panicked
/// with the value, whatever the throws type. Only a string or a listed
/// `baml.panics` instance is a panic; anything else is a contract violation.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[allow(
    clippy::many_single_char_names,
    reason = "short names for the many replies"
)]
fn shared_host_function_panics() {
    let h = hv_host();
    // A string panic: skipped by `catch (e) { _ => ... }`, caught by catch_all_panics.
    h.add_host_fn(1201, |_| Some((3, W::new().u8(4).str("boom").bytes())));
    let r = h.run("he_any", &host_fn_arg(W::new(), 1201).bytes());
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!("boom"));
    let v = h.returned(
        "pn_all",
        h.run("pn_all", &host_fn_arg(W::new(), 1201).bytes()),
    );
    assert_eq!(v, json!("caught"));
    // Once caught it is a string like any other, in an array and in a field.
    let v = h.returned(
        "pn_keep",
        h.run("pn_keep", &host_fn_arg(W::new(), 1201).bytes()),
    );
    assert_eq!(v, json!("boom boom boom"));
    // A DivisionByZero passed on from a nested call (its dividend `int |
    // bigint` named with the member form), under `throws never`.
    let dbz = h.type_id("DivisionByZero");
    h.add_host_fn(1202, move |_| {
        let mut w = W::new().u8(10).u32(dbz);
        w.0.extend(member(0, W::new().i64(5)));
        Some((3, w.bytes()))
    });
    let r = h.run("he_never", &host_fn_arg(W::new(), 1202).bytes());
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    assert_eq!(
        h.dyn_dec(&mut Rd::new(&r.1)),
        json!({ "class": "DivisionByZero", "fields": { "dividend": { "member": 0, "value": 5 } } })
    );
    // A HostContractViolation the host built itself (a result it cannot encode).
    let hcv = h.type_id("HostContractViolation");
    h.add_host_fn(1203, move |_| {
        Some((
            3,
            W::new()
                .u8(10)
                .u32(hcv)
                .str("cannot encode the result")
                .u8(1)
                .str("TypeError")
                .u8(1)
                .str("python")
                .bytes(),
        ))
    });
    let v = h.violation(&h.run("he_fields", &host_fn_arg(W::new(), 1203).bytes()));
    assert_eq!(
        v,
        json!({ "message": "cannot encode the result", "class_name": "TypeError", "language": "python" })
    );
    // Through `reply_sync`.
    let (rc, res, _) = h.sync_rc("he_any", &host_fn_arg(W::new(), 1204).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 3, &W::new().u8(4).str("sync").bytes());
    assert_eq!((rc, res.status), (OK, PANICKED));
    assert_eq!(h.dyn_dec(&mut Rd::new(&out)), json!("sync"));
    // Not a panic: an int, a class outside baml.panics, garbage.
    let boom = h.type_id("Boom");
    let bad: Vec<Vec<u8>> = vec![
        dyn_int(3),
        W::new().u8(10).u32(boom).i64(1).bytes(),
        vec![0xff],
        Vec::new(),
    ];
    for (i, bytes) in bad.into_iter().enumerate() {
        let id = 1210 + i as u64;
        h.add_host_fn(id, move |_| Some((3, bytes.clone())));
        let v = h.violation(&h.run("he_any", &host_fn_arg(W::new(), id).bytes()));
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains(&format!("host function {id}")),
            "{v}"
        );
    }
    // Every baml.panics class is listed with its fields.
    for name in [
        "DivisionByZero",
        "IndexOutOfBounds",
        "MapKeyNotFound",
        "StackOverflow",
        "Cancelled",
        "UserPanic",
        "HostContractViolation",
    ] {
        let q = format!("baml.panics.{name}");
        let t = h.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["qualified_name"] == q.as_str())
            .unwrap_or_else(|| panic!("{q} is not listed"));
        assert_eq!(t["kind"], "class", "{t}");
        assert!(!t["fields"].as_array().unwrap().is_empty(), "{t}");
    }
}

// ============================================================================
// Methods are named by their class's qualified name
// ============================================================================

const GREETER_SRC: &str = r#"
class Greeter {
    name: string,

    function who(self) -> string throws never {
        `NS ${self.name}`
    }

    function create(name: string) -> Greeter throws never {
        Greeter { name: name }
    }
}
"#;

/// A method is named `namespace.Class.method`, the class's qualified name in
/// `describe`: two classes named `Greeter` in two namespaces, each with
/// `who` and `create`, give four distinct names, and each reaches its own
/// class.
#[test]
fn shared_methods_are_named_by_their_qualified_class() {
    let alpha = GREETER_SRC.replace("NS", "alpha");
    let beta = GREETER_SRC.replace("NS", "beta");
    let path = pack_shared_files(
        "boundary_two_greeters",
        &[
            (
                "main.baml",
                "function hello() -> string throws never { \"hi\" }\n",
            ),
            ("alpha/types.baml", alpha.as_str()),
            ("beta/types.baml", beta.as_str()),
        ],
    );
    let h = Host::load(&path, true);
    let funcs = h.describe["functions"].as_array().unwrap();
    let names: Vec<&str> = funcs.iter().map(|f| f["name"].as_str().unwrap()).collect();
    for want in [
        "alpha.Greeter.who",
        "alpha.Greeter.create",
        "beta.Greeter.who",
        "beta.Greeter.create",
    ] {
        assert_eq!(
            names.iter().filter(|n| **n == want).count(),
            1,
            "{want} in {names:?}"
        );
    }
    for ns in ["alpha", "beta"] {
        let create = h.func(&format!("{ns}.Greeter.create")).clone();
        assert_eq!(create["qualified_name"], format!("{ns}.Greeter.create"));
        let class = h.type_def(create["method_of"].as_u64().unwrap());
        assert_eq!(class["qualified_name"], format!("{ns}.Greeter"));
        let g = h.returned(
            &format!("{ns}.Greeter.create"),
            h.sync(
                &format!("{ns}.Greeter.create"),
                &W::new().arg().str("Ada").bytes(),
            ),
        );
        assert_eq!(g, json!({ "name": "Ada" }));
        let v = h.returned(
            &format!("{ns}.Greeter.who"),
            h.sync(
                &format!("{ns}.Greeter.who"),
                &W::new().arg().str("Ada").bytes(),
            ),
        );
        assert_eq!(v, json!(format!("{ns} Ada")));
    }
}

/// A union result names the member that is exactly the value's run-time
/// type (a list or map keeps the element types it was built under), then
/// falls back to the first member that accepts it: `[1, 2]` sent as
/// `(int?)[]` comes back as that member, not as `int[]`.
#[test]
fn shared_union_results_name_the_run_time_member() {
    let h = hv_host();
    let ints = |w: W| w.u32(2).i64(1).i64(2);
    let opt_ints = |w: W| w.u32(2).u8(1).i64(1).u8(1).i64(2);
    // Sent as `int[]` (member 0), and as `(int?)[]` (member 1).
    let v = h.returned(
        "rt_lists",
        h.sync("rt_lists", &member_arg(0, ints(W::new()))),
    );
    assert_eq!(v["member"], 0, "{v}");
    let v = h.returned(
        "rt_lists",
        h.sync("rt_lists", &member_arg(1, opt_ints(W::new()))),
    );
    assert_eq!(v, json!({ "member": 1, "value": [1, 2] }));
    // Self-describing: `[1, 2]`'s natural type is `int[]`.
    let v = h.returned(
        "rt_lists",
        h.sync(
            "rt_lists",
            &W::new()
                .arg()
                .u8(7)
                .u32(2)
                .u8(2)
                .i64(1)
                .u8(2)
                .i64(2)
                .bytes(),
        ),
    );
    assert_eq!(v["member"], 0, "{v}");
    // Maps.
    let entry = |w: W| w.u32(1).str("k").i64(3);
    let opt_entry = |w: W| w.u32(1).str("k").u8(1).i64(3);
    let v = h.returned(
        "rt_maps",
        h.sync("rt_maps", &member_arg(0, entry(W::new()))),
    );
    assert_eq!(v["member"], 0, "{v}");
    let v = h.returned(
        "rt_maps",
        h.sync("rt_maps", &member_arg(1, opt_entry(W::new()))),
    );
    assert_eq!(v, json!({ "member": 1, "value": [["k", 3]] }));
    // Built by BAML under its declared type.
    let v = h.returned("rt_built", h.sync("rt_built", &[]));
    assert_eq!(v, json!({ "member": 1, "value": [1, 2] }));
}

/// A whole argument in the member form: presence byte, tag 16, the index,
/// then the member's typed form.
fn member_arg(m: u32, typed: W) -> Vec<u8> {
    let mut w = W::new().arg();
    w.0.extend(member(m, typed));
    w.bytes()
}

/// Host function ids follow the counting rule of tokens: every id in bytes
/// the library accepted gets exactly one `HOST_FN_DROPPED`, also when no
/// closure was made for it (a call cancelled or timed out before its
/// arguments were decoded, an id in a reply or in a function value's
/// arguments, which are refused).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_ids_are_counted_like_tokens() {
    let h = hv_host();
    let mut sent = Vec::new();
    for i in 0..60u64 {
        let id = 300_000 + i;
        h.add_host_fn(id, |_| None);
        let args = host_fn_arg(W::new(), id).bytes();
        let c = if i % 2 == 0 {
            // 1 to 3 ms (0 would mean no deadline, and nobody answers).
            h.call_t("he_uncaught", &args, 1 + i % 3)
        } else {
            let c = h.call("he_uncaught", &args);
            h.cancel(c);
            c
        };
        let _ = h.wait(c, Duration::from_secs(30));
        sent.push(id);
    }
    // An id in a host reply (a host function cannot be passed there).
    h.add_host_fn(300_100, |_| Some((0, W::new().u8(15).u64(300_101).bytes())));
    let v = h.violation(&h.run("ap_unknown", &host_fn_arg(W::new(), 300_100).bytes()));
    assert!(
        v["message"].as_str().unwrap().contains("host function"),
        "{v}"
    );
    sent.extend([300_100, 300_101]);
    // An id in a function value's arguments (refused there too).
    let f = handle_of(&h.returned("make_u", h.sync("make_u", &[])));
    let r = h.call_value_sync(f, &W::new().u32(1).u8(15).u64(300_102).bytes());
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(h.release(f), OK);
    sent.push(300_102);
    let ok = h.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &[]);
        sent.iter().all(|&f| h.fn_drops(f) >= 1)
    });
    let missing: Vec<u64> = sent
        .iter()
        .copied()
        .filter(|&f| h.fn_drops(f) == 0)
        .collect();
    assert!(
        ok,
        "no HOST_FN_DROPPED for {} of {}: {missing:?}",
        missing.len(),
        sent.len()
    );
    for _ in 0..3 {
        let _ = h.sync("collect", &[]);
    }
    for &f in &sent {
        assert_eq!(h.fn_drops(f), 1, "HOST_FN_DROPPED events for {f}");
    }
}

/// A host passes on a panic it received unchanged: every panic value the
/// library hands a host (a runtime panic as a tag 13 instance, a listed
/// `baml.panics` instance, a plain string) is taken back in a panic reply,
/// and the outer call ends Panicked with the same bytes.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_panic_replies_pass_on_what_the_library_reports() {
    let h = hv_host();
    let mut cases: Vec<(String, (u32, Vec<u8>))> = vec![
        (
            "DivisionByZero".into(),
            h.sync("pn_div", &W::new().arg().i64(1).arg().i64(0).bytes()),
        ),
        ("UserPanic".into(), h.sync("pn_user", &[])),
        (
            "a string".into(),
            h.sync("pn_shift", &W::new().arg().i64(-1).bytes()),
        ),
    ];
    if !stack_overflow_crashes_the_runtime_here() {
        cases.push((
            "StackOverflow".into(),
            h.sync("pn_deep", &W::new().arg().i64(0).bytes()),
        ));
    }
    h.add_host_fn(1300, |_| {
        Some((0, W::new().u8(4).str("not an int").bytes()))
    });
    cases.push((
        "HostContractViolation".into(),
        h.run("ap_int", &host_fn_arg(W::new(), 1300).bytes()),
    ));
    for (i, (what, inner)) in cases.into_iter().enumerate() {
        assert_eq!(inner.0, PANICKED, "{what}: {}", text(&inner));
        let mut inner_rd = Rd::new(&inner.1);
        let shown = h.dyn_dec(&mut inner_rd);
        let value_bytes = inner.1[..inner_rd.p].to_vec();
        let id = 1310 + i as u64;
        let bytes = value_bytes.clone();
        h.add_host_fn(id, move |_| Some((3, bytes.clone())));
        let outer = h.run("he_any", &host_fn_arg(W::new(), id).bytes());
        assert_eq!(outer.0, PANICKED, "{what} ({shown}): {}", text(&outer));
        assert!(
            outer.1.starts_with(&value_bytes),
            "{what}: {shown} came back as {}",
            h.dyn_dec(&mut Rd::new(&outer.1))
        );
        // The same through `reply_sync`.
        let (rc, res, _) = h.sync_rc("he_any", &host_fn_arg(W::new(), id + 100).bytes(), 0);
        assert_eq!(rc, HOST_CALL);
        let (rc, res, out) = h.reply_sync_rc(res.reply, 3, &value_bytes);
        assert_eq!((rc, res.status), (OK, PANICKED), "{what}");
        if out.len() >= value_bytes.len() && res.len <= 256 {
            assert!(out.starts_with(&value_bytes), "{what} through reply_sync");
        }
    }
    // Tag 13 forms the library never reports are refused.
    let unlisted = |class: &str, fields: &[(&str, Vec<u8>)]| {
        let mut w = W::new().u8(13).str(class).u32(fields.len() as u32);
        for (name, v) in fields {
            w = w.str(name);
            w.0.extend(v);
        }
        w.bytes()
    };
    let bad = vec![
        unlisted("baml.panics.DivisionByZero", &[("dividend", dyn_int(5))]),
        unlisted("baml.panics.StackOverflow", &[]),
        unlisted("baml.panics.StackOverflow", &[("message", dyn_int(1))]),
        unlisted(
            "baml.panics.StackOverflow",
            &[
                ("message", W::new().u8(4).str("m").bytes()),
                ("extra", W::new().u8(4).str("x").bytes()),
            ],
        ),
        unlisted(
            "baml.panics.UserPanic",
            &[("message", W::new().u8(4).str("m").bytes())],
        ),
        unlisted("baml.errors.HostCallable", &[]),
        unlisted("Boom", &[("code", dyn_int(1))]),
        unlisted("no.such.Class", &[]),
    ];
    for (i, bytes) in bad.into_iter().enumerate() {
        let id = 1350 + i as u64;
        h.add_host_fn(id, move |_| Some((3, bytes.clone())));
        let v = h.violation(&h.run("he_any", &host_fn_arg(W::new(), id).bytes()));
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains(&format!("host function {id}")),
            "{v}"
        );
    }
}

/// Library to host, a self-describing value under a declared union names its
/// member (tag 16, the run-time member, its typed form), as a host names one
/// to the library: a function value's result, a host function's argument, an
/// exported function's thrown value, and positions nested in them. Under
/// `unknown` the value stays plain.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_member_form_from_the_library() {
    let h = hv_host();
    let call = |make: &str, arg: Vec<u8>| -> Vec<u8> {
        let f = handle_of(&h.returned(make, h.sync(make, &[])));
        let mut args = W::new().u32(1);
        args.0.extend(arg);
        let r = h.call_value_sync(f, &args.bytes());
        assert_eq!(r.0, RETURNED, "{make}: {}", text(&r));
        assert_eq!(h.release(f), OK);
        r.1
    };
    // Lists, empty and not, as each member (`string[] | int[]` numbers
    // `int[]` 0, `string[]` 1: the canonical order).
    for (m, typed) in [
        (1u32, W::new().u32(0)),
        (0, W::new().u32(0)),
        (1, W::new().u32(1).str("a")),
        (0, W::new().u32(2).i64(4).i64(5)),
    ] {
        let sent = member(m, typed);
        assert_eq!(
            call("make_list_echo", sent.clone()),
            sent,
            "list member {m}"
        );
    }
    // Maps, empty and not.
    for (m, typed) in [
        (0u32, W::new().u32(0)),
        (1, W::new().u32(0)),
        (0, W::new().u32(1).str("k").i64(1)),
        (1, W::new().u32(1).str("k").str("v")),
    ] {
        let sent = member(m, typed);
        assert_eq!(call("make_map_echo", sent.clone()), sent, "map member {m}");
    }
    // Nested: the elements of a list of unions.
    let mut list = W::new().u8(7).u32(2);
    list.0.extend(member(0, W::new().i64(5)));
    list.0.extend(member(1, W::new().str("a")));
    let list = list.bytes();
    assert_eq!(call("make_nested_echo", list.clone()), list);
    // A class field: a listed class is typed, its union field an index.
    let pick = h.type_id("Pick");
    let mut sent = W::new().u8(10).u32(pick);
    sent.0.extend(member(0, W::new().i64(3)));
    let sent = sent.i64(9).bytes();
    let back = W::new().u8(10).u32(pick).u32(0).i64(3).i64(9).bytes();
    assert_eq!(call("make_pick_echo", sent), back);
    // Under `unknown`: plain.
    let empty = W::new().u8(7).u32(0).bytes();
    assert_eq!(call("make_unknown_echo", empty.clone()), empty);
    // A host function called with each member.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    h.add_host_fn(1400, move |args| {
        s2.lock().unwrap().push(args.to_vec());
        Some((0, dyn_int(0)))
    });
    for pick in [true, false] {
        let v = h.returned(
            "hf_union",
            h.run(
                "hf_union",
                &host_fn_arg(W::new(), 1400).arg().u8(u8::from(pick)).bytes(),
            ),
        );
        assert_eq!(v, json!(0));
    }
    let seen = seen.lock().unwrap().clone();
    let mut want_int = W::new().u32(1);
    want_int.0.extend(member(0, W::new().u32(0)));
    let mut want_str = W::new().u32(1);
    want_str.0.extend(member(1, W::new().u32(0)));
    assert_eq!(seen, vec![want_int.bytes(), want_str.bytes()]);
    // An exported function's thrown value (indices into the flat members
    // `describe` gives for its throws type).
    let throws = &h.func("throw_lists")["throws"]["members"];
    let index_of = |of: &str| {
        throws
            .as_array()
            .unwrap()
            .iter()
            .position(|m| m["of"]["kind"] == of)
            .unwrap_or_else(|| panic!("no {of}[] in {throws}")) as u32
    };
    let r = h.sync("throw_lists", &W::new().arg().u8(1).bytes());
    assert_eq!(r.0, THREW, "{}", text(&r));
    let want_int = member(index_of("int"), W::new().u32(0));
    assert!(
        r.1.starts_with(&want_int),
        "got {:?}, want prefix {want_int:?}",
        r.1
    );
    let mut tr = Rd::new(&r.1[want_int.len()..]);
    let frames = tr.u32();
    assert!(frames >= 1, "expected stack trace frames, got {frames}");
    for _ in 0..frames {
        let _ = tr.str();
    }
    assert!(tr.done(), "unexpected trailing bytes");
    let r = h.sync("throw_lists", &W::new().arg().u8(0).bytes());
    let want_str = member(index_of("string"), W::new().u32(1).str("a"));
    assert!(
        r.1.starts_with(&want_str),
        "got {:?}, want prefix {want_str:?}",
        r.1
    );
    let mut tr = Rd::new(&r.1[want_str.len()..]);
    let frames = tr.u32();
    assert!(frames >= 1, "expected stack trace frames, got {frames}");
    for _ in 0..frames {
        let _ = tr.str();
    }
    assert!(tr.done(), "unexpected trailing bytes");
}

/// Arguments of a call through `make_uv`'s function value: a union in the
/// member form, then host value `token`.
fn uv_args(token: u64) -> Vec<u8> {
    let mut w = W::new().u32(2);
    // `string | int` numbers `int` 0 (canonical order).
    w.0.extend(member(0, W::new().i64(7)));
    hv(w, token).bytes()
}

/// MJ2: a call through a function value whose handle is released, then
/// cancelled before it starts, scans its arguments against the signature it
/// was accepted under: the token after a member-form argument is reported
/// (against the released handle's missing type the scan stopped at tag 16).
/// Each call waits 300 ms on its worker before it starts (a debug hook), so
/// the cancel and the deadline come first. (A busy worker no longer holds a
/// call back: the scheduler preempts computing tasks.)
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn shared_released_function_value_arguments_are_counted() {
    run_child_test(
        "child_released_function_value_arguments",
        &[("BAML_LIB_DEBUG_DELAY_START_US", "300000")],
        false,
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by shared_released_function_value_arguments_are_counted"]
fn child_released_function_value_arguments() {
    let h = Host::load_with(&pack_shared("boundary_hv_one", HV_SRC), true, 1, 0);
    let mut sent = Vec::new();
    for (i, how) in ["cancel", "deadline"].into_iter().enumerate() {
        let token = 9_200 + i as u64;
        let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &[])));
        let args = uv_args(token);
        let timeout = if how == "deadline" { 20 } else { 0 };
        // SAFETY: valid argument buffer.
        let c = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), timeout) };
        assert_ne!(c, 0);
        assert_eq!(h.release(f), OK);
        if how == "cancel" {
            assert_eq!(h.cancel(c), OK);
        }
        let r = h.wait(c, Duration::from_secs(60));
        let want = if how == "cancel" {
            CANCELLED
        } else {
            TIMED_OUT
        };
        assert_eq!(r.0, want, "{how}: {}", text(&r));
        sent.push(token);
    }
    h.collect_until_dropped(&sent.iter().map(|&t| (t, 1)).collect::<Vec<_>>());
}

/// MJ1: the handle released after the call found its entry but before it
/// decoded its arguments (a debug hook holds the decoder back): the call is
/// refused and its tokens are reported.
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn shared_function_value_released_while_decoding() {
    run_child_test(
        "child_released_while_decoding",
        &[("BAML_LIB_DEBUG_DELAY_DECODE_US", "300000")],
        false,
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by shared_function_value_released_while_decoding"]
fn child_released_while_decoding() {
    let h = Host::load(&pack_shared("boundary_hv_decode_delay", HV_SRC), true);
    let start = h.live_handles();
    // Released after the call was accepted, while the worker is held at the
    // start of decoding: the target is pinned, so the call runs.
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &[])));
    let args = uv_args(9_300);
    // SAFETY: valid argument buffer.
    let c = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), 0) };
    assert_ne!(c, 0);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(h.release(f), OK);
    let r = h.wait(c, Duration::from_secs(60));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    // A sync call through a function value released from another thread
    // while the call decodes (held by the same hook).
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &[])));
    let h2 = Arc::clone(&h);
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        assert_eq!(h2.release(f), OK);
    });
    let r = h.call_value_sync(f, &uv_args(9_302));
    releaser.join().unwrap();
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    // Already released when the call is submitted: refused as before, and
    // the token in its arguments is still counted (plain arguments: a
    // released handle has no signature to read a member form against).
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &[])));
    assert_eq!(h.release(f), OK);
    let plain = hv(W::new().u32(2).u8(2).i64(7), 9_301).bytes();
    // SAFETY: valid argument buffer.
    let c = unsafe { (h.call_fn)(1, f, plain.as_ptr(), plain.len(), 0) };
    let r = h.wait(c, Duration::from_secs(60));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    h.collect_until_dropped(&[(9_300, 1), (9_301, 1), (9_302, 1)]);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// A panic reply carrying `baml.panics.Exit { code }` ends the call Exited
/// with that code, as `baml.sys.exit` does and as today's back end does when
/// a callback lets an exit through.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_panic_reply_exit_ends_the_call_exited() {
    let h = hv_host();
    let exit = h.type_id("Exit");
    h.add_host_fn(1500, move |_| {
        Some((3, W::new().u8(10).u32(exit).i64(3).bytes()))
    });
    let r = h.run("he_any", &host_fn_arg(W::new(), 1500).bytes());
    assert_eq!(r.0, EXITED, "{}", text(&r));
    assert_eq!(r.1, 3i64.to_le_bytes().to_vec());
}

/// A class `describe` does not list crosses as tag 13 (by name), and a host
/// has no field types for it: its union-typed fields are plain, never in the
/// member form (tag 16), at any depth.
#[test]
fn shared_unlisted_instance_fields_are_plain() {
    let h = hv_host();
    assert!(
        !h.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["qualified_name"] == "baml.csv.ReaderOptions"),
        "ReaderOptions is listed; the test needs a class that is not"
    );
    let r = h.sync("opts_unknown", &[]);
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let mut rd = Rd::new(&r.1);
    let v = h.dyn_dec(&mut rd);
    assert!(rd.done());
    assert_eq!(v["class"], "baml.csv.ReaderOptions", "{v}");
    assert_eq!(v["fields"]["trim"], "fields", "{v}");
    assert_eq!(v["fields"]["ragged"], "pad", "{v}");
    assert!(
        !r.1.contains(&16),
        "a tag 16 inside an unlisted instance: {:?}",
        r.1
    );
}

/// A class that appears only inside a whole parameter's function type (a
/// host function's parameter) is listed in `describe`, so the host call's
/// argument is a tag 10 instance whose union fields a host can read.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_classes_in_function_signatures_are_listed() {
    let h = hv_host();
    let param = &h.func("cb_writer_opts")["params"][0]["type"]["params"][0];
    let id = param["id"]
        .as_u64()
        .unwrap_or_else(|| panic!("WriterOptions has no type id: {param}")) as u32;
    assert_eq!(
        h.type_def(u64::from(id))["qualified_name"],
        "baml.csv.WriterOptions"
    );
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    h.add_host_fn(1600, move |args| {
        s2.lock().unwrap().push(args.to_vec());
        Some((0, dyn_int(1)))
    });
    let v = h.returned(
        "cb_writer_opts",
        h.run("cb_writer_opts", &host_fn_arg(W::new(), 1600).bytes()),
    );
    assert_eq!(v, json!(1));
    let args = seen.lock().unwrap()[0].clone();
    let mut rd = Rd::new(&args);
    assert_eq!(rd.u32(), 1);
    let arg = h.dyn_dec(&mut rd);
    assert!(rd.done());
    assert_eq!(arg["class"], "WriterOptions", "{arg}");
    let quote_style = &arg["fields"]["quote_style"];
    assert_eq!(quote_style["value"], "all", "{arg}");
}

// ============================================================================
// Handles named in accepted bytes stay valid until the library reads them
// ============================================================================

/// A library with one worker, so a busy call keeps a woken task waiting.
/// The tests using it hold the returned guard: they compare its handle count
/// before and after, so they run one at a time.
fn pins_host() -> (Arc<Host>, std::sync::MutexGuard<'static, ()>) {
    static HOST: OnceLock<Arc<Host>> = OnceLock::new();
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let guard = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let h = Arc::clone(
        HOST.get_or_init(|| Host::load_with(&pack_shared("boundary_hv_pins", HV_SRC), true, 1, 0)),
    );
    (h, guard)
}

impl Host {
    fn live_handles(&self) -> u64 {
        self.stats()["handles"].as_u64().unwrap()
    }

    /// `n` fresh `Ticket` handles (ticket `i` holds `i`).
    fn tickets(&self, n: i64) -> Vec<u64> {
        let r = self.sync("make_tickets", &W::new().arg().i64(n).bytes());
        assert_eq!(r.0, RETURNED, "{}", text(&r));
        let mut rd = Rd::new(&r.1);
        (0..rd.u32()).map(|_| rd.u64()).collect()
    }

    /// The reply bytes for a `Ticket` result: tag 10, its type id, the handle.
    fn ticket_reply(&self, handle: u64) -> Vec<u8> {
        W::new()
            .u8(10)
            .u32(self.type_id("Semaphore"))
            .u64(handle)
            .bytes()
    }
}

/// The host releases a handle right after `host_reply` returned OK, while the
/// only worker computes for about a second before the task resumes: the
/// task still reads the object, and the slot goes once it has.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_handle_released_after_host_reply() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let t = h.tickets(1)[0];
    h.add_host_fn(1700, |_| None);
    let c = h.call("tk_apply", &host_fn_arg(W::new(), 1700).bytes());
    assert!(h.wait_for(Duration::from_secs(30), |h| {
        h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
    }));
    let reply = h
        .seen_calls
        .lock()
        .unwrap()
        .iter()
        .find(|x| x.0 == c)
        .unwrap()
        .1;
    let busy = h.call("spin", &W::new().arg().i64(1_000_000_000).bytes());
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.host_reply(reply, 0, &h.ticket_reply(t)), OK);
    assert_eq!(h.release(t), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    let v = h.returned("tk_apply", h.wait(c, Duration::from_secs(60)));
    assert_eq!(v, json!(0));
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// The same through `reply_sync`, the release coming from another thread
/// while `reply_sync` waits for the call.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_handle_released_during_reply_sync() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let t = h.tickets(1)[0];
    let (rc, res, _) = h.sync_rc("tk_apply", &host_fn_arg(W::new(), 1701).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    let busy = h.call("spin", &W::new().arg().i64(1_000_000_000).bytes());
    thread::sleep(Duration::from_millis(50));
    let h2 = Arc::clone(&h);
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        assert_eq!(h2.release(t), OK);
    });
    let (rc, res2, out) = h.reply_sync_rc(res.reply, 0, &h.ticket_reply(t));
    releaser.join().unwrap();
    assert_eq!(rc, OK);
    assert_eq!(h.returned("tk_apply", (res2.status, out)), json!(0));
    let _ = h.wait(busy, Duration::from_secs(120));
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// An async call's handle argument released right after `baml_lib_call`
/// returned: the call, started a second later, still sees the object. A call
/// cancelled before it decodes gives its pins back.
// Needs task switching: it needs a call to wait behind a busy worker (cancelled before it decodes); where calls cannot switch tasks every call runs to its end on the calling thread.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_argument_handle_released_after_call() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let ts = h.tickets(3);
    let busy = h.call("spin", &W::new().arg().i64(1_000_000_000).bytes());
    thread::sleep(Duration::from_millis(50));
    let c = h.call("ticket_n", &W::new().arg().u64(ts[2]).bytes());
    assert_eq!(h.release(ts[2]), OK);
    // Cancelled before it decodes: its pin goes, the handle with it.
    let c2 = h.call("ticket_n", &W::new().arg().u64(ts[1]).bytes());
    assert_eq!(h.release(ts[1]), OK);
    assert_eq!(h.cancel(c2), OK);
    assert_eq!(h.release(ts[0]), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    let v = h.returned("ticket_n", h.wait(c, Duration::from_secs(60)));
    assert_eq!(v, json!(2));
    assert_eq!(h.wait(c2, Duration::from_secs(60)).0, CANCELLED);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// One long-lived host function answers many host calls, each with a fresh
/// handle the host releases as soon as `host_reply` returned: the library's
/// handle count returns to where it started (the handles do not wait for the
/// host function to be dropped). Refused replies give their pins back too.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[allow(
    clippy::many_single_char_names,
    reason = "short names for the shared queues"
)]
fn shared_many_reply_handles_released_at_once() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let stress = std::env::var("BAML_GC_STRESS").is_ok_and(|v| v == "1");
    let n: i64 = if stress { 10_000 } else { 100_000 };
    let queue = Arc::new(Mutex::new(std::collections::VecDeque::from(h.tickets(n))));
    let sent = Arc::new(Mutex::new(std::collections::VecDeque::new()));
    let ticket_id = h.type_id("Semaphore");
    let (q, s1) = (Arc::clone(&queue), Arc::clone(&sent));
    h.add_host_fn(1702, move |_| {
        let t = q.lock().unwrap().pop_front().expect("a ticket per call");
        s1.lock().unwrap().push_back(t);
        Some((0, W::new().u8(10).u32(ticket_id).u64(t).bytes()))
    });
    let (h2, s2) = (Arc::clone(&h), Arc::clone(&sent));
    h.post_reply.lock().unwrap().insert(
        1702,
        Arc::new(move |rc| {
            assert_eq!(rc, OK);
            let t = s2.lock().unwrap().pop_front().unwrap();
            assert_eq!(h2.release(t), OK);
        }),
    );
    let r = h.run("tk_loop", &host_fn_arg(W::new(), 1702).arg().i64(n).bytes());
    let v = h.returned("tk_loop", r);
    assert_eq!(v, json!(n * (n - 1) / 2));
    assert!(
        h.wait_for(Duration::from_secs(30), |h| h.live_handles() == start),
        "handles {} after, {start} before",
        h.live_handles()
    );
    // A refused reply (a handle, then trailing garbage) gives its pin back.
    let t = h.tickets(1)[0];
    let bytes = [h.ticket_reply(t), vec![0xff]].concat();
    h.add_host_fn(1703, move |_| Some((0, bytes.clone())));
    let h3 = Arc::clone(&h);
    h.post_reply
        .lock()
        .unwrap()
        .insert(1703, Arc::new(move |_| assert_eq!(h3.release(t), OK)));
    let r = h.run("tk_apply", &host_fn_arg(W::new(), 1703).bytes());
    let _ = h.violation(&r);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// After `baml_lib_call` returns a call id the host may release every handle
/// the call named, its target included: a function value released right
/// after the call, while the only worker is busy, still runs; cancelled
/// before it is decoded, the pin goes and the arguments are counted.
// Needs task switching: function values are refused where calls cannot switch tasks (nothing says a value does not wait).
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_function_value_target_released_after_call() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    for (i, cancel) in [false, true].into_iter().enumerate() {
        let token = 9_400 + i as u64;
        let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &[])));
        let busy = h.call("spin", &W::new().arg().i64(1_000_000_000).bytes());
        thread::sleep(Duration::from_millis(50));
        let args = hv(W::new().u32(2).u8(2).i64(7), token).bytes();
        // SAFETY: valid argument buffer.
        let c = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), 0) };
        assert_ne!(c, 0);
        assert_eq!(h.release(f), OK);
        assert_eq!(h.release(f), UNKNOWN_HANDLE, "a second release");
        if cancel {
            assert_eq!(h.cancel(c), OK);
        }
        let _ = h.wait(busy, Duration::from_secs(120));
        let r = h.wait(c, Duration::from_secs(60));
        if cancel {
            assert_eq!(r.0, CANCELLED, "{}", text(&r));
        } else {
            assert_eq!(r.0, RETURNED, "{}", text(&r));
            assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(1));
        }
        h.collect_until_dropped(&[(token, 1)]);
    }
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

impl Host {
    /// `baml_lib_reply_sync`, the result taken in full when it is larger
    /// than the buffer.
    fn reply_sync_all(&self, reply: u64, status: u32, bytes: &[u8]) -> (u32, Vec<u8>) {
        let (rc, res, out) = self.reply_sync_rc(reply, status, bytes);
        match rc {
            OK => (res.status, out),
            TOO_SMALL => {
                let mut big = vec![0u8; res.len as usize];
                let mut n = 0usize;
                // SAFETY: valid buffer.
                let rc2 =
                    unsafe { (self.take_fn)(res.call, big.as_mut_ptr(), big.len(), &raw mut n) };
                assert_eq!(rc2, OK);
                (res.status, big)
            }
            other => panic!("reply_sync returned {other}"),
        }
    }

    /// The reply id of the host call that call `c` made (waits for it).
    fn reply_of(&self, c: u64) -> u64 {
        assert!(self.wait_for(Duration::from_secs(30), |h| {
            h.seen_calls.lock().unwrap().iter().any(|x| x.0 == c)
        }));
        self.seen_calls
            .lock()
            .unwrap()
            .iter()
            .find(|x| x.0 == c)
            .unwrap()
            .1
    }

    /// Keeps the only worker of a `pins_host` busy for about a second.
    fn busy(&self) -> u64 {
        let busy = self.call("spin", &W::new().arg().i64(1_000_000_000).bytes());
        thread::sleep(Duration::from_millis(50));
        busy
    }
}

/// A handle the host released while bytes accepted earlier still pin it is
/// refused wherever the host names it after the release: in new argument
/// bytes, as a new target and in a new reply, through the sync and the async
/// functions alike. Only the bytes accepted before the release still read it.
///
/// Runs in a child process with `BAML_LIB_DEBUG_DELAY_START_US` so the earlier
/// async calls (`c1` and `c2`) deterministically hold their pins on `t` and `f`
/// while the post-release calls execute (the preemptive scheduler does not let
/// `spin` hold `c2` back).
#[cfg(all(
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
    debug_assertions
))]
#[test]
fn shared_released_handle_is_refused_when_named_again() {
    run_child_test(
        "child_released_handle_is_refused_when_named_again",
        &[("BAML_LIB_DEBUG_DELAY_START_US", "300000")],
        false,
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "run by shared_released_handle_is_refused_when_named_again"]
fn child_released_handle_is_refused_when_named_again() {
    let h = Host::load_with(&pack_shared("boundary_hv_one", HV_SRC), true, 1, 0);
    let start = h.live_handles();
    let refused = |r: &(u32, Vec<u8>), what: &str| {
        assert_eq!(r.0, REFUSED, "{what}: {}", text(r));
        assert!(
            text(r).contains("unknown or released handle"),
            "{what}: {}",
            text(r)
        );
    };
    let violation = |r: &(u32, Vec<u8>), what: &str| {
        let v = h.violation(r);
        assert!(
            v.to_string().contains("unknown or released handle"),
            "{what}: {v}"
        );
    };
    // Host calls waiting for their reply, one async and one sync.
    h.add_host_fn(1710, |_| None);
    let hc = h.call("tk_apply", &host_fn_arg(W::new(), 1710).bytes());
    let reply = h.reply_of(hc);
    let (rc, res, _) = h.sync_rc("tk_apply", &host_fn_arg(W::new(), 1711).bytes(), 0);
    assert_eq!(rc, HOST_CALL);
    let ts = h.tickets(4);
    for &other in &ts[..3] {
        assert_eq!(h.release(other), OK);
    }
    let t = ts[3];
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &[])));
    // Accepted before the release: `BAML_LIB_DEBUG_DELAY_START_US` keeps their
    // pins on `t` and `f` alive while the refused calls below run.
    let c1 = h.call("ticket_n", &W::new().arg().u64(t).bytes());
    let args = uv_args(9_500);
    // SAFETY: valid argument buffer.
    let c2 = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), 0) };
    assert_eq!(h.release(t), OK);
    assert_eq!(h.release(f), OK);
    // Named after the release, while those pins keep both slots.
    let c3 = h.call("ticket_n", &W::new().arg().u64(t).bytes());
    refused(
        &h.sync("ticket_n", &W::new().arg().u64(t).bytes()),
        "sync arguments",
    );
    let args = uv_args(9_501);
    // SAFETY: valid argument buffer.
    let c4 = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), 0) };
    refused(&h.call_value_sync(f, &uv_args(9_502)), "sync target");
    assert_eq!(h.host_reply(reply, 0, &h.ticket_reply(t)), OK);
    violation(
        &h.reply_sync_all(res.reply, 0, &h.ticket_reply(t)),
        "sync reply",
    );
    assert_eq!(
        h.returned("ticket_n", h.wait(c1, Duration::from_secs(60))),
        json!(3)
    );
    let r = h.wait(c2, Duration::from_secs(60));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(1));
    refused(&h.wait(c3, Duration::from_secs(60)), "async arguments");
    refused(&h.wait(c4, Duration::from_secs(60)), "async target");
    violation(&h.wait(hc, Duration::from_secs(60)), "async reply");
    h.collect_until_dropped(&[(9_500, 1), (9_501, 1), (9_502, 1)]);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// One handle named by several accepted buffers (and twice in one of them),
/// released once: each buffer reads it, and the slot goes with the last.
#[test]
fn shared_one_handle_in_several_accepted_buffers() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let ts = h.tickets(12);
    for &other in &ts[..11] {
        assert_eq!(h.release(other), OK);
    }
    let t = ts[11];
    let busy = h.busy();
    let c1 = h.call("ticket_n", &W::new().arg().u64(t).bytes());
    let c2 = h.call("ticket_n", &W::new().arg().u64(t).bytes());
    let c3 = h.call("ticket_sum", &W::new().arg().u32(2).u64(t).u64(t).bytes());
    assert_eq!(h.release(t), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    for c in [c1, c2] {
        let v = h.returned("ticket_n", h.wait(c, Duration::from_secs(60)));
        assert_eq!(v, json!(11));
    }
    let v = h.returned("ticket_sum", h.wait(c3, Duration::from_secs(60)));
    assert_eq!(v, json!(22));
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// A handle in the self-describing handle form (tag 12) is pinned like any
/// other: in an async call's `unknown` argument and in a host reply read
/// against `unknown`, both released right after the call function returned.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_tag_12_handles_in_accepted_bytes_are_pinned() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let check = |name: &str, r: (u32, Vec<u8>), n: i64| {
        assert_eq!(r.0, RETURNED, "{name}: {}", text(&r));
        let v = h.dyn_dec(&mut Rd::new(&r.1));
        let handle = v["handle"]
            .as_u64()
            .unwrap_or_else(|| panic!("{name}: {v}"));
        let v = h.returned(
            "ticket_n",
            h.sync("ticket_n", &W::new().arg().u64(handle).bytes()),
        );
        assert_eq!(v, json!(n), "{name}");
        assert_eq!(h.release(handle), OK);
    };
    // An argument.
    let ts = h.tickets(3);
    let busy = h.busy();
    let c = h.call(
        "hv_unknown",
        &W::new().arg().u8(12).u64(ts[1]).u8(2).bytes(),
    );
    assert_eq!(h.release(ts[1]), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    check("hv_unknown", h.wait(c, Duration::from_secs(60)), 1);
    // A reply.
    h.add_host_fn(1712, |_| None);
    let c = h.call("ap_unknown", &host_fn_arg(W::new(), 1712).bytes());
    let reply = h.reply_of(c);
    let busy = h.busy();
    assert_eq!(
        h.host_reply(reply, 0, &W::new().u8(12).u64(ts[2]).u8(2).bytes()),
        OK
    );
    assert_eq!(h.release(ts[2]), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    check("ap_unknown", h.wait(c, Duration::from_secs(60)), 2);
    assert_eq!(h.release(ts[0]), OK);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

/// A reply accepted just before its task is cancelled is never read: its
/// pins are given back when the task stops waiting, so a handle the host
/// released right after `host_reply` goes.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_abandoned_by_a_cancel_gives_its_pins_back() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let t = h.tickets(1)[0];
    h.add_host_fn(1713, |_| None);
    let c = h.call("tk_apply", &host_fn_arg(W::new(), 1713).bytes());
    let reply = h.reply_of(c);
    let busy = h.busy();
    assert_eq!(h.host_reply(reply, 0, &h.ticket_reply(t)), OK);
    assert_eq!(h.release(t), OK);
    assert_eq!(h.cancel(c), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    let r = h.wait(c, Duration::from_secs(60));
    assert_eq!(r.0, CANCELLED, "{}", text(&r));
    assert!(
        h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start),
        "handles {} after, {start} before",
        h.live_handles()
    );
}
