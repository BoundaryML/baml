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
pub const EXITED: u32 = 3;
pub const CANCELLED: u32 = 4;
pub const TIMED_OUT: u32 = 5;
pub const REFUSED: u32 = 6;
pub const OK: i32 = 0;
pub const TOO_SMALL: i32 = 1;
pub const EMPTY: i32 = 2;
pub const ALREADY: i32 = 3;
pub const UNKNOWN_CALL: i32 = 4;
pub const UNKNOWN_HANDLE: i32 = 5;
pub const HOST_CALL: i32 = 6;
pub const EVENT_FINISHED: u32 = 1;
pub const EVENT_HOST_CALL: u32 = 2;
pub const EVENT_HOST_FN_DROPPED: u32 = 3;
pub const EVENT_UNHANDLED: u32 = 4;
pub const EVENT_HOST_VALUE_DROPPED: u32 = 5;

pub const SLOT_NULL: u8 = 0;
pub const SLOT_BOOL: u8 = 1;
pub const SLOT_INT: u8 = 2;
pub const SLOT_FLOAT: u8 = 3;
pub const SLOT_STRING: u8 = 4;
pub const SLOT_BYTES: u8 = 5;
pub const SLOT_BIGINT: u8 = 6;
pub const SLOT_ENUM: u8 = 7;
pub const SLOT_UNLISTED_ENUM: u8 = 8;
pub const SLOT_HANDLE: u8 = 9;
pub const SLOT_REF_HANDLE: u8 = 10;
pub const SLOT_HOST_FUNCTION: u8 = 11;
pub const SLOT_HOST_VALUE: u8 = 12;
pub const SLOT_TYPE: u8 = 13;
pub const SLOT_OMITTED: u8 = 14;
pub const SLOT_PANIC_RECORD: u8 = 15;

pub const KIND_FUNCTION: u8 = 0;
pub const KIND_FUTURE: u8 = 1;
pub const KIND_OBJECT: u8 = 2;
pub const KIND_INSTANCE: u8 = 3;
pub const KIND_LIST: u8 = 4;
pub const KIND_MAP: u8 = 5;
pub const KIND_TUPLE: u8 = 6;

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

pub fn use_fixture(name: &'static str) {
    let _ = FIXTURE.set(name);
}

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
        let out_dir = crate::tmpdirs::run_dir(&std::env::temp_dir(), "bex2-boundary-skel-");
        let out = out_dir.join(if cfg!(target_os = "macos") {
            "libskel.dylib"
        } else {
            "libskel.so"
        });
        let st = Command::new(&cli)
            .args(["build", "--shared", "--file"])
            .arg(&fixture)
            .arg("-o")
            .arg(&out)
            .arg("--boundary-lib")
            .arg(&boundary)
            .arg("--std-lib-dir")
            .arg(&std_dir)
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("CI", "true")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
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

pub struct Session {
    pub api: Api,
    pub ids: std::collections::HashMap<String, u64>,
    pub describe: serde_json::Value,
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

    pub fn type_id(&self, name: &str) -> u32 {
        self.describe["types"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["qualified_name"] == name || t["name"] == name)
            .unwrap_or_else(|| panic!("no type `{name}`"))["id"]
            .as_u64()
            .unwrap() as u32
    }

