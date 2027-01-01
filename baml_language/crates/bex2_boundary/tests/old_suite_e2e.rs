#![cfg(all(unix, not(target_env = "musl")))]
#![cfg_attr(
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))),
    allow(dead_code)
)]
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

const SLOT_NULL: u8 = 0;
const SLOT_BOOL: u8 = 1;
const SLOT_INT: u8 = 2;
const SLOT_FLOAT: u8 = 3;
const SLOT_STRING: u8 = 4;
const SLOT_BYTES: u8 = 5;
const SLOT_BIGINT: u8 = 6;
const SLOT_ENUM: u8 = 7;
const SLOT_UNLISTED_ENUM: u8 = 8;
const SLOT_HANDLE: u8 = 9;
const SLOT_REF_HANDLE: u8 = 10;
const SLOT_HOST_FUNCTION: u8 = 11;
const SLOT_HOST_VALUE: u8 = 12;
const SLOT_TYPE: u8 = 13;
const SLOT_OMITTED: u8 = 14;
const SLOT_PANIC_RECORD: u8 = 15;

const KIND_FUNCTION: u8 = 0;
const KIND_FUTURE: u8 = 1;
const KIND_OBJECT: u8 = 2;
const KIND_INSTANCE: u8 = 3;
const KIND_LIST: u8 = 4;
const KIND_MAP: u8 = 5;
const KIND_TUPLE: u8 = 6;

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

type HostFnImpl = Arc<dyn Fn(&[u8]) -> Option<(u32, Vec<u8>)> + Send + Sync>;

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
    done: Mutex<HashMap<u64, (u32, Vec<u8>)>>,
    done_cv: Condvar,
    fn_impls: Mutex<HashMap<u64, HostFnImpl>>,
    seen_calls: Mutex<Vec<(u64, u64, u64)>>,
    dropped: Mutex<Vec<u64>>,
    unhandled: Mutex<Vec<(u64, u32, Vec<u8>)>>,
    hv_dropped: Mutex<Vec<(u64, u64)>>,
    post_reply: Mutex<HashMap<u64, PostReply>>,
    order: Mutex<Vec<(u32, u64, Vec<u8>)>>,
}

impl Host {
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
            assert_eq!(describe["format"], 7, "a library of another format");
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

    fn returned(&self, name: &str, (status, bytes): (u32, Vec<u8>)) -> Json {
        assert_eq!(
            status,
            RETURNED,
            "{name}: status {status}: {}",
            String::from_utf8_lossy(&bytes)
        );
        let mut r = Rd::new(&bytes);
        let v = self.dec_slot(&mut r, true);
        assert!(r.done(), "{name}: trailing result bytes");
        v
    }

    fn take_staged(&self, take_id: u64, needed: usize) -> Vec<u8> {
        let mut buf = vec![0u8; needed];
        let mut got = 0usize;
        let rc = unsafe { (self.take_fn)(take_id, buf.as_mut_ptr(), buf.len(), &raw mut got) };
        assert_eq!(rc, OK);
        assert_eq!(got, needed);
        buf
    }

    fn alloc(&self, type_id: u32, payload: &[u8]) -> u64 {
        let f: unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_alloc").unwrap() };
        let mut h = 0u64;
        let rc = unsafe { f(type_id, payload.as_ptr(), payload.len(), &raw mut h) };
        assert_eq!(rc, OK, "alloc type_id={type_id} failed rc={rc}");
        h
    }

    fn try_alloc(&self, type_id: u32, payload: &[u8]) -> i32 {
        let f: unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_alloc").unwrap() };
        let mut h = 0u64;
        unsafe { f(type_id, payload.as_ptr(), payload.len(), &raw mut h) }
    }

    fn alloc_typed(&self, type_json: &str, payload: &[u8]) -> u64 {
        let f: unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_alloc_typed").unwrap() };
        let mut h = 0u64;
        let rc = unsafe {
            f(
                type_json.as_ptr(),
                type_json.len(),
                payload.as_ptr(),
                payload.len(),
                &raw mut h,
            )
        };
        assert_eq!(rc, OK, "alloc_typed {type_json} failed rc={rc}");
        h
    }

    fn field_get(&self, handle: u64, type_id: u32, idx: u32) -> Vec<u8> {
        let f: unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_field_get").unwrap() };
        let mut buf = vec![0u8; 4096];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = unsafe {
            f(
                handle,
                type_id,
                idx,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
                &raw mut take_id,
            )
        };
        if rc == TOO_SMALL {
            return self.take_staged(take_id, len);
        }
        assert_eq!(rc, OK, "field_get failed rc={rc}");
        buf.truncate(len);
        buf
    }

    fn list_len(&self, handle: u64) -> u64 {
        let f: unsafe extern "C" fn(u64, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_list_len").unwrap() };
        let mut len = 0u64;
        assert_eq!(unsafe { f(handle, &raw mut len) }, OK);
        len
    }

    fn list_get(&self, handle: u64, idx: u64) -> Vec<u8> {
        let f: unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_list_get").unwrap() };
        let mut buf = vec![0u8; 4096];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = unsafe {
            f(
                handle,
                idx,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
                &raw mut take_id,
            )
        };
        if rc == TOO_SMALL {
            return self.take_staged(take_id, len);
        }
        assert_eq!(rc, OK, "list_get failed rc={rc}");
        buf.truncate(len);
        buf
    }

    fn map_entries(&self, handle: u64) -> Vec<u8> {
        let f: unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_map_entries").unwrap() };
        let mut buf = vec![0u8; 4096];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = unsafe {
            f(
                handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
                &raw mut take_id,
            )
        };
        if rc == TOO_SMALL {
            return self.take_staged(take_id, len);
        }
        assert_eq!(rc, OK, "map_entries failed rc={rc}");
        buf.truncate(len);
        buf
    }

    fn tuple_len(&self, handle: u64) -> u64 {
        let f: unsafe extern "C" fn(u64, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_tuple_len").unwrap() };
        let mut len = 0u64;
        assert_eq!(unsafe { f(handle, &raw mut len) }, OK);
        len
    }

    fn tuple_get(&self, handle: u64, idx: u64) -> Vec<u8> {
        let f: unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_tuple_get").unwrap() };
        let mut buf = vec![0u8; 4096];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = unsafe {
            f(
                handle,
                idx,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
                &raw mut take_id,
            )
        };
        if rc == TOO_SMALL {
            return self.take_staged(take_id, len);
        }
        assert_eq!(rc, OK, "tuple_get failed rc={rc}");
        buf.truncate(len);
        buf
    }

    fn repr(&self, handle: u64) -> String {
        let f: unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32 =
            unsafe { *self.lib.get(b"baml_lib_repr").unwrap() };
        let mut buf = vec![0u8; 4096];
        let mut len = 0usize;
        let mut take_id = 0u64;
        let rc = unsafe {
            f(
                handle,
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len,
                &raw mut take_id,
            )
        };
        if rc == TOO_SMALL {
            return String::from_utf8(self.take_staged(take_id, len)).unwrap();
        }
        assert_eq!(rc, OK, "repr failed rc={rc}");
        buf.truncate(len);
        String::from_utf8(buf).unwrap()
    }

    fn alloc_address(&self, street: &str, zip: i64) -> u64 {
        let aid = self.type_id("Address");
        self.alloc(aid, &args_of(&[slot_str(street), slot_int(zip)]))
    }

    fn alloc_person(
        &self,
        name: &str,
        age: i64,
        tags: &[&str],
        street: &str,
        zip: i64,
        nick: Option<&str>,
    ) -> u64 {
        let tag_slots: Vec<Vec<u8>> = tags.iter().map(|t| slot_str(t)).collect();
        let tags_h = self.alloc_typed(
            r#"{"kind":"list","of":{"kind":"string"}}"#,
            &args_of(&tag_slots),
        );
        let addr_h = self.alloc_address(street, zip);
        let nick_slot = match nick {
            Some(n) => slot_str(n),
            None => slot_null(),
        };
        let pid = self.type_id("Person");
        let p_h = self.alloc(
            pid,
            &args_of(&[
                slot_str(name),
                slot_int(age),
                slot_handle(tags_h),
                slot_handle(addr_h),
                nick_slot,
            ]),
        );
        assert_eq!(self.release(tags_h), OK);
        assert_eq!(self.release(addr_h), OK);
        p_h
    }

    fn type_def(&self, id: u64) -> &Json {
        &self.describe["types"][id as usize]
    }

    fn handle_type_id(&self, handle: u64) -> u32 {
        let f: libloading::Symbol<'_, unsafe extern "C" fn(u64, *mut u32) -> i32> =
            unsafe { self.lib.get(b"baml_lib_handle_type_id").unwrap() };
        let mut tid = u32::MAX;
        let rc = unsafe { f(handle, &raw mut tid) };
        assert_eq!(rc, OK, "baml_lib_handle_type_id failed rc={rc}");
        tid
    }

    fn nominal_type_id(&self, handle: u64, rtid: u32) -> u32 {
        let n = self.describe["types"].as_array().unwrap().len() as u32;
        if rtid < n {
            rtid
        } else {
            self.handle_type_id(handle)
        }
    }

    fn type_id(&self, name: &str) -> u32 {
        self.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name || t["qualified_name"] == name)
            .unwrap_or_else(|| panic!("no type `{name}`"))["id"]
            .as_u64()
            .unwrap() as u32
    }

    #[allow(clippy::many_single_char_names)]
    fn dec_slot(&self, r: &mut Rd<'_>, expand_composites: bool) -> Json {
        match r.u8() {
            SLOT_NULL => Json::Null,
            SLOT_BOOL => json!(r.u8() != 0),
            SLOT_INT => json!(r.i64()),
            SLOT_FLOAT => json!(r.f64()),
            SLOT_STRING => json!(r.str()),
            SLOT_BYTES => json!({ "bytes": r.blob() }),
            SLOT_BIGINT => {
                let neg = r.u8() != 0;
                json!({ "neg": neg, "mag": r.blob() })
            }
            SLOT_ENUM => {
                let def = self.type_def(u64::from(r.u32())).clone();
                json!({ "enum": def["name"], "variant": def["variants"][r.u32() as usize] })
            }
            SLOT_UNLISTED_ENUM => json!({ "enum": r.str(), "variant": r.str() }),
            SLOT_REF_HANDLE => {
                let h = r.u64();
                let kind = r.u8();
                let rtid = r.u32();
                let tid = self.nominal_type_id(h, rtid);
                if !expand_composites {
                    let mut obj = serde_json::Map::new();
                    obj.insert("handle".to_string(), json!(h));
                    obj.insert("kind".to_string(), json!(kind));
                    if tid != u32::MAX {
                        obj.insert(
                            "class".to_string(),
                            self.type_def(u64::from(tid))["name"].clone(),
                        );
                    }
                    return Json::Object(obj);
                }
                match kind {
                    KIND_INSTANCE if tid != u32::MAX => {
                        let def = self.type_def(u64::from(tid)).clone();
                        let mut fields = serde_json::Map::new();
                        for (i, f) in def["fields"].as_array().unwrap().iter().enumerate() {
                            let fb = self.field_get(h, tid, i as u32);
                            let mut fr = Rd::new(&fb);
                            let fv = self.dec_slot(&mut fr, true);
                            assert!(fr.done());
                            fields.insert(f["name"].as_str().unwrap().to_string(), fv);
                        }
                        assert_eq!(self.release(h), OK);
                        json!({ "class": def["name"], "fields": fields })
                    }
                    KIND_LIST => {
                        let n = self.list_len(h);
                        let mut items = Vec::with_capacity(n as usize);
                        for i in 0..n {
                            let ib = self.list_get(h, i);
                            let mut ir = Rd::new(&ib);
                            let iv = self.dec_slot(&mut ir, true);
                            assert!(ir.done());
                            items.push(iv);
                        }
                        assert_eq!(self.release(h), OK);
                        Json::Array(items)
                    }
                    KIND_MAP => {
                        let eb = self.map_entries(h);
                        let mut er = Rd::new(&eb);
                        let n = er.u32();
                        let mut entries = Vec::with_capacity(n as usize);
                        for _ in 0..n {
                            let k = self.dec_slot(&mut er, true);
                            let v = self.dec_slot(&mut er, true);
                            entries.push(json!([k, v]));
                        }
                        assert!(er.done());
                        assert_eq!(self.release(h), OK);
                        json!({ "map": entries })
                    }
                    KIND_TUPLE => {
                        let n = self.tuple_len(h);
                        let mut items = Vec::with_capacity(n as usize);
                        for i in 0..n {
                            let ib = self.tuple_get(h, i);
                            let mut ir = Rd::new(&ib);
                            let iv = self.dec_slot(&mut ir, true);
                            assert!(ir.done());
                            items.push(iv);
                        }
                        assert_eq!(self.release(h), OK);
                        json!({ "tuple": items })
                    }
                    _ => {
                        let mut obj = serde_json::Map::new();
                        obj.insert("handle".to_string(), json!(h));
                        obj.insert("kind".to_string(), json!(kind));
                        if tid != u32::MAX {
                            obj.insert(
                                "class".to_string(),
                                self.type_def(u64::from(tid))["name"].clone(),
                            );
                        }
                        Json::Object(obj)
                    }
                }
            }
            SLOT_HOST_VALUE => json!({ "host_value": r.u64() }),
            SLOT_TYPE => json!({ "type": r.str() }),
            SLOT_PANIC_RECORD => {
                let class = r.str();
                let n = r.u32();
                let mut fields = serde_json::Map::new();
                for _ in 0..n {
                    let k = r.str();
                    let v = self.dec_slot(r, false);
                    fields.insert(k, v);
                }
                json!({ "class": class, "fields": fields })
            }
            t => panic!("unknown slot tag {t}"),
        }
    }

    fn dyn_dec(&self, r: &mut Rd<'_>) -> Json {
        self.dec_slot(r, true)
    }
}

fn no_args() -> Vec<u8> {
    0u32.to_le_bytes().to_vec()
}

fn args_of(slots: &[Vec<u8>]) -> Vec<u8> {
    let mut v = (slots.len() as u32).to_le_bytes().to_vec();
    for s in slots {
        v.extend_from_slice(s);
    }
    v
}

fn slot_null() -> Vec<u8> {
    vec![SLOT_NULL]
}

fn slot_bool(b: bool) -> Vec<u8> {
    vec![SLOT_BOOL, u8::from(b)]
}

fn slot_int(v: i64) -> Vec<u8> {
    W::new().u8(SLOT_INT).i64(v).bytes()
}

fn slot_float(v: f64) -> Vec<u8> {
    W::new().u8(SLOT_FLOAT).f64(v).bytes()
}

fn slot_str(s: &str) -> Vec<u8> {
    W::new().u8(SLOT_STRING).str(s).bytes()
}

fn slot_bytes(b: &[u8]) -> Vec<u8> {
    W::new().u8(SLOT_BYTES).blob(b).bytes()
}

fn slot_bigint(neg: bool, mag: &[u8]) -> Vec<u8> {
    W::new().u8(SLOT_BIGINT).u8(u8::from(neg)).blob(mag).bytes()
}

fn slot_enum(type_id: u32, variant_idx: u32) -> Vec<u8> {
    W::new().u8(SLOT_ENUM).u32(type_id).u32(variant_idx).bytes()
}

fn slot_handle(h: u64) -> Vec<u8> {
    W::new().u8(SLOT_HANDLE).u64(h).bytes()
}

fn slot_host_fn(id: u64) -> Vec<u8> {
    W::new().u8(SLOT_HOST_FUNCTION).u64(id).bytes()
}

fn slot_host_value(token: u64) -> Vec<u8> {
    W::new().u8(SLOT_HOST_VALUE).u64(token).bytes()
}

fn slot_omitted() -> Vec<u8> {
    vec![SLOT_OMITTED]
}

fn panic_record(class_name: &str, fields: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut w = W::new()
        .u8(SLOT_PANIC_RECORD)
        .str(class_name)
        .u32(fields.len() as u32);
    for (k, v) in fields {
        w = w.str(k);
        w.0.extend_from_slice(v);
    }
    w.bytes()
}

fn read_ref_handle(b: &[u8]) -> (u64, u8, u32) {
    assert!(
        b.len() >= 14 && b[0] == SLOT_REF_HANDLE,
        "expected SLOT_REF_HANDLE, got {b:?}"
    );
    let h = u64::from_le_bytes(b[1..9].try_into().unwrap());
    let kind = b[9];
    let tid = u32::from_le_bytes(b[10..14].try_into().unwrap());
    (h, kind, tid)
}

fn read_slot_int(b: &[u8]) -> i64 {
    assert_eq!(b.len(), 9, "expected 9-byte SLOT_INT, got {b:?}");
    assert_eq!(b[0], SLOT_INT, "expected SLOT_INT, got {b:?}");
    i64::from_le_bytes(b[1..9].try_into().unwrap())
}

fn read_slot_str(b: &[u8]) -> &str {
    assert!(
        b.len() >= 5 && b[0] == SLOT_STRING,
        "expected SLOT_STRING, got {b:?}"
    );
    let len = u32::from_le_bytes(b[1..5].try_into().unwrap()) as usize;
    assert_eq!(b.len(), 5 + len);
    std::str::from_utf8(&b[5..]).unwrap()
}

#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn new() -> Self {
        Self::default()
    }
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

fn person_json(
    name: &str,
    age: i64,
    tags: &[&str],
    street: &str,
    zip: i64,
    nick: Option<&str>,
) -> Json {
    json!({
        "class": "Person",
        "fields": {
            "name": name, "age": age, "tags": tags,
            "address": { "class": "Address", "fields": { "street": street, "zip": zip } },
            "nick": nick,
        }
    })
}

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

#[test]
fn shared_generic_classes_are_refused() {
    let (path, res) = pack_shared_with("generic", GENERIC_SRC, &[]);
    let out =
        String::from_utf8_lossy(&res.stderr).to_string() + &String::from_utf8_lossy(&res.stdout);
    assert!(res.status.success(), "{out}");
    let h = Host::load(&path, false);
    let jp = h.type_id("JParser");
    let pid = h.type_id("Person");
    assert_eq!(h.type_def(u64::from(jp))["type_params"], 1);
    let src = r#"{"name": "Ada", "age": 36}"#;
    let jp_person_ty =
        format!(r#"{{"kind":"class","id":{jp},"args":[{{"kind":"class","id":{pid}}}]}}"#);
    let jp_h = h.alloc_typed(&jp_person_ty, &args_of(&[slot_str(src)]));
    let r = h.sync("parser_name", &args_of(&[slot_handle(jp_h)]));
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        assert_eq!(h.returned("parser_name", r), json!("Ada"));
    }
    assert_eq!(h.release(jp_h), OK);
    // Unparameterized baml_lib_alloc on a generic class is refused.
    assert_ne!(h.try_alloc(jp, &args_of(&[slot_str("5")])), OK);
    // Wrong type argument JParser<int> is refused where Getter<Person> is expected.
    let jp_int_ty = format!(r#"{{"kind":"class","id":{jp},"args":[{{"kind":"int"}}]}}"#);
    let jp_int = h.alloc_typed(&jp_int_ty, &args_of(&[slot_str("5")]));
    let r = h.sync("iface_name", &args_of(&[slot_handle(jp_int)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(h.release(jp_int), OK);
    let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(3)])));
    assert_eq!(v, json!(3));
}

