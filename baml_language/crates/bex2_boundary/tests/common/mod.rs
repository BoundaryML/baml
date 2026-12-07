//! Shared helpers of the `bex2_boundary` end-to-end tests: pack a fixture
//! with `baml pack --native --shared`, load it, call through the C
//! functions, build and read bytes. **Frozen for phase 1** (tracks add
//! their own test files and fixtures; ask before changing this one).
#![allow(
    dead_code,
    unreachable_pub,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::undocumented_unsafe_blocks,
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
pub struct LibResult {
    pub call: u64,
    pub status: u32,
    pub kind: u32,
    pub len: u64,
    pub reply: u64,
    pub host_fn: u64,
}

#[repr(C)]
#[derive(Default, Debug, Clone, Copy)]
pub struct LibEvent {
    pub call: u64,
    pub kind: u32,
    pub status: u32,
    pub len: u64,
    pub reply: u64,
    pub host_fn: u64,
}

pub const RETURNED: u32 = 0;
pub const THREW: u32 = 1;
pub const PANICKED: u32 = 2;
pub const CANCELLED: u32 = 4;
pub const OK: i32 = 0;
pub const EMPTY: i32 = 2;
pub const ALREADY: i32 = 3;
pub const HOST_CALL: i32 = 6;
pub const EVENT_FINISHED: u32 = 1;
pub const EVENT_HOST_CALL: u32 = 2;

pub fn workspace_target() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug")
}

pub fn env_path(var: &str, default: PathBuf) -> PathBuf {
    std::env::var_os(var).map_or(default, PathBuf::from)
}

/// Packs the fixture once per process and loads it (never unloaded:
/// dlclose after shutdown is not supported).
pub fn lib() -> &'static Library {
    lib_for(FIXTURE.get().copied().unwrap_or("skeleton.baml"))
}

static FIXTURE: OnceLock<&'static str> = OnceLock::new();

/// Chooses the fixture this test binary packs (before the first `Session`).
pub fn use_fixture(name: &'static str) {
    let _ = FIXTURE.set(name);
}

/// Packs `tests/fixtures/<fixture>` once per process (one fixture per test
/// binary: the library is a process-wide singleton) and loads it.
pub fn lib_for(fixture_name: &str) -> &'static Library {
    static LIB: OnceLock<Library> = OnceLock::new();
    LIB.get_or_init(|| {
        let target = workspace_target();
        let cli = env_path("BAML_CLI", target.join("baml-cli"));
        let boundary = env_path("BAML_BOUNDARY_LIB", target.join("libbex2_boundary.a"));
        let std_dir = env_path("BAML_NATIVE_STD_LIB_DIR", target);
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(fixture_name);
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
pub fn serial() -> std::sync::MutexGuard<'static, ()> {
    static M: Mutex<()> = Mutex::new(());
    M.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct Api {
    pub init: Symbol<'static, unsafe extern "C" fn(*const u8, *mut u8, usize, *mut usize) -> i32>,
    pub shutdown: Symbol<'static, unsafe extern "C" fn()>,
    pub describe: Symbol<'static, unsafe extern "C" fn(*mut u8, usize) -> usize>,
    pub digest: Symbol<'static, unsafe extern "C" fn(*mut u8, usize) -> usize>,
    pub call: Symbol<'static, unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64>,
    pub call_sync: Symbol<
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
    pub reply_sync: Symbol<
        'static,
        unsafe extern "C" fn(u64, u32, *const u8, usize, *mut u8, usize, *mut LibResult) -> i32,
    >,
    pub host_reply: Symbol<'static, unsafe extern "C" fn(u64, u32, *const u8, usize) -> i32>,
    pub cancel: Symbol<'static, unsafe extern "C" fn(u64) -> i32>,
    pub wake_fd: Symbol<'static, unsafe extern "C" fn() -> i32>,
    pub next_event: Symbol<'static, unsafe extern "C" fn(*mut LibEvent, *mut u8, usize) -> i32>,
}

pub fn api() -> Api {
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
pub struct Session {
    pub api: Api,
    pub ids: std::collections::HashMap<String, u64>,
    pub describe: serde_json::Value,
    /// Events a helper stepped over while waiting for another (drop notices
    /// `call_async` skipped), in arrival order: `next_event` returns them first.
    pending: Mutex<std::collections::VecDeque<(LibEvent, Vec<u8>)>>,
}

impl Session {
    pub fn start() -> Self {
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
        Self {
            api,
            ids,
            describe,
            pending: Mutex::new(std::collections::VecDeque::new()),
        }
    }

    pub fn id(&self, name: &str) -> u64 {
        self.ids[name]
    }

    /// `call_sync`; returns `(rc, result, bytes)`.
    pub fn sync(&self, name: &str, args: &[u8]) -> (i32, LibResult, Vec<u8>) {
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

    pub fn start_call(&self, name: &str, args: &[u8]) -> u64 {
        let id = unsafe { (self.api.call)(0, self.id(name), args.as_ptr(), args.len(), 0) };
        assert_ne!(id, 0);
        id
    }

    /// Waits on the wake fd for the next event (at most `timeout`).
    pub fn next_event(&self, timeout: Duration) -> Option<(LibEvent, Vec<u8>)> {
        if let Some(ev) = self.pending.lock().unwrap().pop_front() {
            return Some(ev);
        }
        self.next_library_event(timeout)
    }

    /// The next event from the library itself (not the pending buffer).
    fn next_library_event(&self, timeout: Duration) -> Option<(LibEvent, Vec<u8>)> {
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
    /// Drop notices (`HOST_FN_DROPPED`, `HOST_VALUE_DROPPED`) that arrive
    /// first are stepped over and kept, in order, for `next_event`.
    pub fn call_async(&self, name: &str, args: &[u8]) -> (u32, Vec<u8>) {
        let id = self.start_call(name, args);
        loop {
            let (ev, bytes) = self
                .next_library_event(Duration::from_secs(30))
                .expect("event");
            if ev.kind == 3 || ev.kind == 5 {
                self.pending.lock().unwrap().push_back((ev, bytes));
                continue;
            }
            assert_eq!(ev.kind, EVENT_FINISHED);
            assert_eq!(ev.call, id);
            return (ev.status, bytes);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        unsafe { (self.api.shutdown)() };
    }
}

// ---- byte builders ----

pub fn i64b(v: i64) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}
pub fn strb(s: &str) -> Vec<u8> {
    let mut v = (s.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v
}
pub fn arg(v: Vec<u8>) -> Vec<u8> {
    let mut a = vec![1u8];
    a.extend(v);
    a
}
pub fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}
/// `Outer { name, inner: Inner { label, n }, tags }` in the typed form.
pub fn outer(name: &str, label: &str, n: i64, tags: &[&str]) -> Vec<u8> {
    let mut v = cat(&[strb(name), strb(label), i64b(n)]);
    v.extend((tags.len() as u32).to_le_bytes());
    for t in tags {
        v.extend(strb(t));
    }
    v
}