    #[allow(clippy::unused_self)]
    pub fn take_staged(&self, take_id: u64, needed: usize) -> Vec<u8> {
        let take: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize) -> i32> =
            unsafe { lib().get(b"baml_lib_take").unwrap() };
        let mut buf = vec![0u8; needed];
        let mut got = 0usize;
        let rc = unsafe { take(take_id, buf.as_mut_ptr(), buf.len(), &raw mut got) };
        assert_eq!(rc, OK);
        assert_eq!(got, needed);
        buf
    }

    #[allow(clippy::unused_self)]
    pub fn alloc(&self, type_id: u32, payload: &[u8]) -> u64 {
        let f: Symbol<'_, unsafe extern "C" fn(u32, *const u8, usize, *mut u64) -> i32> =
            unsafe { lib().get(b"baml_lib_alloc").unwrap() };
        let mut h = 0u64;
        let rc = unsafe { f(type_id, payload.as_ptr(), payload.len(), &raw mut h) };
        assert_eq!(rc, OK, "alloc type_id={type_id} failed rc={rc}");
        h
    }

    #[allow(clippy::unused_self)]
    pub fn alloc_typed(&self, type_json: &str, payload: &[u8]) -> u64 {
        let f: Symbol<
            '_,
            unsafe extern "C" fn(*const u8, usize, *const u8, usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_alloc_typed").unwrap() };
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

    #[allow(clippy::unused_self)]
    pub fn release(&self, handle: u64) -> i32 {
        let f: Symbol<'_, unsafe extern "C" fn(u64) -> i32> =
            unsafe { lib().get(b"baml_lib_release").unwrap() };
        unsafe { f(handle) }
    }

    pub fn field_get(&self, handle: u64, type_id: u32, idx: u32) -> Vec<u8> {
        let f: Symbol<
            '_,
            unsafe extern "C" fn(u64, u32, u32, *mut u8, usize, *mut usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_field_get").unwrap() };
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

    #[allow(clippy::unused_self)]
    pub fn list_len(&self, handle: u64) -> u64 {
        let f: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
            unsafe { lib().get(b"baml_lib_list_len").unwrap() };
        let mut len = 0u64;
        let rc = unsafe { f(handle, &raw mut len) };
        assert_eq!(rc, OK, "list_len failed rc={rc}");
        len
    }

    pub fn list_get(&self, handle: u64, idx: u64) -> Vec<u8> {
        let f: Symbol<
            '_,
            unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_list_get").unwrap() };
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

    pub fn map_entries(&self, handle: u64) -> Vec<u8> {
        let f: Symbol<'_, unsafe extern "C" fn(u64, *mut u8, usize, *mut usize, *mut u64) -> i32> =
            unsafe { lib().get(b"baml_lib_map_entries").unwrap() };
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

    #[allow(clippy::unused_self)]
    pub fn tuple_len(&self, handle: u64) -> u64 {
        let f: Symbol<'_, unsafe extern "C" fn(u64, *mut u64) -> i32> =
            unsafe { lib().get(b"baml_lib_tuple_len").unwrap() };
        let mut len = 0u64;
        let rc = unsafe { f(handle, &raw mut len) };
        assert_eq!(rc, OK, "tuple_len failed rc={rc}");
        len
    }

    pub fn tuple_get(&self, handle: u64, idx: u64) -> Vec<u8> {
        let f: Symbol<
            '_,
            unsafe extern "C" fn(u64, u64, *mut u8, usize, *mut usize, *mut u64) -> i32,
        > = unsafe { lib().get(b"baml_lib_tuple_get").unwrap() };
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

    pub fn next_event(&self, timeout: Duration) -> Option<(LibEvent, Vec<u8>)> {
        if let Some(ev) = self.pending.lock().unwrap().pop_front() {
            return Some(ev);
        }
        self.next_library_event(timeout)
    }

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

pub fn no_args() -> Vec<u8> {
    0u32.to_le_bytes().to_vec()
}

pub fn args_of(slots: &[Vec<u8>]) -> Vec<u8> {
    let mut v = (slots.len() as u32).to_le_bytes().to_vec();
    for s in slots {
        v.extend_from_slice(s);
    }
    v
}

pub fn slot_null() -> Vec<u8> {
    vec![SLOT_NULL]
}

pub fn slot_bool(b: bool) -> Vec<u8> {
    vec![SLOT_BOOL, u8::from(b)]
}

pub fn slot_int(v: i64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(SLOT_INT);
    out.extend_from_slice(&v.to_le_bytes());
    out
}

pub fn slot_float(v: f64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(SLOT_FLOAT);
    out.extend_from_slice(&v.to_bits().to_le_bytes());
    out
}

pub fn slot_str(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + s.len());
    out.push(SLOT_STRING);
    out.extend_from_slice(&(s.len() as u32).to_le_bytes());
    out.extend_from_slice(s.as_bytes());
    out
}

pub fn slot_bytes(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + b.len());
    out.push(SLOT_BYTES);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
    out
}

pub fn slot_bigint(neg: bool, mag: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(6 + mag.len());
    out.push(SLOT_BIGINT);
    out.push(u8::from(neg));
    out.extend_from_slice(&(mag.len() as u32).to_le_bytes());
    out.extend_from_slice(mag);
    out
}

pub fn slot_enum(type_id: u32, variant_idx: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(SLOT_ENUM);
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&variant_idx.to_le_bytes());
    out
}

pub fn slot_handle(h: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(SLOT_HANDLE);
    out.extend_from_slice(&h.to_le_bytes());
    out
}

pub fn slot_host_fn(id: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(SLOT_HOST_FUNCTION);
    out.extend_from_slice(&id.to_le_bytes());
    out
}

pub fn slot_host_value(token: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(9);
    out.push(SLOT_HOST_VALUE);
    out.extend_from_slice(&token.to_le_bytes());
    out
}

pub fn slot_omitted() -> Vec<u8> {
    vec![SLOT_OMITTED]
}

pub fn read_ref_handle(b: &[u8]) -> (u64, u8, u32) {
    assert!(
        b.len() >= 14 && b[0] == SLOT_REF_HANDLE,
        "expected SLOT_REF_HANDLE, got {b:?}"
    );
    let h = u64::from_le_bytes(b[1..9].try_into().unwrap());
    let kind = b[9];
    let tid = u32::from_le_bytes(b[10..14].try_into().unwrap());
    (h, kind, tid)
}

pub fn read_slot_int(b: &[u8]) -> i64 {
    assert_eq!(b.len(), 9, "expected 9-byte SLOT_INT, got {b:?}");
    assert_eq!(b[0], SLOT_INT, "expected SLOT_INT, got {b:?}");
    i64::from_le_bytes(b[1..9].try_into().unwrap())
}

pub fn read_slot_str(b: &[u8]) -> &str {
    assert!(
        b.len() >= 5 && b[0] == SLOT_STRING,
        "expected SLOT_STRING, got {b:?}"
    );
    let len = u32::from_le_bytes(b[1..5].try_into().unwrap()) as usize;
    assert_eq!(b.len(), 5 + len);
    std::str::from_utf8(&b[5..]).unwrap()
}

pub fn i64b(v: i64) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}
pub fn strb(s: &str) -> Vec<u8> {
    let mut v = (s.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(s.as_bytes());
    v
}
pub fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}