#[test]
fn shared_erased_types_are_refused() {
    let (path, res) = pack_shared_with("erased", ERASED_SRC, &[]);
    let out =
        String::from_utf8_lossy(&res.stderr).to_string() + &String::from_utf8_lossy(&res.stdout);
    assert!(res.status.success(), "{out}");
    let h = Host::load(&path, false);
    let box_tid = h.type_id("Box");
    let pid = h.type_id("Person");
    let cid = h.type_id("Color");

    let ada = h.alloc(pid, &args_of(&[slot_str("Ada"), slot_int(36)]));
    let b_person = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{box_tid},"args":[{{"kind":"class","id":{pid}}}]}}"#),
        &args_of(&[slot_handle(ada)]),
    );
    assert_eq!(
        h.returned(
            "box_name",
            h.sync("box_name", &args_of(&[slot_handle(b_person)]))
        ),
        json!("Ada")
    );
    assert_eq!(h.release(b_person), OK);
    assert_eq!(h.release(ada), OK);

    let b_int = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{box_tid},"args":[{{"kind":"int"}}]}}"#),
        &args_of(&[slot_int(41)]),
    );
    assert_eq!(
        h.returned(
            "box_get",
            h.sync("box_get", &args_of(&[slot_handle(b_int)]))
        ),
        json!(41)
    );
    assert_eq!(h.release(b_int), OK);

    let b_color = h.alloc_typed(
        &format!(r#"{{"kind":"class","id":{box_tid},"args":[{{"kind":"enum","id":{cid}}}]}}"#),
        &args_of(&[slot_enum(cid, 1)]),
    );
    assert_eq!(
        h.returned(
            "box_color",
            h.sync("box_color", &args_of(&[slot_handle(b_color)]))
        ),
        json!(2)
    );
    assert_eq!(h.release(b_color), OK);

    let inner_tree = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"alias","qualified_name":"IntTree"}}"#,
        &args_of(&[slot_int(2), slot_int(3)]),
    );
    let tree = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"alias","qualified_name":"IntTree"}}"#,
        &args_of(&[slot_int(1), slot_handle(inner_tree)]),
    );
    assert_eq!(h.release(inner_tree), OK);
    let r = h.sync("tree_sum", &args_of(&[slot_handle(tree)]));
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        assert_eq!(h.returned("tree_sum", r), json!(6));
    }
    assert_eq!(h.release(tree), OK);

    // Calling uninstantiated generic function directly is refused.
    let il = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1)]),
    );
    let r = h.sync("gfirst", &args_of(&[slot_handle(il)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(h.release(il), OK);

    // Unparameterized baml_lib_alloc on generic Box is refused.
    assert_ne!(h.try_alloc(box_tid, &args_of(&[slot_int(5)])), OK);

    let r = h.sync("make_box", &no_args());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let v = h.returned("make_box", r);
    assert_eq!(v["fields"]["value"], json!(41));

    let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(3)])));
    assert_eq!(v, json!(3));
}

#[test]
fn shared_describe_lists_functions_and_types() {
    let h = main_host();
    assert_eq!(h.describe["format"], 7);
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
        let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(x)])));
        assert_eq!(v, json!(x));
    }
    for x in [0.0, -0.0, 1.5, f64::INFINITY, f64::MIN_POSITIVE, -1e300] {
        let (st, bytes) = h.sync("echo_float", &args_of(&[slot_float(x)]));
        assert_eq!(st, RETURNED);
        assert_eq!(bytes, slot_float(x), "float {x}");
    }
    let nan = f64::from_bits(0x7ff8_0000_0000_1234);
    let (_, bytes) = h.sync("echo_float", &args_of(&[slot_float(nan)]));
    assert_eq!(bytes[0], SLOT_FLOAT);
    assert!(f64::from_bits(u64::from_le_bytes(bytes[1..9].try_into().unwrap())).is_nan());
    for b in [true, false] {
        let v = h.returned("echo_bool", h.sync("echo_bool", &args_of(&[slot_bool(b)])));
        assert_eq!(v, json!(b));
    }
    let long = "λx.".repeat(3000);
    for s in ["", "Ada", "héllo wörld 🚀", long.as_str()] {
        let v = h.returned(
            "echo_string",
            h.sync("echo_string", &args_of(&[slot_str(s)])),
        );
        assert_eq!(v, json!(s));
    }
    let big: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
    for b in [&[][..], &[0, 1, 255][..], &big[..]] {
        let v = h.returned(
            "echo_bytes",
            h.sync("echo_bytes", &args_of(&[slot_bytes(b)])),
        );
        assert_eq!(v, json!({ "bytes": b }));
    }
    let null = h.returned("echo_null", h.sync("echo_null", &args_of(&[slot_null()])));
    assert_eq!(null, Json::Null);
}

#[test]
fn shared_bigint_round_trip() {
    let h = main_host();
    let mag30: Vec<u8> = (1..=30).collect();
    for (neg, mag) in [
        (false, vec![]),
        (false, vec![5]),
        (true, vec![1, 2, 3]),
        (false, mag30),
    ] {
        let v = h.returned(
            "echo_bigint",
            h.sync("echo_bigint", &args_of(&[slot_bigint(neg, &mag)])),
        );
        assert_eq!(v, json!({ "neg": neg, "mag": mag }));
    }
    let v = h.returned(
        "echo_bigint",
        h.sync("echo_bigint", &args_of(&[slot_bigint(true, &[0, 0, 0])])),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [] }));
    let v = h.returned(
        "bigint_double",
        h.sync(
            "bigint_double",
            &args_of(&[slot_bigint(false, &[0, 0, 0, 0, 0, 0, 0, 0, 1])]),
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
    let p_h = h.alloc_person(
        "Ada",
        36,
        &["math", "engines"],
        "Main St",
        12345,
        Some("Countess"),
    );
    let v = h.returned(
        "echo_person",
        h.sync("echo_person", &args_of(&[slot_handle(p_h)])),
    );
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
    assert_eq!(h.release(p_h), OK);

    let p_h = h.alloc_person("Lin", 7, &[], "", 0, None);
    let v = h.returned(
        "birthday",
        h.sync("birthday", &args_of(&[slot_handle(p_h)])),
    );
    assert_eq!(v, person_json("Lin", 8, &[], "", 0, None));
    assert_eq!(h.release(p_h), OK);

    let pid = h.type_id("Person");
    let mut ps = Vec::new();
    for i in 0..3 {
        ps.push(h.alloc_person(&format!("p{i}"), i, &["t"], "s", i, None));
    }
    let slots: Vec<Vec<u8>> = ps.iter().map(|&ph| slot_handle(ph)).collect();
    let pl = h.alloc_typed(
        &format!(r#"{{"kind":"list","of":{{"kind":"class","id":{pid}}}}}"#),
        &args_of(&slots),
    );
    for ph in ps {
        assert_eq!(h.release(ph), OK);
    }
    let v = h.returned(
        "echo_people",
        h.sync("echo_people", &args_of(&[slot_handle(pl)])),
    );
    assert_eq!(v.as_array().unwrap().len(), 3);
    assert_eq!(v[2]["fields"]["name"], "p2");
    assert_eq!(h.release(pl), OK);

    let cid = h.type_id("Color");
    let v = h.returned(
        "echo_color",
        h.sync("echo_color", &args_of(&[slot_enum(cid, 1)])),
    );
    assert_eq!(v, json!({ "enum": "Color", "variant": "Green" }));
    let v = h.returned(
        "next_color",
        h.sync("next_color", &args_of(&[slot_enum(cid, 2)])),
    );
    assert_eq!(v, json!({ "enum": "Color", "variant": "Red" }));

    let v = h.returned("echo_opt", h.sync("echo_opt", &args_of(&[slot_int(9)])));
    assert_eq!(v, json!(9));
    let v = h.returned("echo_opt", h.sync("echo_opt", &args_of(&[slot_null()])));
    assert_eq!(v, Json::Null);

    let il = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2), slot_int(3), slot_int(-4)]),
    );
    let v = h.returned(
        "echo_list",
        h.sync("echo_list", &args_of(&[slot_handle(il)])),
    );
    assert_eq!(v, json!([1, 2, 3, -4]));
    assert_eq!(h.release(il), OK);

    let el = h.alloc_typed(r#"{"kind":"list","of":{"kind":"int"}}"#, &no_args());
    let v = h.returned(
        "echo_list",
        h.sync("echo_list", &args_of(&[slot_handle(el)])),
    );
    assert_eq!(v, json!([]));
    assert_eq!(h.release(el), OK);

    let mut mp = 3u32.to_le_bytes().to_vec();
    mp.extend(slot_str("z"));
    mp.extend(slot_int(1));
    mp.extend(slot_str("a"));
    mp.extend(slot_int(2));
    mp.extend(slot_str("z"));
    mp.extend(slot_int(3));
    let mh = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &mp,
    );
    let v = h.returned("echo_map", h.sync("echo_map", &args_of(&[slot_handle(mh)])));
    assert_eq!(v, json!({ "map": [["z", 3], ["a", 2]] }));
    assert_eq!(h.release(mh), OK);

    let th = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"int"},{"kind":"string"}]}"#,
        &args_of(&[slot_int(5), slot_str("five")]),
    );
    let v = h.returned(
        "echo_tuple",
        h.sync("echo_tuple", &args_of(&[slot_handle(th)])),
    );
    assert_eq!(v, json!({ "tuple": [5, "five"] }));
    assert_eq!(h.release(th), OK);
}

#[test]
fn shared_unions_and_unknown_values() {
    let h = main_host();
    assert_eq!(
        h.returned("echo_union", h.sync("echo_union", &args_of(&[slot_int(7)]))),
        json!(7)
    );
    assert_eq!(
        h.returned(
            "echo_union",
            h.sync("echo_union", &args_of(&[slot_str("s")]))
        ),
        json!("s")
    );
    let p_h = h.alloc_person("Ada", 1, &[], "x", 2, None);
    assert_eq!(
        h.returned(
            "echo_union",
            h.sync("echo_union", &args_of(&[slot_handle(p_h)]))
        ),
        person_json("Ada", 1, &[], "x", 2, None)
    );
    assert_eq!(h.release(p_h), OK);
    let r = h.sync("echo_union", &args_of(&[slot_float(1.0)]));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("expected"), "{}", text(&r));

    assert_eq!(
        h.returned("pick", h.sync("pick", &args_of(&[slot_bool(true)]))),
        json!(1)
    );
    assert_eq!(
        h.returned("pick", h.sync("pick", &args_of(&[slot_bool(false)]))),
        json!("one")
    );

    let cid = h.type_id("Color");
    let mut mp = 1u32.to_le_bytes().to_vec();
    mp.extend(slot_str("k"));
    mp.extend(slot_bool(true));
    let mh = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}"#,
        &mp,
    );
    let th = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"unknown"},{"kind":"float"}]}"#,
        &args_of(&[slot_null(), slot_float(0.5)]),
    );
    let ah = h.alloc_address("Elm", 3);
    let lh = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"unknown"}}"#,
        &args_of(&[
            slot_handle(mh),
            slot_bigint(true, &[9]),
            slot_bytes(&[1, 2]),
            slot_handle(th),
            slot_enum(cid, 2),
            slot_handle(ah),
        ]),
    );
    for ch in [mh, th, ah] {
        assert_eq!(h.release(ch), OK);
    }
    let v = h.returned(
        "echo_unknown",
        h.sync("echo_unknown", &args_of(&[slot_handle(lh)])),
    );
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
    assert_eq!(h.release(lh), OK);

    let v = h.returned("make_unknown", h.sync("make_unknown", &no_args()));
    assert_eq!(
        v,
        json!([1, 2.5, true, null, "x",
            { "map": [["n", 1], ["s", "two"], ["c", { "enum": "Color", "variant": "Blue" }]] },
            { "class": "Address", "fields": { "street": "Main", "zip": 7 } }])
    );
}

#[test]
fn shared_defaults_and_refused_arguments() {
    let h = main_host();
    let v = h.returned(
        "with_default",
        h.sync("with_default", &args_of(&[slot_int(1), slot_omitted()])),
    );
    assert_eq!(v, json!(11));
    let v = h.returned(
        "with_default",
        h.sync("with_default", &args_of(&[slot_int(1), slot_int(5)])),
    );
    assert_eq!(v, json!(6));

    let cid = h.type_id("Color");
    let mut bad_utf8 = vec![SLOT_STRING];
    bad_utf8.extend(2u32.to_le_bytes());
    bad_utf8.extend([0xff, 0xfe]);
    let mut trailing = args_of(&[slot_int(1)]);
    trailing.push(0);

    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("with_default", no_args(), "takes 2 arguments, got 0"),
        (
            "with_default",
            args_of(&[slot_omitted(), slot_omitted()]),
            "missing required argument `a`",
        ),
        ("echo_int", trailing, "trailing bytes"),
        ("echo_bool", args_of(&[vec![SLOT_BOOL, 2]]), "invalid bool"),
        ("echo_string", args_of(&[bad_utf8]), "UTF-8"),
        ("echo_color", args_of(&[slot_enum(cid, 3)]), "got index 3"),
        (
            "echo_list",
            u32::MAX.to_le_bytes().to_vec(),
            "exceeds remaining",
        ),
        (
            "echo_unknown",
            args_of(&[vec![99]]),
            "unexpected wire slot tag 99",
        ),
        (
            "echo_unknown",
            args_of(&[slot_handle(999)]),
            "is unknown or was released",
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
    assert_eq!(h.sync_raw(0, 9999, &no_args(), 0).0, REFUSED);
    assert_eq!(h.sync_raw(1, 0, &no_args(), 0).0, REFUSED);
    let r = h.sync_raw(0, h.id("echo_int"), &args_of(&[slot_int(1)]), 5000);
    assert_eq!(r.0, RETURNED);
    let r = h.run("echo_bool", &args_of(&[vec![SLOT_BOOL, 9]]));
    assert_eq!(r.0, REFUSED);
}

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
        ("echo_int", args_of(&[slot_int(42)])),
        ("echo_string", args_of(&[slot_str("Ada")])),
        ("echo_bigint", args_of(&[slot_bigint(false, &[1, 2, 3])])),
        ("echo_bytes", args_of(&[slot_bytes(&[1, 2, 3])])),
        ("echo_unknown", args_of(&[slot_str("x")])),
    ];
    for (f, bytes) in &valid {
        assert_eq!(h.sync(f, bytes).0, RETURNED, "{f} valid input");
        for cut in 0..bytes.len() {
            let r = h.sync(f, &bytes[..cut]);
            assert_eq!(r.0, REFUSED, "{f} truncated at {cut}: {}", text(&r));
        }
    }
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
        if r.0 == RETURNED && r.1.first() == Some(&SLOT_REF_HANDLE) {
            let (rh, _, _) = read_ref_handle(&r.1);
            assert_eq!(h.release(rh), OK);
        }
    }
}

#[test]
fn shared_depth_limit_and_cycles() {
    let h = main_host();
    // Format v7 lifts the v5 depth limit and cycle refusal: deep graphs and cycles
    // cross cleanly as live handles.
    let (st, bytes) = h.sync("deep", &args_of(&[slot_int(300)]));
    assert_eq!(st, RETURNED);
    let (dh, dk, _) = read_ref_handle(&bytes);
    assert_eq!(dk, KIND_LIST);
    assert_eq!(h.release(dh), OK);

    let (st, bytes) = h.sync("chain", &args_of(&[slot_int(1000)]));
    assert_eq!(st, RETURNED);
    let nid = h.type_id("Node");
    let (ch, ck, ctid) = read_ref_handle(&bytes);
    assert_eq!((ck, ctid), (KIND_INSTANCE, nid));
    assert_eq!(read_slot_str(&h.field_get(ch, nid, 0)), "999");
    assert_eq!(h.release(ch), OK);

    let (st, bytes) = h.sync("cyclic", &no_args());
    assert_eq!(st, RETURNED);
    let (cyc_h, cyc_k, _) = read_ref_handle(&bytes);
    assert_eq!(cyc_k, KIND_LIST);
    let (self_h, _, _) = read_ref_handle(&h.list_get(cyc_h, 0));
    assert_eq!(self_h, cyc_h);
    assert!(h.repr(cyc_h).contains("<cycle>"));
    assert_eq!(h.release(self_h), OK);
    assert_eq!(h.release(cyc_h), OK);
}

#[test]
fn shared_throw_panic_and_exit() {
    let h = main_host();
    let r = h.sync("throws_boom", &args_of(&[slot_int(42)]));
    assert_eq!(r.0, THREW);
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(
        v,
        json!({ "class": "Boom", "fields": { "code": 42, "msg": "kaboom" } })
    );

    let r = h.sync("panics", &no_args());
    assert_eq!(r.0, PANICKED);
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(v["fields"]["message"], "bad", "{v}");

    let r = h.sync("divide", &args_of(&[slot_int(1), slot_int(0)]));
    assert_eq!(r.0, PANICKED, "{}", text(&r));

    let r = h.sync("exits", &args_of(&[slot_int(7)]));
    assert_eq!(r.0, EXITED);
    assert_eq!(r.1, 7i64.to_le_bytes());
    let r = h.run("throws_boom", &args_of(&[slot_int(1)]));
    assert_eq!(r.0, THREW);
    let (eh, _, _) = read_ref_handle(&r.1);
    assert_eq!(h.release(eh), OK);
    let r = h.run("exits", &args_of(&[slot_int(3)]));
    assert_eq!((r.0, r.1), (EXITED, 3i64.to_le_bytes().to_vec()));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_async_sleep_through_wake_fd() {
    let h = main_host();
    let t = Instant::now();
    let c = h.call("nap", &args_of(&[slot_int(50)]));
    let v = h.returned("nap", h.wait(c, Duration::from_secs(60)));
    assert_eq!(v, json!(50));
    assert!(t.elapsed() >= Duration::from_millis(50));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_cancel_sleeping_call() {
    let h = main_host();
    let c = h.call("nap", &args_of(&[slot_int(60_000)]));
    thread::sleep(Duration::from_millis(30));
    let t = Instant::now();
    assert_eq!(h.cancel(c), OK);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(r.0, CANCELLED);
    assert!(t.elapsed() < Duration::from_secs(10));
    assert_eq!(h.cancel(c), UNKNOWN_CALL);
    let c = h.call("nap_catch", &args_of(&[slot_int(60_000)]));
    thread::sleep(Duration::from_millis(300));
    assert_eq!(h.cancel(c), OK);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(h.returned("nap_catch", r), json!("caught"));
    let c = h.call("nap", &args_of(&[slot_int(60_000)]));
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
                let calls: Vec<(u64, i64)> = (0..125)
                    .map(|i| {
                        let ms = 20 + (t * 125 + i) % 7;
                        (h.call("nap", &args_of(&[slot_int(ms)])), ms)
                    })
                    .collect();
                for i in 0..25 {
                    let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(i)])));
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
    let v = h.returned("fanout", h.run("fanout", &args_of(&[slot_int(50)])));
    assert_eq!(v, json!(1225));
    let v = h.returned("fanout", h.sync("fanout", &args_of(&[slot_int(20)])));
    assert_eq!(v, json!(190));
}

#[test]
fn shared_call_sync_variants() {
    let h = main_host();
    let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(5)])));
    assert_eq!(v, json!(5));
    let s = "x".repeat(1000);
    let v = h.returned(
        "echo_string",
        h.sync("echo_string", &args_of(&[slot_str(&s)])),
    );
    assert_eq!(v, json!(s));
    let threads: Vec<_> = (0..24)
        .map(|t| {
            let h = Arc::clone(&h);
            thread::spawn(move || {
                for i in 0..200 {
                    let x = t * 1000 + i;
                    let v = h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(x)])));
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
    let v = h.returned("nap", h.sync("nap", &args_of(&[slot_int(30)])));
    assert_eq!(v, json!(30));
    assert!(t.elapsed() >= Duration::from_millis(30));
}

#[test]
fn shared_async_call_that_never_waits() {
    let h = main_host();
    let p_h = h.alloc_person("Al", 1, &[], "s", 1, None);
    let v = h.returned("birthday", h.run("birthday", &args_of(&[slot_handle(p_h)])));
    assert_eq!(v["fields"]["age"], 2);
    assert_eq!(h.release(p_h), OK);
}

#[test]
fn shared_two_libraries_in_one_process() {
    let main = main_host();
    let other = Host::load(&pack_shared("boundary_other", OTHER_SRC), false);
    assert_ne!(main.describe, other.describe);
    let v = other.returned("which", other.sync("which", &no_args()));
    assert_eq!(v, "other");
    let v = other.returned("triple", other.sync("triple", &args_of(&[slot_int(14)])));
    assert_eq!(v, json!(42));
    let v = main.returned("echo_int", main.sync("echo_int", &args_of(&[slot_int(14)])));
    assert_eq!(v, json!(14));

    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    let (fname, arg, expect) = ("late", 20i64, "late 20");
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    let (fname, arg, expect) = ("triple", 20i64, "");
    let c = other.call(fname, &args_of(&[slot_int(arg)]));
    let fd = unsafe { (other.wake_fd_fn)() };
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let n = unsafe { libc::poll(&raw mut pfd, 1, 30_000) };
    assert_eq!(n, 1, "wake fd never became readable");
    let mut ev = Ev::default();
    let mut tiny = [0u8; 2];
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, tiny.as_mut_ptr(), tiny.len()) };
    assert_eq!(rc, TOO_SMALL);
    assert_eq!(ev.call, c);
    let mut buf = vec![0u8; ev.len as usize];
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
    assert_eq!(rc, OK);
    assert_eq!(ev.status, RETURNED);
    if expect.is_empty() {
        assert_eq!(buf, slot_int(60));
    } else {
        assert_eq!(read_slot_str(&buf), expect);
    }
    let rc = unsafe { (other.next_event_fn)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
    assert_eq!(rc, EMPTY);
    pfd.revents = 0;
    assert_eq!(unsafe { libc::poll(&raw mut pfd, 1, 0) }, 0);
}

#[test]
fn shared_shutdown_then_init_again() {
    type ShutdownFn = unsafe extern "C" fn();
    let path = pack_shared("boundary_restart", OTHER_SRC);
    let host = Host::load(&path, false);
    let v = host.returned("triple", host.sync("triple", &args_of(&[slot_int(2)])));
    assert_eq!(v, json!(6));
    let gen_before = host.stats()["generation"]
        .as_u64()
        .expect("stats has a generation");
    assert!(gen_before >= 1);
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        let init: InitFn = *host.lib.get(b"baml_lib_init").unwrap();
        shutdown();
        let mut res = Res::default();
        let mut out = [0u8; 16];
        let args = args_of(&[slot_int(1)]);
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
    let gen_after = host.stats()["generation"].as_u64().unwrap();
    assert!(gen_after > gen_before, "{gen_before} then {gen_after}");
    let v = host.returned("triple", host.sync("triple", &args_of(&[slot_int(5)])));
    assert_eq!(v, json!(15));
    #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
    {
        let v = host.sync("late", &args_of(&[slot_int(5)]));
        assert_eq!(read_slot_str(&v.1), "late 5");
    }
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
}

#[test]
fn shared_calls_from_a_small_host_stack() {
    let h = main_host();
    let h2 = Arc::clone(&h);
    let int_args = args_of(&[slot_int(3)]);
    let (echo_int, churn_id) = (h.id("echo_int"), h.id("churn"));
    let churn_args = args_of(&[slot_int(10_000)]);
    let t = thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let (st, bytes) = h2.sync_raw(0, echo_int, &int_args, 0);
            assert_eq!((st, bytes), (RETURNED, slot_int(3)));
            let (st, _) = h2.sync_raw(0, churn_id, &churn_args, 0);
            assert_eq!(st, RETURNED);
            let c = unsafe { (h2.call_fn)(0, echo_int, int_args.as_ptr(), int_args.len(), 0) };
            let (st, bytes) = h2.wait(c, Duration::from_secs(60));
            assert_eq!((st, bytes), (RETURNED, slot_int(3)));
        })
        .unwrap();
    t.join()
        .expect("a call from a 64 KiB thread must not crash");
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_cancel_before_start_with_a_busy_worker() {
    let h = Host::load_with(&pack_shared("boundary_one_worker", MAIN_SRC), true, 1, 0);
    let busy = h.call("spin", &args_of(&[slot_int(200_000_000)]));
    let c = h.call("nap", &args_of(&[slot_int(60_000)]));
    assert_eq!(h.cancel(c), OK);
    let t = Instant::now();
    assert_eq!(h.wait(c, Duration::from_secs(120)).0, CANCELLED);
    assert_eq!(h.wait(busy, Duration::from_secs(120)).0, RETURNED);
    assert!(t.elapsed() < Duration::from_secs(60));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sync_calls_beyond_the_guest_pool() {
    let h = Host::load_with(&pack_shared("boundary_guests", MAIN_SRC), true, 4, 0);
    let token = handle_of(&h.returned("make_token", h.sync("make_token", &no_args())));
    let token_arg = args_of(&[slot_handle(token)]);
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
    let all_started = h.wait_for(Duration::from_secs(60), |h| submitted(h) >= before + 8);
    let stats = h.stats();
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_calls_in_flight_cap() {
    let h = Host::load_with(&pack_shared("boundary_cap", MAIN_SRC), true, 2, 8);
    let calls: Vec<u64> = (0..8)
        .map(|_| h.call("nap", &args_of(&[slot_int(300)])))
        .collect();
    let r = h.run("echo_int", &args_of(&[slot_int(1)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("too many calls in flight"),
        "{}",
        text(&r)
    );
    let r = h.sync("echo_int", &args_of(&[slot_int(1)]));
    assert_eq!(r.0, REFUSED);
    for c in calls {
        assert_eq!(h.wait(c, Duration::from_secs(60)).0, RETURNED);
    }
    assert_eq!(
        h.returned("echo_int", h.sync("echo_int", &args_of(&[slot_int(2)]))),
        json!(2)
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_shutdown_waits_for_sync_calls() {
    type ShutdownFn = unsafe extern "C" fn();
    let host = Host::load(&pack_shared("boundary_shutdown_wait", OTHER_SRC), false);
    let h1 = Arc::clone(&host);
    let sleeper = thread::spawn(move || h1.sync("late", &args_of(&[slot_int(60_000)])).0);
    let n: i64 = 300_000_000;
    let h2 = Arc::clone(&host);
    let counter = thread::spawn(move || h2.sync("count_up", &args_of(&[slot_int(n)])));
    let deadline = Instant::now() + Duration::from_secs(30);
    while host.stats()["calls_in_flight"] != json!(2) {
        assert!(
            Instant::now() < deadline,
            "calls never started: {}",
            host.stats()
        );
        thread::yield_now();
    }
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
    assert_eq!(sleeper.join().unwrap(), CANCELLED);
    let r = counter.join().unwrap();
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let expected: i64 = (0..n).map(|i| i % 7).sum();
    assert_eq!(r.1, slot_int(expected));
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
    let v = host.returned("triple", host.sync("triple", &args_of(&[slot_int(5)])));
    assert_eq!(v, json!(15));
}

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
                ("kind", ctypes.c_uint32), ("len", ctypes.c_uint64),
                ("reply", ctypes.c_uint64), ("host_fn", ctypes.c_uint64)]
lib.baml_lib_call_sync.argtypes = [ctypes.c_uint32, ctypes.c_uint64, ctypes.c_char_p,
    ctypes.c_size_t, ctypes.c_uint64, ctypes.c_char_p, ctypes.c_size_t, ctypes.POINTER(R)]
args = struct.pack("<IBq", 1, 2, int(sys.argv[3]))
out = ctypes.create_string_buffer(4096)
r = R()
rc = lib.baml_lib_call_sync(0, fid, args, len(args), 0, out, 4096, ctypes.byref(r))
print(rc, r.status, out.raw[:r.len].hex())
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

#[test]
fn shared_deep_global_init_fails_cleanly() {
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
        let r = h.sync(name, &args_of(&[slot_int(1)]));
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

    // Waits in an implementation the runtime calls itself: no call in the
    // function's body names it.
    let hooks = r#"
function pause() -> void throws never { WAIT }
class Key {
    id: int,

    implements baml.ops.Equals {
        function eq(self, other: Self) -> bool { pause(); self.id == other.id }
        function hash(self, state: baml.hash.Hasher) -> void { self.id.hash(state); }
    }
}
class Rank {
    id: int,

    implements baml.ops.Compare {
        function cmp(self, other: Self) -> baml.ops.Ordering { pause(); self.id.cmp(other.id) }
    }
}
class Shown {
    id: int,

    implements baml.ToString {
        function to_string(self) -> string { pause(); "1" }
    }
}
class Encoded {
    id: int,

    implements baml.ToJson {
        function to_json(self) -> baml.json.json { pause(); self.id }
    }
}
class Decoded {
    id: int,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError { pause(); Decoded { id: 1 } }
    }
}
function by_map(n: int) -> int {
    let m: map<Key, int> = {};
    m[Key { id: n }] = 1;
    m[Key { id: n }]
}
function by_eq(n: int) -> int { if ([Key { id: n }] == [Key { id: n }]) { 1 } else { 0 } }
function by_cmp(n: int) -> int { if ((Rank { id: n }, 1) < (Rank { id: 2 }, 1)) { 1 } else { 0 } }
function by_join(n: int) -> int { [Shown { id: n }].join(",").length() }
function by_to_string(n: int) -> int { let xs = [Shown { id: n }]; `${xs}`.length() - 2 }
function by_encode(n: int) -> int { baml.json.stringify([Encoded { id: n }]).length() - 2 }
function by_decode(n: int) -> int { baml.json.decode<Decoded>("0").id }
function no_hook(n: int) -> int { let xs = [n]; xs.push(n); xs[0] }
"#;
    let by_hook = [
        "by_map",
        "by_eq",
        "by_cmp",
        "by_join",
        "by_to_string",
        "by_encode",
        "by_decode",
    ];
    let sleeping = hooks.replace(
        "WAIT",
        "baml.sys.sleep(baml.time.Duration.from_milliseconds(1));",
    );
    let h = Host::load(&pack_shared("boundary_wait_hooks", &sleeping), false);
    for name in by_hook {
        assert_eq!(h.func(name)["may_wait"], true, "{name}");
        expect_wait(&h, name);
    }
    assert_eq!(h.func("no_hook")["may_wait"], false);

    // The same hooks, but none of them waits. (`<` and `to_string` are calls on
    // an interface, some of whose standard library implementations wait.)
    let prompt = hooks.replace("WAIT", "");
    let h = Host::load(&pack_shared("boundary_prompt_hooks", &prompt), false);
    for name in ["by_map", "by_eq", "by_join", "by_encode", "by_decode"] {
        assert_eq!(h.func(name)["may_wait"], false, "{name}");
    }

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
        let r = h.sync("make", &args_of(&[slot_int(1)]));
        assert_eq!(r.0, REFUSED, "{}", text(&r));
    }
}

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

fn handle_of(v: &Json) -> u64 {
    v["handle"]
        .as_u64()
        .unwrap_or_else(|| panic!("not a handle: {v}"))
}

#[test]
fn shared_opaque_objects_cross_as_handles() {
    let h = main_host();
    let tok = handle_of(&h.returned("make_token", h.sync("make_token", &no_args())));
    let arg = args_of(&[slot_handle(tok)]);
    assert_eq!(
        h.returned("token_cancelled", h.sync("token_cancelled", &arg)),
        json!(false)
    );
    assert_eq!(h.sync("cancel_token", &arg).0, RETURNED);
    assert_eq!(
        h.returned("token_cancelled", h.sync("token_cancelled", &arg)),
        json!(true)
    );
    let v = h.returned("echo_unknown", h.sync("echo_unknown", &arg));
    assert_eq!(v["class"], "CancelToken", "{v}");
    let tok2 = handle_of(&v);
    assert_eq!(tok2, tok);
    assert_eq!(
        h.returned(
            "token_cancelled",
            h.sync("token_cancelled", &args_of(&[slot_handle(tok2)]))
        ),
        json!(true)
    );
    assert_eq!(h.release(tok2), OK);
    let expect: Vec<u8> = 1_500_000_000u64
        .to_le_bytes()
        .iter()
        .copied()
        .take(4)
        .collect();
    let d = h.returned("dur", h.sync("dur", &args_of(&[slot_int(1500)])));
    assert_eq!(
        d,
        json!({ "class": "Duration", "fields": { "_nanoseconds": { "neg": false, "mag": expect } } })
    );
    let dur_tid = h.type_id("baml.time.Duration");
    let dur_h = h.alloc(dur_tid, &args_of(&[slot_bigint(false, &expect)]));
    let ns = h.returned("dur_ns", h.sync("dur_ns", &args_of(&[slot_handle(dur_h)])));
    assert_eq!(ns, json!({ "neg": false, "mag": expect }));
    assert_eq!(h.release(dur_h), OK);
    let r = h.sync("dur_ns", &args_of(&[slot_handle(tok)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(h.release(tok), OK);
    assert_eq!(h.release(tok), 5);
    let r = h.sync("token_cancelled", &arg);
    assert_eq!(r.0, REFUSED);
    assert!(
        text(&r).contains("is unknown or was released"),
        "{}",
        text(&r)
    );
    assert_eq!(h.release(0), 5);
    assert_eq!(h.release(u64::MAX), 5);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_function_values_by_handle() {
    let h = main_host();
    let add10 = handle_of(&h.returned(
        "make_adder",
        h.sync("make_adder", &args_of(&[slot_int(10)])),
    ));
    let r = h.call_value_sync(add10, &args_of(&[slot_int(5)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(15));
    let r = h.call_value_sync(add10, &args_of(&[slot_int(5), slot_int(6)]));
    assert_eq!(r.0, REFUSED);
    assert!(text(&r).contains("takes 1 arguments"), "{}", text(&r));
    let v = h.returned(
        "apply",
        h.sync("apply", &args_of(&[slot_handle(add10), slot_int(7)])),
    );
    assert_eq!(v, json!(17));
    let f = handle_of(&h.returned("get_add2", h.sync("get_add2", &no_args())));
    let r = h.call_value_sync(f, &args_of(&[slot_int(40), slot_int(2)]));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(42));
    let tok = handle_of(&h.returned("make_token", h.sync("make_token", &no_args())));
    let r = h.call_value_sync(tok, &no_args());
    assert_eq!(r.0, REFUSED);
    for x in [add10, f, tok] {
        assert_eq!(h.release(x), OK);
    }
    let r = h.call_value_sync(add10, &args_of(&[slot_int(5)]));
    assert_eq!(r.0, REFUSED);
    let r = h.run_raw_target(1, add10, &args_of(&[slot_int(5)]));
    assert_eq!(r.0, REFUSED);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_handles_survive_collections() {
    let h = main_host();
    let tok = handle_of(&h.returned("make_token", h.sync("make_token", &no_args())));
    let add = handle_of(&h.returned("make_adder", h.sync("make_adder", &args_of(&[slot_int(1)]))));
    for _ in 0..3 {
        assert_eq!(h.sync("collect", &no_args()).0, RETURNED);
        let s = "y".repeat(10_000);
        assert_eq!(h.sync("echo_string", &args_of(&[slot_str(&s)])).0, RETURNED);
    }
    assert_eq!(
        h.sync("cancel_token", &args_of(&[slot_handle(tok)])).0,
        RETURNED
    );
    assert_eq!(
        h.returned(
            "token_cancelled",
            h.sync("token_cancelled", &args_of(&[slot_handle(tok)]))
        ),
        json!(true)
    );
    let r = h.call_value_sync(add, &args_of(&[slot_int(41)]));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!(42));
    assert_eq!(h.release(tok), OK);
    assert_eq!(h.release(add), OK);
}

#[test]
fn shared_many_handles() {
    let h = main_host();
    let v = h.returned(
        "many_tokens",
        h.sync("many_tokens", &args_of(&[slot_int(10_000)])),
    );
    let ids: Vec<u64> = v.as_array().unwrap().iter().map(handle_of).collect();
    assert_eq!(ids.len(), 10_000);
    let distinct: std::collections::HashSet<u64> = ids.iter().copied().collect();
    assert_eq!(distinct.len(), ids.len());
    assert_eq!(
        h.sync("cancel_token", &args_of(&[slot_handle(ids[1234])]))
            .0,
        RETURNED
    );
    let c = |i: usize| {
        h.returned(
            "token_cancelled",
            h.sync("token_cancelled", &args_of(&[slot_handle(ids[i])])),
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
        h.run("open_file", &args_of(&[slot_str(path.to_str().unwrap())])),
    ));
    let v = h.returned("file_text", h.run("file_text", &args_of(&[slot_handle(f)])));
    assert_eq!(v, json!("hello from a file"));
    assert_eq!(h.release(f), OK);
    let fut = handle_of(&h.returned("start_nap", h.run("start_nap", &args_of(&[slot_int(20)]))));
    let v = h.returned(
        "await_nap",
        h.run("await_nap", &args_of(&[slot_handle(fut)])),
    );
    assert_eq!(v, json!(20));
    assert_eq!(h.release(fut), OK);
}

#[test]
fn shared_fast_call_with_a_deadline_returns() {
    let h = main_host();
    let c = h.call_t("echo_int", &args_of(&[slot_int(4)]), 10_000);
    assert_eq!(
        h.returned("echo_int", h.wait(c, Duration::from_secs(60))),
        json!(4)
    );
    let p_h = h.alloc_person("A", 1, &[], "s", 1, None);
    let r = h.sync_raw(0, h.id("birthday"), &args_of(&[slot_handle(p_h)]), 10_000);
    assert_eq!(r.0, RETURNED);
    let (bh, _, _) = read_ref_handle(&r.1);
    assert_eq!(h.release(bh), OK);
    assert_eq!(h.release(p_h), OK);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sleeping_call_times_out() {
    let h = main_host();
    let t = Instant::now();
    let c = h.call_t("nap", &args_of(&[slot_int(60_000)]), 100);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert!(t.elapsed() >= Duration::from_millis(100));
    assert!(t.elapsed() < Duration::from_secs(20));
    let t = Instant::now();
    let r = h.sync_raw(0, h.id("nap"), &args_of(&[slot_int(60_000)]), 100);
    assert_eq!(r.0, TIMED_OUT);
    assert!(t.elapsed() < Duration::from_secs(20));
    let c = h.call_t("nap_catch", &args_of(&[slot_int(60_000)]), 100);
    let r = h.wait(c, Duration::from_secs(30));
    assert_eq!(h.returned("nap_catch", r), json!("caught"));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_cancel_and_deadline_on_one_call() {
    let h = main_host();
    let c = h.call_t("nap", &args_of(&[slot_int(60_000)]), 3_000);
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    let c = h.call_t("nap", &args_of(&[slot_int(60_000)]), 50);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    assert_eq!(h.cancel(c), UNKNOWN_CALL);
    let calls: Vec<u64> = (0..50)
        .map(|_| h.call_t("nap", &args_of(&[slot_int(60_000)]), 200))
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

#[test]
fn shared_methods_are_callable() {
    let h = main_host();
    let counter = h.type_id("Counter");
    let bump = h.func("Counter.bump").clone();
    assert_eq!(bump["method_of"], json!(u64::from(counter)), "{bump}");
    assert_eq!(bump["qualified_name"], "Counter.bump");
    assert_eq!(bump["params"][0]["type"]["name"], "Counter", "{bump}");
    let c_h = h.alloc(counter, &args_of(&[slot_int(40)]));
    let v = h.returned(
        "Counter.bump",
        h.sync("Counter.bump", &args_of(&[slot_handle(c_h), slot_int(2)])),
    );
    assert_eq!(v, json!(42));
    assert_eq!(h.release(c_h), OK);
    let make = h.func("Counter.make").clone();
    assert_eq!(make["method_of"], json!(u64::from(counter)));
    let v = h.returned(
        "Counter.make",
        h.sync("Counter.make", &args_of(&[slot_int(7)])),
    );
    assert_eq!(v, json!({ "class": "Counter", "fields": { "value": 7 } }));
    let f = h.func("throws_boom");
    assert_eq!(f["method_of"], Json::Null);
    assert_eq!(f["throws"]["name"], "Boom", "{f}");
    assert_eq!(h.func("echo_int")["throws"]["kind"], "never");
    assert_eq!(h.func("echo_int")["type_params"], 0);
}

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
    let r = h.sync("identity", &args_of(&[slot_int(1)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(
        text(&r).contains("must be instantiated with baml_lib_instantiate before calling"),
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

#[test]
fn shared_union_rule() {
    let h = main_host();
    let one = |f: &str, args: Vec<u8>| h.returned(f, h.sync(f, &args));
    assert_eq!(one("u_int_float", args_of(&[slot_int(3)])), json!(3));
    assert_eq!(one("u_float_str", args_of(&[slot_int(3)])), json!(3.0));
    let int_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2)]),
    );
    assert_eq!(
        one("u_list_str", args_of(&[slot_handle(int_list)])),
        json!([1, 2])
    );
    assert_eq!(one("u_float_unknown", args_of(&[slot_int(3)])), json!(3));
    assert_eq!(
        one("u_lists", args_of(&[slot_handle(int_list)])),
        json!([1, 2])
    );
    assert_eq!(h.release(int_list), OK);

    let fl_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"float"}}"#,
        &args_of(&[slot_float(1.5)]),
    );
    assert_eq!(
        one("u_lists", args_of(&[slot_handle(fl_list)])),
        json!([1.5])
    );
    assert_eq!(h.release(fl_list), OK);

    let tag_h = h.alloc(h.type_id("Tag"), &args_of(&[slot_str("hi")]));
    assert_eq!(
        one("u_note_tag", args_of(&[slot_handle(tag_h)])),
        json!({ "class": "Tag", "fields": { "text": "hi" } })
    );
    assert_eq!(h.release(tag_h), OK);

    let note_h = h.alloc(
        h.type_id("Note"),
        &args_of(&[slot_str("hi"), slot_str("m")]),
    );
    assert_eq!(
        one("u_note_tag", args_of(&[slot_handle(note_h)])),
        json!({ "class": "Note", "fields": { "text": "hi", "meta": "m" } })
    );
    assert_eq!(h.release(note_h), OK);

    assert_eq!(
        one("u_color_int", args_of(&[slot_str("Green")])),
        json!({ "enum": "Color", "variant": "Green" })
    );
    assert_eq!(one("u_opts", args_of(&[slot_null()])), Json::Null);

    let ub_h = h.alloc(h.type_id("Ub"), &args_of(&[slot_int(5)]));
    assert_eq!(
        one("u_amb", args_of(&[slot_handle(ub_h)])),
        json!({ "class": "Ub", "fields": { "n": 5 } })
    );
    assert_eq!(h.release(ub_h), OK);

    // Unrelated handle type is refused.
    let addr_h = h.alloc_address("x", 1);
    let r = h.sync("u_note_tag", &args_of(&[slot_handle(addr_h)]));
    assert_eq!(r.0, REFUSED);
    assert_eq!(h.release(addr_h), OK);
}

fn host_int_arg(bytes: &[u8]) -> i64 {
    let mut r = Rd::new(bytes);
    assert_eq!(r.u32(), 1);
    assert_eq!(r.u8(), SLOT_INT, "an int argument");
    r.i64()
}

fn dyn_int(v: i64) -> Vec<u8> {
    slot_int(v)
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_called_once_and_many_times() {
    let h = main_host();
    h.add_host_fn(501, |args| Some((0, dyn_int(host_int_arg(args) * 2))));
    let v = h.returned(
        "apply",
        h.run("apply", &args_of(&[slot_host_fn(501), slot_int(7)])),
    );
    assert_eq!(v, json!(14));
    let v = h.returned(
        "call_many",
        h.run("call_many", &args_of(&[slot_host_fn(501), slot_int(100)])),
    );
    assert_eq!(v, json!(9900));
    let v = h.returned(
        "call_in_task",
        h.run("call_in_task", &args_of(&[slot_host_fn(501), slot_int(5)])),
    );
    assert_eq!(v, json!(10));
    let calls: Vec<u64> = (0..20)
        .map(|i| h.call("apply", &args_of(&[slot_host_fn(501), slot_int(i)])))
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
    h.add_host_fn(502, |_| Some((1, slot_str("nope"))));
    let r = h.run("apply", &args_of(&[slot_host_fn(502), slot_int(1)]));
    assert_eq!(r.0, THREW);
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!("nope"));
    let v = h.returned(
        "call_catch",
        h.run("call_catch", &args_of(&[slot_host_fn(502)])),
    );
    assert_eq!(v, json!("caught"));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sync_call_that_needs_a_host_call() {
    type ReplySyncFn =
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut Res) -> i32;
    let h = main_host();
    let args = args_of(&[slot_host_fn(503), slot_int(20)]);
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
        assert_eq!(read_slot_int(&out[..res.len as usize]), 210);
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
    let c = h.call("apply", &args_of(&[slot_host_fn(504), slot_int(1)]));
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
    assert_eq!(h.host_reply(reply, 0, &dyn_int(1)), 7);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_dropped_notice() {
    let h = main_host();
    let v = h.returned("hold_fn", h.run("hold_fn", &args_of(&[slot_host_fn(505)])));
    assert_eq!(v, json!(0));
    let freed = h.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &no_args());
        h.dropped.lock().unwrap().contains(&505)
    });
    assert!(freed, "no HostFnDropped event for 505");
}

#[test]
fn shared_function_values_are_checked_against_their_types() {
    let h = main_host();
    let add10 = handle_of(&h.returned(
        "make_adder",
        h.sync("make_adder", &args_of(&[slot_int(10)])),
    ));
    let refused = |r: (u32, Vec<u8>), why: &str| {
        assert_eq!(r.0, REFUSED, "{}", text(&r));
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
    refused(
        h.sync("apply_str", &args_of(&[slot_handle(add10), slot_str("x")])),
        "does not match",
    );
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let fn_list_ty = h.func("apply_first")["params"][0]["type"].to_string();
        let fn_list = h.alloc_typed(&fn_list_ty, &args_of(&[slot_handle(add10)]));
        let r = h.sync(
            "apply_first",
            &args_of(&[slot_handle(fn_list), slot_int(1)]),
        );
        assert_eq!(r, (RETURNED, slot_int(11)), "{}", text(&r));
        assert_eq!(h.release(fn_list), OK);
    }
    // Format v7 allows function handles to cross through `unknown`.
    let r = h.sync("echo_unknown", &args_of(&[slot_handle(add10)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let (echoed_h, echoed_kind, _) = read_ref_handle(&r.1);
    assert_eq!((echoed_h, echoed_kind), (add10, KIND_FUNCTION));
    assert_eq!(h.release(echoed_h), OK);

    let v = h.returned(
        "make_adders",
        h.sync("make_adders", &args_of(&[slot_int(1)])),
    );
    let inner = handle_of(&v[0]);
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let r = h.call_value_sync(inner, &args_of(&[slot_int(5)]));
        assert_eq!(r.0, RETURNED, "{}", text(&r));
    }
    refused(
        h.call_value_sync(add10, &args_of(&[slot_str("five")])),
        "expected int",
    );
    assert_eq!(h.release(inner), OK);
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let hh = Arc::clone(&h);
        h.add_host_fn(600, move |args| {
            let mut r = Rd::new(args);
            assert_eq!(r.u32(), 1);
            let (fh, kind, _) = read_ref_handle(&args[4..]);
            assert_eq!(kind, KIND_FUNCTION);
            assert_eq!(hh.release(fh), OK);
            Some((0, slot_int(7)))
        });
        let r = h.run("apply_hof", &args_of(&[slot_host_fn(600)]));
        assert_eq!(r, (RETURNED, slot_int(7)), "{}", text(&r));
        h.add_host_fn(601, |_| Some((0, slot_str("not an int"))));
        let r = h.run("call_catch", &args_of(&[slot_host_fn(601)]));
        let v = h.violation(&r);
        assert!(
            v["message"].as_str().unwrap().contains("host function 601"),
            "{v}"
        );
    }
    assert_eq!(h.release(add10), OK);
}

#[test]
fn shared_nested_unions_and_optionals() {
    let h = main_host();
    let returned = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        r.1
    };
    assert_eq!(returned("opt_union", args_of(&[slot_int(7)])), slot_int(7));
    for f in ["union_opt_member", "alias_ou"] {
        assert_eq!(returned(f, args_of(&[slot_int(7)])), slot_int(7));
        assert_eq!(returned(f, args_of(&[slot_str("a")])), slot_str("a"));
        assert_eq!(returned(f, args_of(&[slot_bool(true)])), slot_bool(true));
        assert_eq!(returned(f, args_of(&[slot_null()])), slot_null());
        // Bogus slot tag 16 is refused in Format v7.
        let r = h.sync(f, &args_of(&[vec![16, 0, 0, 0, 0, 1]]));
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
    }
    let hou_h = h.alloc(h.type_id("HoldsOU"), &args_of(&[slot_bool(false)]));
    assert_eq!(
        h.returned(
            "holds_ou",
            h.sync("holds_ou", &args_of(&[slot_handle(hou_h)]))
        ),
        json!({ "class": "HoldsOU", "fields": { "v": false } })
    );
    assert_eq!(h.release(hou_h), OK);

    let list_ty = h.func("list_ou")["params"][0]["type"].to_string();
    let list_h = h.alloc_typed(
        &list_ty,
        &args_of(&[slot_int(7), slot_bool(true), slot_null()]),
    );
    assert_eq!(
        h.returned(
            "list_ou",
            h.sync("list_ou", &args_of(&[slot_handle(list_h)]))
        ),
        json!([7, true, null])
    );
    assert_eq!(h.release(list_h), OK);
}

#[test]
fn shared_union_member_index_form() {
    let h = main_host();
    // Format v7 uses typed list handles rather than v5 tag-16 member prefixes.
    let empty_int = h.alloc_typed(r#"{"kind":"list","of":{"kind":"int"}}"#, &no_args());
    let empty_str = h.alloc_typed(r#"{"kind":"list","of":{"kind":"string"}}"#, &no_args());
    let int_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(4), slot_int(5)]),
    );
    let bool_list = h.alloc_typed(r#"{"kind":"list","of":{"kind":"bool"}}"#, &no_args());

    assert_eq!(
        h.returned(
            "echo_lists",
            h.sync("echo_lists", &args_of(&[slot_handle(empty_int)]))
        ),
        json!([])
    );
    assert_eq!(
        h.returned(
            "echo_lists",
            h.sync("echo_lists", &args_of(&[slot_handle(empty_str)]))
        ),
        json!([])
    );
    assert_eq!(
        h.returned(
            "echo_lists",
            h.sync("echo_lists", &args_of(&[slot_handle(int_list)]))
        ),
        json!([4, 5])
    );
    assert_eq!(
        h.sync("echo_lists", &args_of(&[slot_handle(bool_list)])).0,
        REFUSED
    );
    let r = h.sync("echo_unknown", &args_of(&[vec![16, 0, 0, 0, 0]]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    for lh in [empty_int, empty_str, int_list, bool_list] {
        assert_eq!(h.release(lh), OK);
    }
}

#[test]
fn shared_bigint_literal_types() {
    let h = main_host();
    assert_eq!(
        h.func("lit_big")["returns"],
        json!({ "kind": "literal", "value": "5", "bigint": true })
    );
    let big = |n: u8| args_of(&[slot_bigint(false, &[n])]);
    let r = h.sync("lit_big", &big(5));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let r = h.sync("lit_big", &big(6));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(text(&r).contains("expected 5n"), "{}", text(&r));
    let v = h.returned("big_lit", h.sync("big_lit", &no_args()));
    assert_eq!(
        v,
        json!({ "neg": false, "mag": [0, 0, 0, 0, 0, 0, 0, 128] }),
        "{v}"
    );
    let v = h.returned("big_neg_lit", h.sync("big_neg_lit", &no_args()));
    let mut mag = vec![255u8; 15];
    mag.push(127);
    assert_eq!(v, json!({ "neg": true, "mag": mag }), "{v}");
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) {
        let v = h.returned("big_lit_text", h.sync("big_lit_text", &no_args()));
        assert_eq!(v, json!("9223372036854775808"), "{v}");
    }
    let v = h.returned(
        "pick_big",
        h.sync("pick_big", &args_of(&[slot_bool(false)])),
    );
    assert_eq!(v, json!({ "neg": false, "mag": [2] }));
}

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
    let v = panic_of("oob", args_of(&[slot_int(7)]));
    assert!(class_is(&v, "IndexOutOfBounds"), "{v}");
    assert_eq!(v["fields"], json!({ "index": 7, "length": 3 }), "{v}");
    let v = panic_of("missing_key", args_of(&[slot_str("zz")]));
    assert!(class_is(&v, "MapKeyNotFound"), "{v}");
    assert_eq!(v["fields"], json!({ "key": "zz" }), "{v}");
    for msg in [
        "panic: DivisionByZero",
        "panic: StackOverflow: fake",
        "IndexOutOfBounds: whatever",
        "IndexOutOfBounds: index 1 out of range for length 0",
    ] {
        assert_eq!(threw("throw_str", args_of(&[slot_str(msg)])), json!(msg));
    }
    let v = panic_of("divide", args_of(&[slot_int(1), slot_int(0)]));
    assert!(class_is(&v, "DivisionByZero"), "{v}");
    if cfg!(any(
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )) && !stack_overflow_crashes_the_runtime_here()
    {
        let v = panic_of("recurse_forever", args_of(&[slot_int(0)]));
        assert!(class_is(&v, "StackOverflow"), "{v}");
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[ignore = "runtime: UNHANDLED events need a task-failed hook the runtime does not offer (no library sends the event yet)"]
fn shared_unhandled_failures() {
    let h = main_host();
    let seen = h.call("spawn_fail_awaited", &args_of(&[slot_int(41)]));
    let v = h.returned("spawn_fail_awaited", h.wait(seen, Duration::from_secs(60)));
    assert_eq!(v, json!("caught"));
    let lost = h.call("spawn_fail_unawaited", &args_of(&[slot_int(42)]));
    let v = h.returned(
        "spawn_fail_unawaited",
        h.wait(lost, Duration::from_secs(60)),
    );
    assert_eq!(v, json!(0));
    let reported = h.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &no_args());
        h.unhandled.lock().unwrap().iter().any(|e| e.0 == lost)
    });
    assert!(reported, "no Unhandled event for call {lost}");
    let events = h.unhandled.lock().unwrap().clone();
    let (_, status, bytes) = events.iter().find(|e| e.0 == lost).unwrap();
    assert_eq!(*status, THREW);
    let err = h.dyn_dec(&mut Rd::new(bytes));
    assert_eq!(err["class"], "Boom", "{err}");
    assert_eq!(err["fields"]["code"], 42, "{err}");
    for _ in 0..3 {
        let _ = h.sync("collect", &no_args());
    }
    assert!(
        !h.unhandled.lock().unwrap().iter().any(|e| e.0 == seen),
        "an awaited failure was reported"
    );
}

#[test]
fn shared_unions_cross_flat() {
    let h = main_host();
    let int = json!({ "kind": "int" });
    let string = json!({ "kind": "string" });
    let boolean = json!({ "kind": "bool" });
    let opt = |members: Vec<Json>| json!({ "kind": "optional", "of": { "kind": "union", "members": members } });
    let returned = |f: &str, args: Vec<u8>| {
        let r = h.sync(f, &args);
        assert_eq!(r.0, RETURNED, "{f}: {}", text(&r));
        r.1
    };

    assert_eq!(
        h.func("opt_union")["params"][0]["type"],
        opt(vec![int.clone(), string.clone()])
    );
    assert_eq!(returned("opt_union", args_of(&[slot_int(7)])), slot_int(7));
    assert_eq!(
        returned("opt_union", args_of(&[slot_str("a")])),
        slot_str("a")
    );
    assert_eq!(returned("opt_union", args_of(&[slot_null()])), slot_null());

    let flat3 = opt(vec![boolean.clone(), int.clone(), string]);
    for f in ["union_opt_member", "alias_ou"] {
        assert_eq!(h.func(f)["params"][0]["type"], flat3, "{f}");
        assert_eq!(h.func(f)["returns"], flat3, "{f}");
        assert_eq!(returned(f, args_of(&[slot_int(7)])), slot_int(7));
        assert_eq!(returned(f, args_of(&[slot_str("a")])), slot_str("a"));
        assert_eq!(returned(f, args_of(&[slot_bool(true)])), slot_bool(true));
        assert_eq!(returned(f, args_of(&[slot_null()])), slot_null());
    }

    let def = h.type_def(u64::from(h.type_id("HoldsOU")));
    assert_eq!(def["fields"][0]["type"], flat3);
    for (slot, want) in [
        (slot_int(7), json!(7)),
        (slot_bool(false), json!(false)),
        (slot_null(), Json::Null),
    ] {
        let hou = h.alloc(h.type_id("HoldsOU"), &args_of(&[slot]));
        assert_eq!(
            h.returned(
                "holds_ou",
                h.sync("holds_ou", &args_of(&[slot_handle(hou)]))
            ),
            json!({ "class": "HoldsOU", "fields": { "v": want } })
        );
        assert_eq!(h.release(hou), OK);
    }

    assert_eq!(
        h.func("list_ou")["params"][0]["type"],
        json!({ "kind": "list", "of": flat3 })
    );
    let list_h = h.alloc_typed(
        &json!({ "kind": "list", "of": flat3 }).to_string(),
        &args_of(&[slot_int(7), slot_str("a"), slot_bool(true), slot_null()]),
    );
    assert_eq!(
        h.returned(
            "list_ou",
            h.sync("list_ou", &args_of(&[slot_handle(list_h)]))
        ),
        json!([7, "a", true, null])
    );
    assert_eq!(h.release(list_h), OK);

    assert_eq!(
        h.func("dup_member")["returns"],
        opt(vec![boolean.clone(), int.clone()])
    );
    assert_eq!(returned("dup_member", args_of(&[slot_int(7)])), slot_int(7));
    assert_eq!(
        returned("dup_member", args_of(&[slot_bool(true)])),
        slot_bool(true)
    );
    assert_eq!(returned("dup_member", args_of(&[slot_null()])), slot_null());

    assert_eq!(
        h.func("alias_dup")["returns"],
        json!({ "kind": "union", "members": [boolean, int] })
    );
    assert_eq!(returned("alias_dup", args_of(&[slot_int(7)])), slot_int(7));
    assert_eq!(
        returned("alias_dup", args_of(&[slot_bool(true)])),
        slot_bool(true)
    );

    assert_eq!(h.func("null_nested")["returns"], opt(vec![boolean, int]));
    assert_eq!(
        returned("null_nested", args_of(&[slot_bool(true)])),
        slot_bool(true)
    );
    assert_eq!(
        returned("null_nested", args_of(&[slot_int(7)])),
        slot_int(7)
    );
    assert_eq!(
        returned("null_nested", args_of(&[slot_null()])),
        slot_null()
    );

    assert_eq!(h.func("throw_ou")["throws"], flat3);
    for slot in [slot_int(7), slot_str("a"), slot_bool(true)] {
        let r = h.sync("throw_ou", &args_of(std::slice::from_ref(&slot)));
        assert_eq!(r.0, THREW, "{}", text(&r));
        assert!(
            r.1.starts_with(&slot),
            "got {:?}, want prefix {slot:?}",
            r.1
        );
        let mut tr = Rd::new(&r.1[slot.len()..]);
        let frames = tr.u32();
        assert!(frames >= 1, "expected stack trace frames, got {frames}");
        for _ in 0..frames {
            let _ = tr.str();
        }
        assert!(tr.done(), "unexpected trailing bytes");
    }
}

const HOST_CALL: i32 = 6;
const UNKNOWN_REPLY: i32 = 7;
const WRONG_REPLY: i32 = 8;

type ReplySyncFn =
    unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut Res) -> i32;

impl Host {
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
    let other = handle_of(&h.returned(
        "make_thrower_other",
        h.sync("make_thrower_other", &no_args()),
    ));
    let r = h.sync("catch_code", &args_of(&[slot_handle(other)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    let waits = text(&r).contains("cannot switch tasks");
    assert!(
        text(&r).contains("does not match")
            || (waits
                && !cfg!(any(
                    target_arch = "aarch64",
                    all(target_arch = "x86_64", not(windows))
                ))),
        "{}",
        text(&r)
    );
    let boom = handle_of(&h.returned("make_thrower_boom", h.sync("make_thrower_boom", &no_args())));
    let r = h.sync("catch_code", &args_of(&[slot_handle(boom)]));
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_replies_are_checked_against_the_function_type() {
    let h = main_host();
    let boom_h = h.alloc(h.type_id("Boom"), &args_of(&[slot_int(7), slot_str("x")]));
    h.add_host_fn(610, move |_| Some((1, slot_handle(boom_h))));
    let v = h.returned(
        "catch_code",
        h.run("catch_code", &args_of(&[slot_host_fn(610)])),
    );
    assert_eq!(v, json!(7));
    assert_eq!(h.release(boom_h), OK);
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
    h.add_host_fn(611, |_| Some((1, dyn_int(0x4141_4141_4141))));
    refused(
        h.run("catch_code", &args_of(&[slot_host_fn(611)])),
        611,
        "thrown value",
    );
    h.add_host_fn(612, |_| Some((0, slot_str("seven"))));
    refused(
        h.run("catch_code", &args_of(&[slot_host_fn(612)])),
        612,
        "result",
    );
    h.add_host_fn(613, |_| Some((1, slot_str("x"))));
    refused(
        h.run("apply_never", &args_of(&[slot_host_fn(613), slot_int(1)])),
        613,
        "declares no throws",
    );
    h.add_host_fn(614, |_| Some((0, vec![0xff])));
    refused(
        h.run("catch_code", &args_of(&[slot_host_fn(614)])),
        614,
        "does not fit",
    );
    let (rc, res, _) = h.sync_rc("catch_code", &args_of(&[slot_host_fn(615)]), 0);
    assert_eq!(rc, HOST_CALL);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 1, &dyn_int(5));
    assert_eq!(rc, OK);
    let r = (res.status, out);
    refused(r, 615, "thrown value");
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_calls_belong_to_the_running_call() {
    let h = main_host();
    let holder = handle_of(&h.returned(
        "make_holder",
        h.sync("make_holder", &args_of(&[slot_host_fn(620)])),
    ));
    let args = args_of(&[slot_handle(holder), slot_int(3)]);
    let (rc, res, out) = h.sync_rc("holder_run", &args, 30_000);
    assert_eq!(rc, HOST_CALL, "the host call came through another way");
    assert_eq!(res.host_fn, 620);
    assert_eq!(host_int_arg(&out), 3);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(42));
    assert_eq!((rc, res.status), (OK, RETURNED));
    assert_eq!(read_slot_int(&out), 42);
    h.add_host_fn(620, |args| Some((0, dyn_int(host_int_arg(args) * 10))));
    let c = h.call("holder_run", &args_of(&[slot_handle(holder), slot_int(4)]));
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
    h.add_host_fn(621, |_| Some((0, dyn_int(1))));
    let c = h.call("call_later", &args_of(&[slot_host_fn(621), slot_int(50)]));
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_sync_from_another_thread() {
    let h = main_host();
    let (rc, res, _) = h.sync_rc("apply", &args_of(&[slot_host_fn(630), slot_int(5)]), 0);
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
    assert_eq!(read_slot_int(&out), 50);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_functions_and_sync_deadlines() {
    let h = main_host();
    let (rc, res, _) = h.sync_rc("apply", &args_of(&[slot_host_fn(640), slot_int(1)]), 0);
    assert_eq!(rc, HOST_CALL);
    assert_eq!(h.host_reply(res.reply, 0, &dyn_int(9)), WRONG_REPLY);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 0, &dyn_int(10));
    assert_eq!((rc, res.status), (OK, RETURNED));
    assert_eq!(read_slot_int(&out), 10);
    h.add_host_fn(641, |_| None);
    let c = h.call("apply", &args_of(&[slot_host_fn(641), slot_int(1)]));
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
    let (rc, res, _) = h.sync_rc("apply", &args_of(&[slot_host_fn(642), slot_int(1)]), 100);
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

#[test]
fn shared_digest_covers_function_types_and_defaults() {
    let a = digest_of("digest_sig_a", DIGEST_SIG_A);
    assert_ne!(digest_of("digest_sig_b", DIGEST_SIG_B), a);
    assert_ne!(digest_of("digest_sig_c", DIGEST_SIG_C), a);
    let d = digest_of("digest_default_a", DIGEST_DEFAULT_A);
    assert_ne!(digest_of("digest_default_b", DIGEST_DEFAULT_B), d);
    assert_eq!(digest_of("digest_default_spaces", DIGEST_DEFAULT_SPACES), d);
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
    h.add_host_fn(650, |args| {
        let x = host_int_arg(args);
        if x == 1 {
            thread::sleep(Duration::from_secs(2));
        }
        Some((0, dyn_int(x)))
    });
    let c = h.call("call_many", &args_of(&[slot_host_fn(650), slot_int(2)]));
    let started = Instant::now();
    let mut worst = Duration::ZERO;
    while started.elapsed() < Duration::from_millis(2500) {
        let t = Instant::now();
        let r = h.sync("churn", &args_of(&[slot_int(2000)]));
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
        let c = h.call("apply", &args_of(&[slot_host_fn(660), slot_int(1)]));
        let reply = host_call_of(&h, c);
        let h2 = Arc::clone(&h);
        let racer = thread::spawn(move || {
            if what == "cancel" {
                h2.cancel(c)
            } else {
                h2.host_reply(reply, 0, &dyn_int(1))
            }
        });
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_any_throws_type_where_none_is_declared() {
    let h = main_host();
    let handle = |f: &str| handle_of(&h.returned(f, h.sync(f, &no_args())));
    let makers = [
        ("make_thrower_boom", "boom 1 boom"),
        ("make_throw_enum", "color"),
        ("make_throw_str", "str s"),
    ];
    for (maker, matched) in makers {
        for _ in 0..20 {
            let f = handle(maker);
            let arg = args_of(&[slot_handle(f)]);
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
            assert_eq!(h.sync("collect", &no_args()).0, RETURNED);
            assert_eq!(h.release(f), OK);
        }
    }
    h.add_host_fn(670, |_| Some((1, slot_str("from host"))));
    let v = h.returned(
        "catch_any",
        h.run("catch_any", &args_of(&[slot_host_fn(670)])),
    );
    assert_eq!(v, json!("str from host"));
    let mut map_payload = 2u32.to_le_bytes().to_vec();
    map_payload.extend(slot_str("code"));
    map_payload.extend(slot_int(3));
    map_payload.extend(slot_str("msg"));
    map_payload.extend(slot_str("m"));
    let map_h = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}"#,
        &map_payload,
    );
    h.add_host_fn(671, move |_| Some((1, slot_handle(map_h))));
    let v = h.returned(
        "catch_any",
        h.run("catch_any", &args_of(&[slot_host_fn(671)])),
    );
    assert_eq!(v, json!("other"), "a map stays a map under `unknown`");
    assert_eq!(h.release(map_h), OK);
}

#[test]
fn shared_bigint_literals_compare_by_limbs() {
    let h = main_host();
    let t = Instant::now();
    let r = h.sync(
        "lit_big",
        &args_of(&[slot_bigint(false, &vec![0x5a; 192 * 1024])]),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    let mut five = vec![5u8];
    five.extend(std::iter::repeat_n(0u8, 64 * 1024));
    let r = h.sync("lit_big", &args_of(&[slot_bigint(false, &five)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let v = h.returned(
        "big_lists",
        h.sync("big_lists", &args_of(&[slot_bool(false)])),
    );
    assert_eq!(v, json!([{ "neg": false, "mag": [2] }]));
}

#[test]
fn shared_handle_ids_belong_to_one_library_and_init() {
    type ShutdownFn = unsafe extern "C" fn();
    let path = pack_shared("boundary_handle_ids", OTHER_SRC);
    let host = Host::load(&path, false);
    let tok = |h: &Host| handle_of(&h.returned("make_token", h.sync("make_token", &no_args())));
    let old = tok(&host);
    let r = host.sync("token_cancelled", &args_of(&[slot_handle(old)]));
    assert_eq!(host.returned("token_cancelled", r), json!(false));
    // SAFETY: the symbols have the declared C signatures; this copy is ours.
    unsafe {
        let shutdown: ShutdownFn = *host.lib.get(b"baml_lib_shutdown").unwrap();
        shutdown();
    }
    let host = Host::load(&path, false);
    let new = tok(&host);
    assert_ne!(new, old);
    let r = host.sync("token_cancelled", &args_of(&[slot_handle(old)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(host.release(old), 5, "UNKNOWN_HANDLE");
    let main = main_host();
    let theirs = handle_of(&main.returned("make_token", main.sync("make_token", &no_args())));
    let r = host.sync("token_cancelled", &args_of(&[slot_handle(theirs)]));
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

#[test]
fn shared_finished_calls_leave_no_deadline_entry() {
    let path = pack_shared("boundary_deadline_entries", OTHER_SRC);
    let host = Host::load(&path, false);
    let args = args_of(&[slot_int(2)]);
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

#[test]
fn shared_union_rule_follows_the_sdk() {
    let h = main_host();
    let float_of = |i: i64| h.sync("u_float_str", &args_of(&[slot_int(i)]));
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
        assert_eq!(h.returned("u_float_str", r), json!(f), "{i}");
    }

    let is_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}"#,
        &args_of(&[slot_int(1), slot_str("a")]),
    );
    assert_eq!(
        h.returned(
            "u_nat_lists",
            h.sync("u_nat_lists", &args_of(&[slot_handle(is_list)]))
        ),
        json!([1, "a"])
    );
    for f in ["u_fl_is", "u_is_fl", "u_is_i"] {
        assert_eq!(
            h.returned(f, h.sync(f, &args_of(&[slot_handle(is_list)]))),
            json!([1, "a"]),
            "{f}"
        );
    }
    let int_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1)]),
    );
    for f in ["u_fl_is", "u_is_fl", "u_if_fl", "u_fl_if"] {
        let r = h.sync(f, &args_of(&[slot_handle(int_list)]));
        assert_eq!(r.0, REFUSED, "{f}: {}", text(&r));
    }
    assert_eq!(
        h.returned(
            "u_is_i",
            h.sync("u_is_i", &args_of(&[slot_handle(int_list)]))
        ),
        json!([1])
    );
    let if_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"union","members":[{"kind":"int"},{"kind":"float"}]}}"#,
        &args_of(&[slot_int(1), slot_float(2.5)]),
    );
    assert_eq!(
        h.returned(
            "u_if_fl",
            h.sync("u_if_fl", &args_of(&[slot_handle(if_list)]))
        ),
        json!([1, 2.5])
    );
    for lh in [is_list, int_list, if_list] {
        assert_eq!(h.release(lh), OK);
    }

    let list2 = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(7), slot_int(8)]),
    );
    let tup2 = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"int"},{"kind":"int"}]}"#,
        &args_of(&[slot_int(7), slot_int(8)]),
    );
    for name in ["u_lt", "u_tl"] {
        assert_eq!(
            h.returned(name, h.sync(name, &args_of(&[slot_handle(list2)]))),
            json!([7, 8]),
            "{name}: [7, 8]"
        );
        assert_eq!(
            h.returned(name, h.sync(name, &args_of(&[slot_handle(tup2)]))),
            json!({ "tuple": [7, 8] }),
            "{name}: (7, 8)"
        );
    }
    let hlt_l = h.alloc(h.type_id("Hlt"), &args_of(&[slot_handle(list2)]));
    let hlt_t = h.alloc(h.type_id("Hlt"), &args_of(&[slot_handle(tup2)]));
    assert_eq!(
        h.returned(
            "u_lt_field",
            h.sync("u_lt_field", &args_of(&[slot_handle(hlt_l)]))
        )["fields"]["v"],
        json!([7, 8])
    );
    assert_eq!(
        h.returned(
            "u_lt_field",
            h.sync("u_lt_field", &args_of(&[slot_handle(hlt_t)]))
        )["fields"]["v"],
        json!({ "tuple": [7, 8] })
    );
    assert_eq!(h.release(hlt_l), OK);
    assert_eq!(h.release(hlt_t), OK);

    let elems_ty = h.func("u_lt_elems")["params"][0]["type"].to_string();
    let elems_h = h.alloc_typed(
        &elems_ty,
        &args_of(&[slot_handle(list2), slot_handle(tup2)]),
    );
    assert_eq!(
        h.returned(
            "u_lt_elems",
            h.sync("u_lt_elems", &args_of(&[slot_handle(elems_h)]))
        ),
        json!([[7, 8], { "tuple": [7, 8] }])
    );
    assert_eq!(h.release(elems_h), OK);
    assert_eq!(h.release(list2), OK);
    assert_eq!(h.release(tup2), OK);
}

#[test]
fn shared_member_form_inside_a_union_member() {
    let h = main_host();
    let cm = h.alloc(h.type_id("Cm"), &args_of(&[slot_int(7)]));
    let v = h.returned("u_cm", h.sync("u_cm", &args_of(&[slot_handle(cm)])));
    assert_eq!(v, json!({ "class": "Cm", "fields": { "v": 7 } }));
    assert_eq!(h.release(cm), OK);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_refused_task_makes_no_more_host_calls() {
    let h = main_host();
    h.add_host_fn(680, |_| Some((0, slot_str("not an int"))));
    let r = h.run("host_loop", &args_of(&[slot_host_fn(680)]));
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_bigint_literal_reply_names_the_literal() {
    let h = main_host();
    h.add_host_fn(681, |_| Some((0, slot_bigint(false, &[6]))));
    let r = h.run("apply_big", &args_of(&[slot_host_fn(681)]));
    let v = h.violation(&r);
    assert!(
        v["message"].as_str().unwrap().contains("expected 5n"),
        "{v}"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_sync_deadline_drops_queued_host_calls() {
    let h = main_host();
    // A deadline long enough for the first host call to arrive under the
    // stress modes; the sleep takes the call past it.
    // (8 s: under GC stress with the whole suite running in parallel, 3 s
    // was sometimes too short for the first host call.)
    let (rc, res, _) = h.sync_rc("two_hosts", &args_of(&[slot_host_fn(682)]), 8_000);
    assert_eq!(rc, HOST_CALL);
    thread::sleep(Duration::from_millis(8_500));
    let (rc, res2, _) = h.reply_sync_rc(res.reply, 0, &dyn_int(1));
    assert_eq!(
        (rc, res2.status, res2.kind),
        (OK, TIMED_OUT, 1),
        "a queued host call came back"
    );
}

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

fn he_bytes(msg: &str, class: &str, lang: &str, tb: Option<&str>, token: u64) -> Vec<u8> {
    let tb_slot = match tb {
        Some(t) => slot_str(t),
        None => slot_null(),
    };
    args_of(&[
        slot_str(msg),
        slot_str(class),
        slot_str(lang),
        tb_slot,
        slot_host_value(token),
    ])
}

fn spin_value(n: i64) -> i64 {
    (n / 7) * 21 + (0..n % 7).sum::<i64>()
}

impl Host {
    fn violation(&self, r: &(u32, Vec<u8>)) -> Json {
        assert_eq!(r.0, PANICKED, "{}", text(r));
        let v = self.dyn_dec(&mut Rd::new(&r.1));
        assert!(
            v["class"] == "HostContractViolation"
                || v["class"] == "baml.panics.HostContractViolation",
            "{v}"
        );
        v["fields"].clone()
    }

    fn fn_drops(&self, id: u64) -> usize {
        self.dropped
            .lock()
            .unwrap()
            .iter()
            .filter(|&&d| d == id)
            .count()
    }

    fn hv_drops(&self, token: u64) -> usize {
        self.hv_dropped
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, t)| *t == token)
            .count()
    }

    fn collect_until_dropped(&self, want: &[(u64, usize)]) {
        let ok = self.wait_for(Duration::from_secs(60), |h| {
            let _ = h.sync("collect", &no_args());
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
            let _ = self.sync("collect", &no_args());
            thread::sleep(Duration::from_millis(20));
        }
        for &(t, n) in want {
            assert_eq!(self.hv_drops(t), n, "events for token {t}");
        }
    }
}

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
    assert_eq!(ty("baml.spawn.CancelToken")["kind"], "opaque");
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

#[test]
fn shared_host_values_cross_in_every_position() {
    let h = hv_host();
    let tok = |t: u64| json!({ "host_value": t });
    let v = h.returned(
        "hv_echo",
        h.sync("hv_echo", &args_of(&[slot_host_value(11)])),
    );
    assert_eq!(v, tok(11));

    let list_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"host_value"}}"#,
        &args_of(&[slot_host_value(12), slot_host_value(13)]),
    );
    let v = h.returned(
        "hv_list",
        h.sync("hv_list", &args_of(&[slot_handle(list_h)])),
    );
    assert_eq!(v, json!([tok(12), tok(13)]));
    assert_eq!(h.release(list_h), OK);

    let box_h = h.alloc(
        h.type_id("Box"),
        &args_of(&[slot_host_value(14), slot_int(3)]),
    );
    let v = h.returned("hv_box", h.sync("hv_box", &args_of(&[slot_handle(box_h)])));
    assert_eq!(
        v,
        json!({ "class": "Box", "fields": { "v": tok(14), "n": 3 } })
    );
    assert_eq!(h.release(box_h), OK);

    let v = h.returned(
        "hv_make_box",
        h.sync("hv_make_box", &args_of(&[slot_host_value(15)])),
    );
    assert_eq!(
        v,
        json!({ "class": "Box", "fields": { "v": tok(15), "n": 7 } })
    );

    let mut mp = 1u32.to_le_bytes().to_vec();
    mp.extend(slot_str("k"));
    mp.extend(slot_host_value(16));
    let map_h = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"host_value"}}"#,
        &mp,
    );
    let v = h.returned("hv_map", h.sync("hv_map", &args_of(&[slot_handle(map_h)])));
    assert_eq!(v, json!({ "map": [["k", tok(16)]] }));
    assert_eq!(h.release(map_h), OK);

    let v = h.returned("hv_opt", h.sync("hv_opt", &args_of(&[slot_host_value(17)])));
    assert_eq!(v, tok(17));
    let v = h.returned("hv_opt", h.sync("hv_opt", &args_of(&[slot_null()])));
    assert_eq!(v, Json::Null);

    let tup_h = h.alloc_typed(
        r#"{"kind":"tuple","items":[{"kind":"host_value"},{"kind":"int"}]}"#,
        &args_of(&[slot_host_value(18), slot_int(9)]),
    );
    let v = h.returned(
        "hv_tuple",
        h.sync("hv_tuple", &args_of(&[slot_handle(tup_h)])),
    );
    assert_eq!(v, json!({ "tuple": [tok(18), 9] }));
    assert_eq!(h.release(tup_h), OK);

    let v = h.returned(
        "hv_union",
        h.sync("hv_union", &args_of(&[slot_host_value(19)])),
    );
    assert_eq!(v, tok(19));
    let v = h.returned("hv_union", h.sync("hv_union", &args_of(&[slot_int(5)])));
    assert_eq!(v, json!(5));

    let unk_list = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"unknown"}}"#,
        &args_of(&[slot_host_value(20)]),
    );
    let v = h.returned(
        "hv_unknown",
        h.sync("hv_unknown", &args_of(&[slot_handle(unk_list)])),
    );
    assert_eq!(v, json!([tok(20)]));
    assert_eq!(h.release(unk_list), OK);

    let v = h.returned(
        "hv_as_unknown",
        h.sync("hv_as_unknown", &args_of(&[slot_host_value(21)])),
    );
    assert_eq!(v, tok(21));

    // Thrown: flat SLOT_HOST_VALUE followed by the BAML stack trace.
    let r = h.sync("hv_throw", &args_of(&[slot_host_value(22)]));
    assert_eq!(r.0, THREW, "{}", text(&r));
    let want = slot_host_value(22);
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

    // Non-host-value slots are refused for baml.host.Value.
    let r = h.sync("hv_echo", &args_of(&[slot_int(23)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    let r = h.sync("hv_echo", &args_of(&[W::new().u8(17).u64(24).bytes()]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_are_dropped_once_per_send() {
    let h = hv_host();
    let mut calls = Vec::new();
    for i in 0..20 {
        let c = h.call("hv_drop", &args_of(&[slot_host_value(1000 + i)]));
        calls.push((c, 1000 + i));
    }
    for &(c, _) in &calls {
        assert_eq!(h.wait(c, Duration::from_secs(60)).0, RETURNED);
    }
    for _ in 0..2 {
        let v = h.returned(
            "hv_echo",
            h.run("hv_echo", &args_of(&[slot_host_value(1100)])),
        );
        assert_eq!(v, json!({ "host_value": 1100 }));
    }
    let list_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"host_value"}}"#,
        &args_of(&[
            slot_host_value(1101),
            slot_host_value(1102),
            slot_host_value(1101),
        ]),
    );
    let r = h.run("hv_list", &args_of(&[slot_handle(list_h)]));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let (ret_h, _, _) = read_ref_handle(&r.1);
    assert_eq!(h.release(ret_h), OK);
    assert_eq!(h.release(list_h), OK);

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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_sent_twice_in_one_call_are_one_value() {
    let h = hv_host();
    let yes = (RETURNED, slot_bool(true));
    assert_eq!(
        h.sync(
            "hv_same",
            &args_of(&[slot_host_value(2001), slot_host_value(2001)])
        ),
        yes
    );
    assert_eq!(
        h.sync(
            "hv_same",
            &args_of(&[slot_host_value(2002), slot_host_value(2003)])
        ),
        (RETURNED, slot_bool(false))
    );
    let lh = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"host_value"}}"#,
        &args_of(&[slot_host_value(2004), slot_host_value(2004)]),
    );
    assert_eq!(h.sync("hv_list_same", &args_of(&[slot_handle(lh)])), yes);
    assert_eq!(h.release(lh), OK);

    let fh = h.alloc(
        h.type_id("HvTwo"),
        &args_of(&[slot_host_value(2005), slot_host_value(2005)]),
    );
    assert_eq!(h.sync("hv_fields_same", &args_of(&[slot_handle(fh)])), yes);
    assert_eq!(h.release(fh), OK);

    let mut mp = 2u32.to_le_bytes().to_vec();
    mp.extend(slot_str("x"));
    mp.extend(slot_host_value(2006));
    mp.extend(slot_str("y"));
    mp.extend(slot_host_value(2006));
    let mh = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"host_value"}}"#,
        &mp,
    );
    assert_eq!(h.sync("hv_map_same", &args_of(&[slot_handle(mh)])), yes);
    assert_eq!(h.release(mh), OK);

    // Sending the same token twice as keys in one `alloc_typed` map overwrites
    // the single entry rather than creating two distinct keys.
    let mut kmp = 2u32.to_le_bytes().to_vec();
    kmp.extend(slot_host_value(2007));
    kmp.extend(slot_int(1));
    kmp.extend(slot_host_value(2007));
    kmp.extend(slot_int(5));
    let kmh = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"host_value"},"value":{"kind":"int"}}"#,
        &kmp,
    );
    let entries = h.map_entries(kmh);
    let mut er = Rd::new(&entries);
    assert_eq!(
        er.u32(),
        1,
        "duplicate host_value map key should deduplicate"
    );
    assert_eq!(h.dec_slot(&mut er, false), json!({ "host_value": 2007 }));
    assert_eq!(h.dec_slot(&mut er, false), json!(5));
    assert!(er.done());
    assert_eq!(h.release(kmh), OK);

    h.add_host_fn(2100, |args| Some((0, args[4..].to_vec())));
    let r = h.run(
        "hv_reply_same",
        &args_of(&[slot_host_fn(2100), slot_host_value(2008)]),
    );
    assert_eq!(r, yes, "{}", text(&r));
    let r = h.run(
        "hv_reply_same_after_collect",
        &args_of(&[slot_host_fn(2100), slot_host_value(2009)]),
    );
    assert_eq!(r, yes, "{}", text(&r));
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
    assert!(
        h.wait_for(Duration::from_secs(30), |h| h.stats()["call_host_values"]
            == 0),
        "call_host_values never drained: {}",
        h.stats()
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_across_calls_are_two_values_until_a_weak_table() {
    let h = hv_host();
    let keeper = handle_of(&h.returned(
        "hv_keeper",
        h.sync("hv_keeper", &args_of(&[slot_host_value(2201)])),
    ));
    let r = h.sync(
        "hv_keeper_same",
        &args_of(&[slot_handle(keeper), slot_host_value(2201)]),
    );
    assert_eq!(r, (RETURNED, slot_bool(false)), "{}", text(&r));
    assert_eq!(h.release(keeper), OK);
    h.collect_until_dropped(&[(2201, 2)]);
    assert_eq!(h.hv_drops(2201), 2);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_values_kept_across_collections() {
    let h = hv_host();
    let keeper = handle_of(&h.returned(
        "hv_keeper",
        h.sync("hv_keeper", &args_of(&[slot_host_value(3000)])),
    ));
    for _ in 0..5 {
        let _ = h.sync("collect", &no_args());
    }
    let v = h.returned(
        "hv_from_keeper",
        h.sync("hv_from_keeper", &args_of(&[slot_handle(keeper)])),
    );
    assert_eq!(v, json!({ "host_value": 3000 }));
    let v = h.returned(
        "hv_churn",
        h.sync("hv_churn", &args_of(&[slot_host_value(3001), slot_int(20)])),
    );
    assert_eq!(v, json!({ "host_value": 3001 }));
    for _ in 0..3 {
        let _ = h.sync("collect", &no_args());
    }
    assert_eq!(h.hv_drops(3000), 0, "dropped while the keeper holds it");
    assert_eq!(h.release(keeper), OK);
    h.collect_until_dropped(&[(3000, 1), (3001, 1)]);
}

#[test]
fn shared_host_values_in_refused_bytes() {
    let h = hv_host();
    // Refused on arg 0 (bool expected, got int), while arg 1 carries host value 4000.
    let r = h.sync("hv_pair", &args_of(&[slot_int(2), slot_host_value(4000)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Refused on extra/unknown tag slot after host value 4001.
    let r = h.sync("hv_unknown", &args_of(&[slot_host_value(4001), vec![99]]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    // Truncated host value slot: 4002 is never read or reported.
    let r = h.sync(
        "hv_echo",
        &args_of(&[W::new().u8(SLOT_HOST_VALUE).u32(4002).bytes()]),
    );
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    h.collect_until_dropped(&[(4000, 1), (4001, 1)]);
    assert_eq!(h.hv_drops(4002), 0);
}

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
    let _ = host.sync("hv_drop", &args_of(&[slot_host_value(5001)]));
    let ok = host.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &no_args());
        drain(h).contains(&(5, 5001))
    });
    assert!(ok, "no event for 5001");
    let keeper = handle_of(&host.returned(
        "hv_keeper",
        host.sync("hv_keeper", &args_of(&[slot_host_value(5000)])),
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
        let _ = host.sync("collect", &no_args());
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
        h.run("he_fields", &args_of(&[slot_host_fn(701)])),
    );
    assert_eq!(v, json!("RuntimeError|boom|python|tb line"));
    h.add_host_fn(702, |_| {
        Some((2, he_bytes("m", "KeyError", "python", None, 7002)))
    });
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &args_of(&[slot_host_fn(702)])),
    );
    assert_eq!(v, json!("KeyError|m|python|none"));
    h.add_host_fn(703, |_| {
        Some((2, he_bytes("u", "TypeError", "typescript", None, 7003)))
    });
    let v = h.returned(
        "he_union",
        h.run("he_union", &args_of(&[slot_host_fn(703)])),
    );
    assert_eq!(v, json!("host TypeError"));
    h.add_host_fn(704, |_| {
        Some((2, he_bytes("a", "OSError", "python", None, 7004)))
    });
    let v = h.returned("he_any", h.run("he_any", &args_of(&[slot_host_fn(704)])));
    assert_eq!(v, json!("host OSError"));
    let hc = h.type_id("HostCallable");
    let hc_h = h.alloc(hc, &he_bytes("t10", "ValueError", "python", None, 7005));
    h.add_host_fn(705, move |_| Some((1, slot_handle(hc_h))));
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &args_of(&[slot_host_fn(705)])),
    );
    assert_eq!(v, json!("ValueError|t10|python|none"));
    assert_eq!(h.release(hc_h), OK);
    h.collect_until_dropped(&[(7001, 1), (7002, 1), (7003, 1), (7004, 1), (7005, 1)]);
}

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
    let r = h.run("he_uncaught", &args_of(&[slot_host_fn(710)]));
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
        h.run("he_return", &args_of(&[slot_host_fn(711)])),
    );
    assert_eq!(
        v,
        json!({ "class": "HostCallable", "fields": fields("ret", 7011) })
    );
    h.add_host_fn(712, |_| {
        Some((
            2,
            he_bytes("unk", "RuntimeError", "python", Some("tb"), 7012),
        ))
    });
    let v = h.returned(
        "he_unknown",
        h.run("he_unknown", &args_of(&[slot_host_fn(712)])),
    );
    assert_eq!(
        v,
        json!({ "class": "HostCallable", "fields": fields("unk", 7012) })
    );
    h.collect_until_dropped(&[(7010, 1), (7011, 1), (7012, 1)]);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_errors_through_reply_sync() {
    let h = hv_host();
    let (rc, res, _) = h.sync_rc("he_fields", &args_of(&[slot_host_fn(720)]), 0);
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_errors_refused_by_the_throws_type() {
    let h = hv_host();
    h.add_host_fn(730, |_| {
        Some((2, he_bytes("n", "ValueError", "python", None, 7030)))
    });
    let v = h.violation(&h.run("he_never", &args_of(&[slot_host_fn(730)])));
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
    let v = h.violation(&h.run("he_other", &args_of(&[slot_host_fn(731)])));
    assert_eq!(v["class_name"], "IOError");
    assert_eq!(v["language"], "typescript");
    h.collect_until_dropped(&[(7030, 1), (7031, 1)]);
}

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
        ("huge count", W::new().u32(u32::MAX).str("x").bytes()),
        (
            "wrong field count",
            args_of(&[
                slot_str("x"),
                slot_str("E"),
                slot_str("python"),
                slot_null(),
            ]),
        ),
        (
            "int instead of host_value token",
            args_of(&[
                slot_str("x"),
                slot_str("E"),
                slot_str("py"),
                slot_null(),
                slot_int(7042),
            ]),
        ),
    ];
    for (i, (what, bytes)) in bad.into_iter().enumerate() {
        let id = 740 + i as u64;
        h.add_host_fn(id, move |_| Some((2, bytes.clone())));
        let v = h.violation(&h.run("he_fields", &args_of(&[slot_host_fn(id)])));
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains(&format!("host function {id}")),
            "{what}: {v}"
        );
    }
    let big = "m".repeat(1 << 20);
    let bytes = he_bytes(&big, "BigError", "python", Some(&big), 7050);
    h.add_host_fn(750, move |_| Some((2, bytes.clone())));
    let v = h.returned(
        "he_fields",
        h.run("he_fields", &args_of(&[slot_host_fn(750)])),
    );
    assert_eq!(
        v.as_str().unwrap().len(),
        2 * (1 << 20) + "BigError|".len() + "|python|".len()
    );
    h.add_host_fn(751, |_| Some((4, dyn_int(1))));
    let v = h.violation(&h.run("he_fields", &args_of(&[slot_host_fn(751)])));
    assert!(
        v["message"].as_str().unwrap().contains("unknown status 4"),
        "{v}"
    );
    h.collect_until_dropped(&[(7050, 1)]);
}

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
    let c = h.call("he_uncaught", &args_of(&[slot_host_fn(760)]));
    let reply = reply_of(&h, c);
    assert_eq!(h.cancel(c), OK);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, CANCELLED);
    let late = he_bytes("late", "E", "python", None, 7060);
    assert_eq!(h.host_reply(reply, 2, &late), UNKNOWN_REPLY);
    let c = h.call_t("he_uncaught", &args_of(&[slot_host_fn(760)]), 300);
    let reply = reply_of(&h, c);
    assert_eq!(h.wait(c, Duration::from_secs(30)).0, TIMED_OUT);
    let late = he_bytes("late", "E", "python", None, 7061);
    assert_eq!(h.host_reply(reply, 2, &late), UNKNOWN_REPLY);
    for _ in 0..5 {
        let _ = h.sync("collect", &no_args());
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(h.hv_drops(7060) + h.hv_drops(7061), 0);
}

#[test]
fn shared_compute_past_deadline_or_cancel_returns_its_value() {
    let h = hv_host();
    // Long enough to compute past the deadline or cancel (about a second),
    // which comes late enough that the call has surely started: one cancelled
    // before it starts ends Cancelled or TimedOut, as documented (under
    // BAML_MIGRATE_STRESS a call waits in the global queue first).
    let n = 1_000_000_000;
    let c = h.call_t("spin", &args_of(&[slot_int(n)]), 200);
    let v = h.returned("spin", h.wait(c, Duration::from_secs(120)));
    assert_eq!(v, json!(spin_value(n)));
    let c = h.call("spin", &args_of(&[slot_int(n)]));
    thread::sleep(Duration::from_millis(200));
    let rc = h.cancel(c);
    assert!(rc == OK || rc == UNKNOWN_CALL, "cancel returned {rc}");
    let v = h.returned("spin", h.wait(c, Duration::from_secs(120)));
    assert_eq!(v, json!(spin_value(n)));
}

fn carries_token(bytes: &[u8], token: u64) -> bool {
    let want = slot_host_value(token);
    bytes.windows(want.len()).any(|w| w == want.as_slice())
}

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
        let r = h.run("h_spawned", &args_of(&[slot_host_fn(id)]));
        assert_eq!(r.0, THREW, "{}", text(&r));
        let (t1, t2) = (base + 1, base + 2);
        let unawaited = if carries_token(&r.1, t1) { t2 } else { t1 };
        h.collect_until_dropped(&[(t1, 1), (t2, 1)]);
        let ok = h.wait_for(Duration::from_secs(30), |h| {
            let _ = h.sync("collect", &no_args());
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_replies_racing_a_cancel_report_their_tokens() {
    let h = hv_host();
    h.add_host_fn(820, |_| None);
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
            h.call_t("he_uncaught", &args_of(&[slot_host_fn(820)]), 1 + i % 3)
        } else {
            h.call("he_uncaught", &args_of(&[slot_host_fn(820)]))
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
        let r = h.wait(c, Duration::from_secs(30));
        if r.0 == THREW && r.1.first() == Some(&SLOT_REF_HANDLE) {
            let (rh, _, _) = read_ref_handle(&r.1);
            assert_eq!(h.release(rh), OK);
        }
    }
    for i in 0..3u64 {
        let token = 82_500 + i;
        let (rc, res, _) = h.sync_rc("he_uncaught", &args_of(&[slot_host_fn(821)]), 50);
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
            let args = args_of(&[slot_host_value(token), slot_int(30)]);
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
    let max = Host::load_with(&pack_shared("boundary_hv_max", HV_SRC), true, 2, 1);
    let busy = max.call("spin", &args_of(&[slot_int(400_000_000)]));
    let mut refused_full = 0;
    for i in 0..20u64 {
        let token = 83_500 + i;
        let r = max.run("hv_drop", &args_of(&[slot_host_value(token)]));
        if r.0 == REFUSED {
            assert!(text(&r).contains("too many calls"), "{}", text(&r));
            refused_full += 1;
        }
        sent.push(token);
    }
    assert!(refused_full > 0, "no call was refused for the cap");
    // In Format v7, flat slot sequences are self-delimiting so even an unknown
    // function id still reports tokens found in the unread arguments!
    let c = unsafe {
        let args = args_of(&[slot_host_value(83_999)]);
        (max.call_fn)(0, 9_999, args.as_ptr(), args.len(), 0)
    };
    assert_eq!(max.wait(c, Duration::from_secs(30)).0, REFUSED);
    let _ = max.wait(busy, Duration::from_secs(120));
    let (mine, mut theirs): (Vec<u64>, Vec<u64>) = sent.iter().partition(|&&t| t < 83_500);
    theirs.push(83_999);
    h.collect_until_dropped(&mine.iter().map(|&t| (t, 1)).collect::<Vec<_>>());
    max.collect_until_dropped(&theirs.iter().map(|&t| (t, 1)).collect::<Vec<_>>());
}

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
        let t = tok();
        let _ = h.sync("hv_echo", &args_of(&[slot_host_value(t)]));
        sent.push(t);
        let (a, b) = (tok(), tok());
        let lh = h.alloc_typed(
            r#"{"kind":"list","of":{"kind":"host_value"}}"#,
            &args_of(&[slot_host_value(a), slot_host_value(b)]),
        );
        let r = h.run("hv_list", &args_of(&[slot_handle(lh)]));
        if r.0 == RETURNED {
            let (rh, _, _) = read_ref_handle(&r.1);
            assert_eq!(h.release(rh), OK);
        }
        assert_eq!(h.release(lh), OK);
        sent.extend([a, b]);
        let t = tok();
        let ulh = h.alloc_typed(
            r#"{"kind":"list","of":{"kind":"unknown"}}"#,
            &args_of(&[slot_host_value(t)]),
        );
        let r = h.sync("hv_unknown", &args_of(&[slot_handle(ulh)]));
        if r.0 == RETURNED {
            let (rh, _, _) = read_ref_handle(&r.1);
            assert_eq!(h.release(rh), OK);
        }
        assert_eq!(h.release(ulh), OK);
        sent.push(t);
        let t = tok();
        let _ = h.sync("hv_throw", &args_of(&[slot_host_value(t)]));
        sent.push(t);
        let t = tok();
        let r = h.sync("hv_pair", &args_of(&[slot_int(2), slot_host_value(t)]));
        assert_eq!(r.0, REFUSED, "{}", text(&r));
        sent.push(t);
        let (a, b) = (tok(), tok());
        let r = h.sync(
            "hv_unknown",
            &args_of(&[slot_host_value(a), vec![99], slot_host_value(b)]),
        );
        assert_eq!(r.0, REFUSED);
        sent.push(a);
        let _ = b;
        if !waits {
            continue;
        }
        let [f1, f2, f3, f4, f5, f6, f7] = [(); 7].map(|()| {
            next_fn += 1;
            next_fn
        });
        fns_sent.extend([f1, f2, f3, f4, f5, f6, f7]);
        h.add_host_fn(f7, |_| None);
        let c = h.call("he_uncaught", &args_of(&[slot_host_fn(f7)]));
        h.cancel(c);
        let _ = h.wait(c, Duration::from_secs(30));
        let t = tok();
        h.add_host_fn(f1, move |_| {
            Some((2, he_bytes("c", "E", "python", None, t)))
        });
        let _ = h.run("he_fields", &args_of(&[slot_host_fn(f1)]));
        sent.push(t);
        let t = tok();
        h.add_host_fn(f2, move |_| {
            Some((2, he_bytes("n", "E", "python", None, t)))
        });
        let _ = h.run("he_never", &args_of(&[slot_host_fn(f2)]));
        sent.push(t);
        let t = tok();
        h.add_host_fn(f3, move |_| Some((0, slot_host_value(t))));
        let _ = h.run("he_fields", &args_of(&[slot_host_fn(f3)]));
        sent.push(t);
        let t = tok();
        h.add_host_fn(f4, move |_| Some((1, slot_host_value(t))));
        let _ = h.run("he_never", &args_of(&[slot_host_fn(f4)]));
        sent.push(t);
        let (a, b) = (tok(), tok());
        let pair = Arc::new(Mutex::new(vec![b, a]));
        h.add_host_fn(f5, move |_| {
            let t = pair.lock().unwrap().pop().unwrap_or(0);
            Some((2, he_bytes("s", "E", "python", None, t)))
        });
        let r = h.run("h_spawned", &args_of(&[slot_host_fn(f5)]));
        if r.0 == THREW {
            let _ = h.dyn_dec(&mut Rd::new(&r.1));
        }
        sent.extend([a, b]);
        let t = tok();
        let c = h.call_t(
            "hv_nap",
            &args_of(&[slot_host_value(t), slot_int(20)]),
            round % 3,
        );
        let _ = h.wait(c, Duration::from_secs(30));
        sent.push(t);
        let t = tok();
        let c = h.call("hv_nap", &args_of(&[slot_host_value(t), slot_int(20)]));
        h.cancel(c);
        let _ = h.wait(c, Duration::from_secs(30));
        sent.push(t);
        h.add_host_fn(f6, |_| None);
        let c = h.call("he_uncaught", &args_of(&[slot_host_fn(f6)]));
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
        let r = h.wait(c, Duration::from_secs(30));
        if r.0 == THREW && r.1.first() == Some(&SLOT_REF_HANDLE) {
            let (rh, _, _) = read_ref_handle(&r.1);
            assert_eq!(h.release(rh), OK);
        }
    }
    let want: Vec<(u64, usize)> = sent.iter().map(|&t| (t, 1)).collect();
    h.collect_until_dropped(&want);
    let ok = h.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &no_args());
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_member_form_in_replies_and_function_value_arguments() {
    let h = hv_host();
    h.add_host_fn(1101, |_| Some((0, slot_int(7))));
    let v = h.returned(
        "ap_u",
        h.run("ap_u", &args_of(&[slot_host_fn(1101), slot_int(1)])),
    );
    assert_eq!(v, json!(7));

    let empty_int = h.alloc_typed(r#"{"kind":"list","of":{"kind":"int"}}"#, &no_args());
    let empty_str = h.alloc_typed(r#"{"kind":"list","of":{"kind":"string"}}"#, &no_args());
    for (id, lh) in [(1102u64, empty_int), (1103u64, empty_str)] {
        h.add_host_fn(id, move |_| Some((0, slot_handle(lh))));
        let v = h.returned("ap_lists", h.run("ap_lists", &args_of(&[slot_host_fn(id)])));
        assert_eq!(v, json!([]), "host fn {id}");
        assert_eq!(h.release(lh), OK);
    }

    let bad_list = h.alloc_typed(r#"{"kind":"list","of":{"kind":"bool"}}"#, &no_args());
    h.add_host_fn(1104, move |_| Some((0, slot_handle(bad_list))));
    let v = h.violation(&h.run("ap_lists", &args_of(&[slot_host_fn(1104)])));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("host function 1104"),
        "{v}"
    );
    assert_eq!(h.release(bad_list), OK);

    let nested_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}"#,
        &args_of(&[slot_int(5), slot_str("a")]),
    );
    h.add_host_fn(1105, move |_| Some((0, slot_handle(nested_h))));
    let v = h.returned(
        "ap_nested",
        h.run("ap_nested", &args_of(&[slot_host_fn(1105)])),
    );
    assert_eq!(v, json!([5, "a"]));
    assert_eq!(h.release(nested_h), OK);

    let mut mp = 1u32.to_le_bytes().to_vec();
    mp.extend(slot_str("k"));
    mp.extend(slot_int(9));
    let map_h = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}"#,
        &mp,
    );
    h.add_host_fn(1106, move |_| Some((0, slot_handle(map_h))));
    let v = h.returned("ap_map", h.run("ap_map", &args_of(&[slot_host_fn(1106)])));
    assert_eq!(v, json!({ "map": [["k", 9]] }));
    assert_eq!(h.release(map_h), OK);

    let pick_h = h.alloc(h.type_id("Pick"), &args_of(&[slot_str("f"), slot_int(3)]));
    h.add_host_fn(1107, move |_| Some((0, slot_handle(pick_h))));
    let v = h.returned(
        "ap_class",
        h.run("ap_class", &args_of(&[slot_host_fn(1107)])),
    );
    assert_eq!(
        v,
        json!({ "class": "Pick", "fields": { "u": "f", "n": 3 } })
    );
    assert_eq!(h.release(pick_h), OK);

    h.add_host_fn(1108, |_| Some((1, slot_int(4))));
    let v = h.returned(
        "ap_throw",
        h.run("ap_throw", &args_of(&[slot_host_fn(1108)])),
    );
    assert_eq!(v, json!("i 4"));

    let f = handle_of(&h.returned("make_u", h.sync("make_u", &no_args())));
    let v = h.call_value_sync(f, &args_of(&[slot_int(7)]));
    assert_eq!(v.0, RETURNED, "{}", text(&v));
    assert_eq!(h.dyn_dec(&mut Rd::new(&v.1)), json!("i 7"));
    let v = h.call_value_sync(f, &args_of(&[slot_str("z")]));
    assert_eq!(v.0, RETURNED, "{}", text(&v));
    assert_eq!(h.dyn_dec(&mut Rd::new(&v.1)), json!("s z"));
    let v = h.call_value_sync(f, &args_of(&[slot_bool(true)]));
    assert_eq!(v.0, REFUSED, "{}", text(&v));
    assert_eq!(h.release(f), OK);

    // Bogus tag 16 in replies is refused.
    h.add_host_fn(1109, |_| Some((0, vec![16, 0, 0, 0, 0, 7])));
    let v = h.violation(&h.run("ap_u", &args_of(&[slot_host_fn(1109), slot_int(1)])));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("host function 1109"),
        "{v}"
    );
    h.add_host_fn(1110, |_| Some((0, vec![16, 0, 0, 0, 0])));
    let v = h.violation(&h.run("ap_unknown", &args_of(&[slot_host_fn(1110)])));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("host function 1110"),
        "{v}"
    );
    let v = h.violation(&h.run("ap_int", &args_of(&[slot_host_fn(1110)])));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("host function 1110"),
        "{v}"
    );
    h.add_host_fn(1111, |_| Some((0, slot_bool(true))));
    let v = h.violation(&h.run("ap_u", &args_of(&[slot_host_fn(1111), slot_int(1)])));
    assert!(
        v["message"]
            .as_str()
            .unwrap()
            .contains("host function 1111"),
        "{v}"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
#[allow(
    clippy::many_single_char_names,
    reason = "short names for the many replies"
)]
fn shared_host_function_panics() {
    let h = hv_host();
    h.add_host_fn(1201, |_| Some((3, slot_str("boom"))));
    let r = h.run("he_any", &args_of(&[slot_host_fn(1201)]));
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    assert_eq!(h.dyn_dec(&mut Rd::new(&r.1)), json!("boom"));
    let v = h.returned("pn_all", h.run("pn_all", &args_of(&[slot_host_fn(1201)])));
    assert_eq!(v, json!("caught"));

    h.add_host_fn(1202, |_| {
        Some((
            3,
            panic_record("baml.panics.DivisionByZero", &[("dividend", slot_int(5))]),
        ))
    });
    let r = h.run("he_never", &args_of(&[slot_host_fn(1202)]));
    assert_eq!(r.0, PANICKED, "{}", text(&r));
    let v = h.dyn_dec(&mut Rd::new(&r.1));
    assert_eq!(
        v,
        json!({ "class": "baml.panics.DivisionByZero", "fields": { "dividend": 5 } })
    );

    h.add_host_fn(1203, |_| {
        Some((
            3,
            panic_record(
                "baml.panics.HostContractViolation",
                &[
                    ("message", slot_str("cannot encode the result")),
                    ("class_name", slot_str("TypeError")),
                    ("language", slot_str("python")),
                ],
            ),
        ))
    });
    let v = h.violation(&h.run("he_fields", &args_of(&[slot_host_fn(1203)])));
    assert_eq!(
        v,
        json!({ "message": "cannot encode the result", "class_name": "TypeError", "language": "python" })
    );

    let (rc, res, _) = h.sync_rc("he_any", &args_of(&[slot_host_fn(1204)]), 0);
    assert_eq!(rc, HOST_CALL);
    let (rc, res, out) = h.reply_sync_rc(res.reply, 3, &slot_str("sync"));
    assert_eq!((rc, res.status), (OK, PANICKED));
    assert_eq!(h.dyn_dec(&mut Rd::new(&out)), json!("sync"));

    let boom_h = h.alloc(h.type_id("Boom"), &args_of(&[slot_int(1)]));
    let bad: Vec<Vec<u8>> = vec![dyn_int(3), slot_handle(boom_h), vec![0xff], Vec::new()];
    for (i, bytes) in bad.into_iter().enumerate() {
        let id = 1210 + i as u64;
        h.add_host_fn(id, move |_| Some((3, bytes.clone())));
        let v = h.violation(&h.run("he_any", &args_of(&[slot_host_fn(id)])));
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains(&format!("host function {id}")),
            "{v}"
        );
    }
    assert_eq!(h.release(boom_h), OK);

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
        let class_id = create["method_of"].as_u64().unwrap();
        let class = h.type_def(class_id);
        assert_eq!(class["qualified_name"], format!("{ns}.Greeter"));
        let g = h.returned(
            &format!("{ns}.Greeter.create"),
            h.sync(
                &format!("{ns}.Greeter.create"),
                &args_of(&[slot_str("Ada")]),
            ),
        );
        assert_eq!(
            g,
            json!({ "class": "Greeter", "fields": { "name": "Ada" } })
        );
        let gh = h.alloc(class_id as u32, &args_of(&[slot_str("Ada")]));
        let v = h.returned(
            &format!("{ns}.Greeter.who"),
            h.sync(&format!("{ns}.Greeter.who"), &args_of(&[slot_handle(gh)])),
        );
        assert_eq!(v, json!(format!("{ns} Ada")));
        assert_eq!(h.release(gh), OK);
    }
}

#[test]
fn shared_union_results_name_the_run_time_member() {
    let h = hv_host();
    // Format v7 preserves runtime element/value types on live list & map handles.
    let ints_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"int"}}"#,
        &args_of(&[slot_int(1), slot_int(2)]),
    );
    let opt_ints_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"optional","of":{"kind":"int"}}}"#,
        &args_of(&[slot_int(1), slot_int(2)]),
    );
    assert_eq!(
        h.returned(
            "rt_lists",
            h.sync("rt_lists", &args_of(&[slot_handle(ints_h)]))
        ),
        json!([1, 2])
    );
    assert_eq!(
        h.returned(
            "rt_lists",
            h.sync("rt_lists", &args_of(&[slot_handle(opt_ints_h)]))
        ),
        json!([1, 2])
    );
    assert_eq!(h.release(ints_h), OK);
    assert_eq!(h.release(opt_ints_h), OK);

    let mut mp = 1u32.to_le_bytes().to_vec();
    mp.extend(slot_str("k"));
    mp.extend(slot_int(3));
    let map_int = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &mp,
    );
    let map_opt = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"optional","of":{"kind":"int"}}}"#,
        &mp,
    );
    assert_eq!(
        h.returned(
            "rt_maps",
            h.sync("rt_maps", &args_of(&[slot_handle(map_int)]))
        ),
        json!({ "map": [["k", 3]] })
    );
    assert_eq!(
        h.returned(
            "rt_maps",
            h.sync("rt_maps", &args_of(&[slot_handle(map_opt)]))
        ),
        json!({ "map": [["k", 3]] })
    );
    assert_eq!(h.release(map_int), OK);
    assert_eq!(h.release(map_opt), OK);

    let v = h.returned("rt_built", h.sync("rt_built", &no_args()));
    assert_eq!(v, json!([1, 2]));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_host_function_ids_are_counted_like_tokens() {
    let h = hv_host();
    let mut sent = Vec::new();
    for i in 0..60u64 {
        let id = 300_000 + i;
        h.add_host_fn(id, |_| None);
        let args = args_of(&[slot_host_fn(id)]);
        let c = if i % 2 == 0 {
            h.call_t("he_uncaught", &args, 1 + i % 3)
        } else {
            let c = h.call("he_uncaught", &args);
            h.cancel(c);
            c
        };
        let _ = h.wait(c, Duration::from_secs(30));
        sent.push(id);
    }
    h.add_host_fn(300_100, |_| Some((0, slot_host_fn(300_101))));
    let v = h.violation(&h.run("ap_unknown", &args_of(&[slot_host_fn(300_100)])));
    assert!(
        v["message"].as_str().unwrap().contains("host function"),
        "{v}"
    );
    sent.extend([300_100, 300_101]);
    let f = handle_of(&h.returned("make_u", h.sync("make_u", &no_args())));
    let r = h.call_value_sync(f, &args_of(&[slot_host_fn(300_102)]));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    assert_eq!(h.release(f), OK);
    sent.push(300_102);
    let ok = h.wait_for(Duration::from_secs(60), |h| {
        let _ = h.sync("collect", &no_args());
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
        let _ = h.sync("collect", &no_args());
    }
    for &f in &sent {
        assert_eq!(h.fn_drops(f), 1, "HOST_FN_DROPPED events for {f}");
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_panic_replies_pass_on_what_the_library_reports() {
    let h = hv_host();
    let mut cases: Vec<(String, (u32, Vec<u8>))> = vec![
        (
            "DivisionByZero".into(),
            h.sync("pn_div", &args_of(&[slot_int(1), slot_int(0)])),
        ),
        ("UserPanic".into(), h.sync("pn_user", &no_args())),
        (
            "a string".into(),
            h.sync("pn_shift", &args_of(&[slot_int(-1)])),
        ),
    ];
    if !stack_overflow_crashes_the_runtime_here() {
        cases.push((
            "StackOverflow".into(),
            h.sync("pn_deep", &args_of(&[slot_int(0)])),
        ));
    }
    h.add_host_fn(1300, |_| Some((0, slot_str("not an int"))));
    cases.push((
        "HostContractViolation".into(),
        h.run("ap_int", &args_of(&[slot_host_fn(1300)])),
    ));
    for (i, (what, inner)) in cases.into_iter().enumerate() {
        assert_eq!(inner.0, PANICKED, "{what}: {}", text(&inner));
        let mut inner_rd = Rd::new(&inner.1);
        let shown = h.dyn_dec(&mut inner_rd);
        let value_bytes = inner.1[..inner_rd.p].to_vec();
        let id = 1310 + i as u64;
        let bytes = value_bytes.clone();
        h.add_host_fn(id, move |_| Some((3, bytes.clone())));
        let outer = h.run("he_any", &args_of(&[slot_host_fn(id)]));
        assert_eq!(outer.0, PANICKED, "{what} ({shown}): {}", text(&outer));
        assert!(
            outer.1.starts_with(&value_bytes),
            "{what}: {shown} came back as {}",
            h.dyn_dec(&mut Rd::new(&outer.1))
        );
        let (rc, res, _) = h.sync_rc("he_any", &args_of(&[slot_host_fn(id + 100)]), 0);
        assert_eq!(rc, HOST_CALL);
        let (rc, res, out) = h.reply_sync_rc(res.reply, 3, &value_bytes);
        assert_eq!((rc, res.status), (OK, PANICKED), "{what}");
        if out.len() >= value_bytes.len() && res.len <= 256 {
            assert!(out.starts_with(&value_bytes), "{what} through reply_sync");
        }
    }
    // Invalid panic replies (non-panic tags, trailing bytes, non-panic handles)
    // raise HostContractViolation.
    let boom_h = h.alloc(h.type_id("Boom"), &args_of(&[slot_int(1)]));
    let bad = vec![
        slot_int(5),
        slot_bool(true),
        slot_handle(boom_h),
        [slot_str("m"), vec![0u8]].concat(),
        vec![SLOT_PANIC_RECORD, 255, 255, 255, 255],
    ];
    for (i, bytes) in bad.into_iter().enumerate() {
        let id = 1350 + i as u64;
        h.add_host_fn(id, move |_| Some((3, bytes.clone())));
        let v = h.violation(&h.run("he_any", &args_of(&[slot_host_fn(id)])));
        assert!(
            v["message"]
                .as_str()
                .unwrap()
                .contains(&format!("host function {id}")),
            "{v}"
        );
    }
    assert_eq!(h.release(boom_h), OK);
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_member_form_from_the_library() {
    let h = hv_host();
    let call_handle = |make: &str, arg_h: u64| -> Json {
        let f = handle_of(&h.returned(make, h.sync(make, &no_args())));
        let r = h.call_value_sync(f, &args_of(&[slot_handle(arg_h)]));
        assert_eq!(r.0, RETURNED, "{make}: {}", text(&r));
        assert_eq!(h.release(f), OK);
        h.dyn_dec(&mut Rd::new(&r.1))
    };

    for (ty, slots, want) in [
        (
            r#"{"kind":"list","of":{"kind":"string"}}"#,
            vec![],
            json!([]),
        ),
        (r#"{"kind":"list","of":{"kind":"int"}}"#, vec![], json!([])),
        (
            r#"{"kind":"list","of":{"kind":"string"}}"#,
            vec![slot_str("a")],
            json!(["a"]),
        ),
        (
            r#"{"kind":"list","of":{"kind":"int"}}"#,
            vec![slot_int(4), slot_int(5)],
            json!([4, 5]),
        ),
    ] {
        let lh = h.alloc_typed(ty, &args_of(&slots));
        assert_eq!(call_handle("make_list_echo", lh), want);
        assert_eq!(h.release(lh), OK);
    }

    let empty_mi = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &no_args(),
    );
    let empty_ms = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"string"}}"#,
        &no_args(),
    );
    let mut mp1 = 1u32.to_le_bytes().to_vec();
    mp1.extend(slot_str("k"));
    mp1.extend(slot_int(1));
    let mi = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"int"}}"#,
        &mp1,
    );
    let mut mp2 = 1u32.to_le_bytes().to_vec();
    mp2.extend(slot_str("k"));
    mp2.extend(slot_str("v"));
    let ms = h.alloc_typed(
        r#"{"kind":"map","key":{"kind":"string"},"value":{"kind":"string"}}"#,
        &mp2,
    );
    assert_eq!(call_handle("make_map_echo", empty_mi), json!({ "map": [] }));
    assert_eq!(call_handle("make_map_echo", empty_ms), json!({ "map": [] }));
    assert_eq!(
        call_handle("make_map_echo", mi),
        json!({ "map": [["k", 1]] })
    );
    assert_eq!(
        call_handle("make_map_echo", ms),
        json!({ "map": [["k", "v"]] })
    );
    for mh in [empty_mi, empty_ms, mi, ms] {
        assert_eq!(h.release(mh), OK);
    }

    let nested_h = h.alloc_typed(
        r#"{"kind":"list","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}"#,
        &args_of(&[slot_int(5), slot_str("a")]),
    );
    assert_eq!(call_handle("make_nested_echo", nested_h), json!([5, "a"]));
    assert_eq!(h.release(nested_h), OK);

    let pick_h = h.alloc(h.type_id("Pick"), &args_of(&[slot_int(3), slot_int(9)]));
    assert_eq!(
        call_handle("make_pick_echo", pick_h),
        json!({ "class": "Pick", "fields": { "u": 3, "n": 9 } })
    );
    assert_eq!(h.release(pick_h), OK);

    let empty_unk = h.alloc_typed(r#"{"kind":"list","of":{"kind":"unknown"}}"#, &no_args());
    assert_eq!(call_handle("make_unknown_echo", empty_unk), json!([]));
    assert_eq!(h.release(empty_unk), OK);

    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = Arc::clone(&seen);
    let hh = Arc::clone(&h);
    h.add_host_fn(1400, move |args| {
        let mut r = Rd::new(args);
        assert_eq!(r.u32(), 1);
        let (lh, kind, _) = read_ref_handle(&args[4..]);
        assert_eq!(kind, KIND_LIST);
        let len = hh.list_len(lh);
        assert_eq!(hh.release(lh), OK);
        s2.lock().unwrap().push(len);
        Some((0, dyn_int(0)))
    });
    for pick in [true, false] {
        let v = h.returned(
            "hf_union",
            h.run("hf_union", &args_of(&[slot_host_fn(1400), slot_bool(pick)])),
        );
        assert_eq!(v, json!(0));
    }
    assert_eq!(*seen.lock().unwrap(), vec![0, 0]);

    for (pick, want) in [(true, json!([])), (false, json!(["a"]))] {
        let r = h.sync("throw_lists", &args_of(&[slot_bool(pick)]));
        assert_eq!(r.0, THREW, "{}", text(&r));
        let mut tr = Rd::new(&r.1);
        let thrown = h.dyn_dec(&mut tr);
        assert_eq!(thrown, want);
        let frames = tr.u32();
        assert!(frames >= 1, "expected stack trace frames, got {frames}");
        for _ in 0..frames {
            let _ = tr.str();
        }
        assert!(tr.done(), "unexpected trailing bytes");
    }
}

fn uv_args(token: u64) -> Vec<u8> {
    args_of(&[slot_int(7), slot_host_value(token)])
}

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
        let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &no_args())));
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
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &no_args())));
    let args = uv_args(9_300);
    // SAFETY: valid argument buffer.
    let c = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), 0) };
    assert_ne!(c, 0);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(h.release(f), OK);
    let r = h.wait(c, Duration::from_secs(60));
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &no_args())));
    let h2 = Arc::clone(&h);
    let releaser = thread::spawn(move || {
        thread::sleep(Duration::from_millis(100));
        assert_eq!(h2.release(f), OK);
    });
    let r = h.call_value_sync(f, &uv_args(9_302));
    releaser.join().unwrap();
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &no_args())));
    assert_eq!(h.release(f), OK);
    let plain = uv_args(9_301);
    // SAFETY: valid argument buffer.
    let c = unsafe { (h.call_fn)(1, f, plain.as_ptr(), plain.len(), 0) };
    let r = h.wait(c, Duration::from_secs(60));
    assert_eq!(r.0, REFUSED, "{}", text(&r));
    h.collect_until_dropped(&[(9_300, 1), (9_301, 1), (9_302, 1)]);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_panic_reply_exit_ends_the_call_exited() {
    let h = hv_host();
    h.add_host_fn(1500, |_| {
        Some((
            3,
            panic_record("baml.panics.Exit", &[("code", slot_int(3))]),
        ))
    });
    let r = h.run("he_any", &args_of(&[slot_host_fn(1500)]));
    assert_eq!(r.0, EXITED, "{}", text(&r));
    assert_eq!(r.1, 3i64.to_le_bytes().to_vec());
}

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
    let r = h.sync("opts_unknown", &no_args());
    assert_eq!(r.0, RETURNED, "{}", text(&r));
    let (handle, kind, rtid) = read_ref_handle(&r.1);
    assert_eq!(kind, KIND_INSTANCE);
    assert_ne!(
        rtid,
        u32::MAX,
        "unlisted class still gets a session-interned realized_type_id"
    );
    assert_eq!(
        h.handle_type_id(handle),
        u32::MAX,
        "unlisted class has sentinel nominal type id"
    );
    let repr = h.repr(handle);
    assert!(repr.contains("fields") && repr.contains("pad"), "{repr}");
    assert_eq!(h.release(handle), OK);
}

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
    let hh = Arc::clone(&h);
    h.add_host_fn(1600, move |args| {
        let mut rd = Rd::new(args);
        assert_eq!(rd.u32(), 1);
        let arg = hh.dyn_dec(&mut rd);
        assert!(rd.done());
        s2.lock().unwrap().push(arg);
        Some((0, dyn_int(1)))
    });
    let v = h.returned(
        "cb_writer_opts",
        h.run("cb_writer_opts", &args_of(&[slot_host_fn(1600)])),
    );
    assert_eq!(v, json!(1));
    let arg = seen.lock().unwrap()[0].clone();
    assert_eq!(arg["class"], "WriterOptions", "{arg}");
    assert_eq!(arg["fields"]["quote_style"], "all", "{arg}");
}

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

    fn tickets(&self, n: i64) -> Vec<u64> {
        let r = self.sync("make_tickets", &args_of(&[slot_int(n)]));
        assert_eq!(r.0, RETURNED, "{}", text(&r));
        let (lh, kind, _) = read_ref_handle(&r.1);
        assert_eq!(kind, KIND_LIST);
        let len = self.list_len(lh);
        let mut out = Vec::with_capacity(len as usize);
        for i in 0..len {
            let elem = self.list_get(lh, i);
            let (th, tk, _) = read_ref_handle(&elem);
            assert_eq!(tk, KIND_OBJECT);
            out.push(th);
        }
        assert_eq!(self.release(lh), OK);
        out
    }

    #[allow(clippy::unused_self)]
    fn ticket_reply(&self, handle: u64) -> Vec<u8> {
        slot_handle(handle)
    }
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_handle_released_after_host_reply() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let t = h.tickets(1)[0];
    h.add_host_fn(1700, |_| None);
    let c = h.call("tk_apply", &args_of(&[slot_host_fn(1700)]));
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
    let busy = h.call("spin", &args_of(&[slot_int(1_000_000_000)]));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(h.host_reply(reply, 0, &h.ticket_reply(t)), OK);
    assert_eq!(h.release(t), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    let v = h.returned("tk_apply", h.wait(c, Duration::from_secs(60)));
    assert_eq!(v, json!(0));
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_handle_released_during_reply_sync() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let t = h.tickets(1)[0];
    let (rc, res, _) = h.sync_rc("tk_apply", &args_of(&[slot_host_fn(1701)]), 0);
    assert_eq!(rc, HOST_CALL);
    let busy = h.call("spin", &args_of(&[slot_int(1_000_000_000)]));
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

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_argument_handle_released_after_call() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let ts = h.tickets(3);
    let busy = h.call("spin", &args_of(&[slot_int(1_000_000_000)]));
    thread::sleep(Duration::from_millis(50));
    let c = h.call("ticket_n", &args_of(&[slot_handle(ts[2])]));
    assert_eq!(h.release(ts[2]), OK);
    let c2 = h.call("ticket_n", &args_of(&[slot_handle(ts[1])]));
    assert_eq!(h.release(ts[1]), OK);
    assert_eq!(h.cancel(c2), OK);
    assert_eq!(h.release(ts[0]), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    let v = h.returned("ticket_n", h.wait(c, Duration::from_secs(60)));
    assert_eq!(v, json!(2));
    assert_eq!(h.wait(c2, Duration::from_secs(60)).0, CANCELLED);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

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
    let (q, s1) = (Arc::clone(&queue), Arc::clone(&sent));
    h.add_host_fn(1702, move |_| {
        let t = q.lock().unwrap().pop_front().expect("a ticket per call");
        s1.lock().unwrap().push_back(t);
        Some((0, slot_handle(t)))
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
    let r = h.run("tk_loop", &args_of(&[slot_host_fn(1702), slot_int(n)]));
    let v = h.returned("tk_loop", r);
    assert_eq!(v, json!(n * (n - 1) / 2));
    assert!(
        h.wait_for(Duration::from_secs(30), |h| h.live_handles() == start),
        "handles {} after, {start} before",
        h.live_handles()
    );
    let t = h.tickets(1)[0];
    let bytes = [h.ticket_reply(t), vec![0xff]].concat();
    h.add_host_fn(1703, move |_| Some((0, bytes.clone())));
    let h3 = Arc::clone(&h);
    h.post_reply
        .lock()
        .unwrap()
        .insert(1703, Arc::new(move |_| assert_eq!(h3.release(t), OK)));
    let r = h.run("tk_apply", &args_of(&[slot_host_fn(1703)]));
    let _ = h.violation(&r);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_function_value_target_released_after_call() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    for (i, cancel) in [false, true].into_iter().enumerate() {
        let token = 9_400 + i as u64;
        let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &no_args())));
        let busy = h.call("spin", &args_of(&[slot_int(1_000_000_000)]));
        thread::sleep(Duration::from_millis(50));
        let args = uv_args(token);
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

    fn busy(&self) -> u64 {
        let busy = self.call("spin", &args_of(&[slot_int(1_000_000_000)]));
        thread::sleep(Duration::from_millis(50));
        busy
    }
}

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
            text(r).contains("is unknown or was released")
                || text(r).contains("unknown or released handle"),
            "{what}: {}",
            text(r)
        );
    };
    let violation = |r: &(u32, Vec<u8>), what: &str| {
        let v = h.violation(r);
        assert!(
            v.to_string().contains("is unknown or was released")
                || v.to_string().contains("unknown or released handle"),
            "{what}: {v}"
        );
    };
    h.add_host_fn(1710, |_| None);
    let hc = h.call("tk_apply", &args_of(&[slot_host_fn(1710)]));
    let reply = h.reply_of(hc);
    let (rc, res, _) = h.sync_rc("tk_apply", &args_of(&[slot_host_fn(1711)]), 0);
    assert_eq!(rc, HOST_CALL);
    let ts = h.tickets(4);
    for &other in &ts[..3] {
        assert_eq!(h.release(other), OK);
    }
    let t = ts[3];
    let f = handle_of(&h.returned("make_uv", h.sync("make_uv", &no_args())));
    let c1 = h.call("ticket_n", &args_of(&[slot_handle(t)]));
    let args = uv_args(9_500);
    // SAFETY: valid argument buffer.
    let c2 = unsafe { (h.call_fn)(1, f, args.as_ptr(), args.len(), 0) };
    assert_eq!(h.release(t), OK);
    assert_eq!(h.release(f), OK);
    let c3 = h.call("ticket_n", &args_of(&[slot_handle(t)]));
    refused(
        &h.sync("ticket_n", &args_of(&[slot_handle(t)])),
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

#[test]
fn shared_one_handle_in_several_accepted_buffers() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let ts = h.tickets(12);
    for &other in &ts[..11] {
        assert_eq!(h.release(other), OK);
    }
    let t = ts[11];
    let list_ty = h.func("ticket_sum")["params"][0]["type"].to_string();
    let list_h = h.alloc_typed(&list_ty, &args_of(&[slot_handle(t), slot_handle(t)]));
    let busy = h.busy();
    let c1 = h.call("ticket_n", &args_of(&[slot_handle(t)]));
    let c2 = h.call("ticket_n", &args_of(&[slot_handle(t)]));
    let c3 = h.call("ticket_sum", &args_of(&[slot_handle(list_h)]));
    assert_eq!(h.release(list_h), OK);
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
            h.sync("ticket_n", &args_of(&[slot_handle(handle)])),
        );
        assert_eq!(v, json!(n), "{name}");
        assert_eq!(h.release(handle), OK);
    };
    let ts = h.tickets(3);
    let busy = h.busy();
    let c = h.call("hv_unknown", &args_of(&[slot_handle(ts[1])]));
    assert_eq!(h.release(ts[1]), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    check("hv_unknown", h.wait(c, Duration::from_secs(60)), 1);
    h.add_host_fn(1712, |_| None);
    let c = h.call("ap_unknown", &args_of(&[slot_host_fn(1712)]));
    let reply = h.reply_of(c);
    let busy = h.busy();
    assert_eq!(h.host_reply(reply, 0, &slot_handle(ts[2])), OK);
    assert_eq!(h.release(ts[2]), OK);
    let _ = h.wait(busy, Duration::from_secs(120));
    check("ap_unknown", h.wait(c, Duration::from_secs(60)), 2);
    assert_eq!(h.release(ts[0]), OK);
    assert!(h.wait_for(Duration::from_secs(10), |h| h.live_handles() == start));
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn shared_reply_abandoned_by_a_cancel_gives_its_pins_back() {
    let (h, _one) = pins_host();
    let start = h.live_handles();
    let t = h.tickets(1)[0];
    h.add_host_fn(1713, |_| None);
    let c = h.call("tk_apply", &args_of(&[slot_host_fn(1713)]));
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
