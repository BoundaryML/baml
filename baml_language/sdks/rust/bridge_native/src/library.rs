//! Loading a library built by `baml pack --native --shared` and calling it.
//!
//! One [`Library`] per loaded file. It binds the `baml_lib_*` C functions,
//! starts the library, reads `baml_lib_describe` once, and links the SDK's
//! tables (function and type names, generated with the SDK) to the library's
//! ids, which are stable only for one build of the library.
//!
//! Sync calls run `baml_lib_call_sync` on the calling thread. Async calls
//! start with `baml_lib_call` when their future is first polled; one reader
//! thread per library blocks on the library's wake descriptor, takes each
//! finished call with `baml_lib_next_event`, and wakes the future that waits
//! for it through its `Waker`. That works under any executor, and 10,000
//! calls in flight still use one thread. Dropping a future before its call
//! finishes cancels the call (`baml_lib_cancel`), as today's back end does.

#![allow(unsafe_code)]

use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_int,
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Mutex, OnceLock},
    task::{Context, Poll, Waker},
};

use serde_json::Value as Json;

use crate::{
    error::{ArgumentError, DecodeError, Error, SdkError, ThrownValue},
    value::{DescribedTy, Value, decode_dynamic},
    wire::{Reader, Writer},
};

// Return codes and statuses of `baml_lib.h`.
const OK: i32 = 0;
const TOO_SMALL: i32 = 1;
const EMPTY: i32 = 2;
const ALREADY: i32 = 3;

const RETURNED: u32 = 0;
const THREW: u32 = 1;
const PANICKED: u32 = 2;
const EXITED: u32 = 3;
const CANCELLED: u32 = 4;
const TIMED_OUT: u32 = 5;
const REFUSED: u32 = 6;

const TARGET_EXPORT: u32 = 0;

#[repr(C)]
struct Config {
    size: u32,
    workers: u32,
    max_calls: u32,
}

#[repr(C)]
#[derive(Default)]
struct CallResult {
    call: u64,
    status: u32,
    reserved: u32,
    len: u64,
}

#[repr(C)]
#[derive(Default)]
struct Event {
    call: u64,
    kind: u32,
    status: u32,
    len: u64,
}

type InitFn = unsafe extern "C" fn(*const Config, *mut u8, usize, *mut usize) -> i32;
type DescribeFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
type CallFn = unsafe extern "C" fn(u32, u64, *const u8, usize, u64) -> u64;
type CallSyncFn =
    unsafe extern "C" fn(u32, u64, *const u8, usize, u64, *mut u8, usize, *mut CallResult) -> i32;
type TakeFn = unsafe extern "C" fn(u64, *mut u8, usize, *mut usize) -> i32;
type CancelFn = unsafe extern "C" fn(u64) -> i32;
type WakeFdFn = unsafe extern "C" fn() -> i32;
type NextEventFn = unsafe extern "C" fn(*mut Event, *mut u8, usize) -> i32;

/// What a generated SDK knows about its program, as static tables.
#[doc(hidden)]
pub struct Program {
    /// Every function the SDK calls, by the index generated code uses.
    pub functions: &'static [FunctionDecl],
    /// Qualified names of the classes and enums generated code writes
    /// self-describing (tags 10 and 11) or reads back from a thrown value.
    pub types: &'static [&'static str],
}

/// One function the SDK calls.
#[doc(hidden)]
pub struct FunctionDecl {
    /// Qualified name, as `baml_lib_describe` reports it.
    pub name: &'static str,
    /// The signature's shape (see [`shape`]), compared with the library's at
    /// load time: a function whose shape differs is never called, because its
    /// straight-line codec would read the bytes wrongly.
    pub shape: &'static str,
}

/// A class or enum of the loaded library.
pub(crate) struct TypeDef {
    pub(crate) qualified: String,
    pub(crate) kind: TypeKind,
}

pub(crate) enum TypeKind {
    Class(Vec<(String, DescribedTy)>),
    Enum(Vec<String>),
    Other,
}

/// The SDK's tables linked to one library's ids.
pub(crate) struct Linked {
    program: &'static Program,
    functions: Vec<Result<u64, String>>,
    type_ids: Vec<Option<u32>>,
    sdk_types: HashMap<u32, usize>,
    described: Vec<TypeDef>,
    by_name: HashMap<String, u32>,
}

impl Linked {
    fn new(program: &'static Program, describe: &Json) -> Self {
        let mut described = Vec::new();
        let mut by_name = HashMap::new();
        for (index, t) in describe["types"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            let qualified = t["qualified_name"]
                .as_str()
                .or_else(|| t["name"].as_str())
                .unwrap_or("")
                .to_string();
            let kind = match t["kind"].as_str() {
                Some("class") => TypeKind::Class(
                    t["fields"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                        .iter()
                        .map(|f| {
                            (
                                f["name"].as_str().unwrap_or("").to_string(),
                                DescribedTy::parse(&f["type"]),
                            )
                        })
                        .collect(),
                ),
                Some("enum") => TypeKind::Enum(
                    t["variants"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or_default()
                        .iter()
                        .map(|v| v.as_str().unwrap_or("").to_string())
                        .collect(),
                ),
                _ => TypeKind::Other,
            };
            let id = u32::try_from(t["id"].as_u64().unwrap_or(index as u64)).unwrap_or(u32::MAX);
            by_name.insert(qualified.clone(), id);
            if let Some(name) = t["name"].as_str() {
                by_name.entry(name.to_string()).or_insert(id);
            }
            described.push(TypeDef { qualified, kind });
        }

        let type_ids: Vec<Option<u32>> = program
            .types
            .iter()
            .map(|name| by_name.get(*name).copied())
            .collect();
        let sdk_types = type_ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| id.map(|id| (id, index)))
            .collect();

        let mut library_functions: HashMap<&str, &Json> = HashMap::new();
        for f in describe["functions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            if let Some(q) = f["qualified_name"].as_str() {
                library_functions.insert(q, f);
            }
            if let Some(n) = f["name"].as_str() {
                library_functions.entry(n).or_insert(f);
            }
        }
        let mut linked = Self {
            program,
            functions: Vec::new(),
            type_ids,
            sdk_types,
            described,
            by_name,
        };
        linked.functions = program
            .functions
            .iter()
            .map(|decl| {
                let Some(f) = library_functions.get(decl.name) else {
                    return Err(format!(
                        "the library has no function `{}` (it was built from another version of the program)",
                        decl.name
                    ));
                };
                let found = shape::of_function(f, &linked);
                if found != decl.shape {
                    return Err(format!(
                        "the library's `{}` has another signature than this SDK expects \
                         (SDK: {}, library: {found}); regenerate the SDK and repack the library \
                         from the same sources",
                        decl.name, decl.shape
                    ));
                }
                f["id"]
                    .as_u64()
                    .ok_or_else(|| format!("`{}` has no id", decl.name))
            })
            .collect();
        linked
    }

    #[inline]
    pub(crate) fn type_id(&self, index: usize) -> Option<u32> {
        self.type_ids.get(index).copied().flatten()
    }

    pub(crate) fn type_name(&self, index: usize) -> &'static str {
        self.program.types.get(index).copied().unwrap_or("?")
    }

    #[inline]
    pub(crate) fn sdk_type(&self, id: u32) -> Option<usize> {
        self.sdk_types.get(&id).copied()
    }

    pub(crate) fn described(&self, id: u32) -> Option<&TypeDef> {
        self.described.get(id as usize)
    }

    pub(crate) fn described_by_name(&self, name: &str) -> Option<(u32, &TypeDef)> {
        let id = *self.by_name.get(name)?;
        Some((id, self.described.get(id as usize)?))
    }

    fn function(&self, index: usize) -> Result<u64, SdkError> {
        match self.functions.get(index) {
            Some(Ok(id)) => Ok(*id),
            Some(Err(why)) => Err(SdkError::new(why)),
            None => Err(SdkError::new(format!("no function number {index}"))),
        }
    }
}

/// The signature shapes compared at load time. A shape is a compact type
/// string; the generator writes the same string from the BAML types the SDK
/// was generated from. What it covers is what the straight-line codecs rely
/// on: parameter count, order and defaults, each type's structure, union
/// member order, class names with their fields (names and types, four
/// levels deep), enum names with their variants in order.
mod shape {
    use std::fmt::Write as _;

    use serde_json::Value as Json;

    use super::{Linked, TypeKind};
    use crate::value::DescribedTy;

    pub(super) fn of_function(f: &Json, linked: &Linked) -> String {
        let mut out = String::from("(");
        for (i, p) in f["params"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .enumerate()
        {
            if i > 0 {
                out.push(',');
            }
            if p["has_default"].as_bool() == Some(true) {
                out.push('?');
            }
            write_ty(&mut out, &DescribedTy::parse(&p["type"]), linked, 0);
        }
        out.push_str(")->");
        write_ty(&mut out, &DescribedTy::parse(&f["returns"]), linked, 0);
        out
    }

    /// Classes are spelled with their fields the first time they appear at
    /// the top of a signature walk (up to a small depth), so a field change
    /// in a class a function carries shows up in the function's shape.
    fn write_ty(out: &mut String, ty: &DescribedTy, linked: &Linked, depth: usize) {
        match ty {
            DescribedTy::Int => out.push_str("int"),
            DescribedTy::Float => out.push_str("float"),
            DescribedTy::Bool => out.push_str("bool"),
            DescribedTy::Null => out.push_str("null"),
            DescribedTy::String => out.push_str("string"),
            DescribedTy::Bytes => out.push_str("bytes"),
            DescribedTy::BigInt => out.push_str("bigint"),
            DescribedTy::Literal(_) => out.push_str("lit"),
            DescribedTy::Class(id) | DescribedTy::Enum(id) => {
                let def = linked.described(*id);
                let name = def.map_or("?", |d| d.qualified.as_str());
                let _ = write!(out, "{name}");
                if let Some(def) = def {
                    match &def.kind {
                        TypeKind::Class(fields) if depth < 4 => {
                            out.push('{');
                            for (i, (name, fty)) in fields.iter().enumerate() {
                                if i > 0 {
                                    out.push(',');
                                }
                                let _ = write!(out, "{name}:");
                                write_ty(out, fty, linked, depth + 1);
                            }
                            out.push('}');
                        }
                        TypeKind::Enum(variants) => {
                            let _ = write!(out, "#({})", variants.join(","));
                        }
                        _ => {}
                    }
                }
            }
            DescribedTy::Optional(inner) => {
                write_ty(out, inner, linked, depth);
                out.push('?');
            }
            DescribedTy::List(inner) => {
                write_ty(out, inner, linked, depth);
                out.push_str("[]");
            }
            DescribedTy::Map(k, v) => {
                out.push_str("map<");
                write_ty(out, k, linked, depth);
                out.push(',');
                write_ty(out, v, linked, depth);
                out.push('>');
            }
            DescribedTy::Tuple(items) => {
                out.push('(');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_ty(out, item, linked, depth);
                }
                out.push(')');
            }
            DescribedTy::Union(members) => {
                out.push('<');
                for (i, m) in members.iter().enumerate() {
                    if i > 0 {
                        out.push('|');
                    }
                    write_ty(out, m, linked, depth);
                }
                out.push('>');
            }
            DescribedTy::Dynamic => out.push_str("unknown"),
            DescribedTy::Other(kind) => {
                let _ = write!(out, "!{kind}");
            }
        }
    }
}

struct Api {
    call: CallFn,
    call_sync: CallSyncFn,
    take: TakeFn,
    cancel: CancelFn,
    wake_fd: WakeFdFn,
    next_event: NextEventFn,
    stats: DescribeFn,
}

enum Slot {
    Pending(Option<Waker>),
    Done(u32, Vec<u8>),
}

/// One loaded library.
pub struct Library {
    api: Api,
    linked: Linked,
    pending: Mutex<HashMap<u64, Slot>>,
    reader: OnceLock<Result<(), SdkError>>,
    // Never unloaded: the library's I/O thread outlives shutdown, so
    // `dlclose` is unsupported (`baml_lib.h`).
    _lib: libloading::Library,
}

fn symbol<T: Copy>(lib: &libloading::Library, name: &[u8]) -> Result<T, SdkError> {
    // SAFETY: the caller names a `baml_lib_*` symbol with its C signature from
    // `baml_lib.h`.
    unsafe { lib.get::<T>(name) }.map(|s| *s).map_err(|e| {
        SdkError::new(format!(
            "missing symbol {}: {e}",
            String::from_utf8_lossy(name)
        ))
    })
}

impl Library {
    /// Loads the library at `path`, starts it, and links `program` to it.
    pub fn load(path: &Path, program: &'static Program) -> Result<Self, SdkError> {
        // SAFETY: loading a shared library runs its initializers; a library
        // built by `baml pack --native --shared` has none beyond Rust's.
        // `libloading` opens it with RTLD_LOCAL, as `baml_lib.h` asks.
        let lib = unsafe { libloading::Library::new(path) }.map_err(|e| {
            SdkError::new(format!(
                "cannot load the BAML library {}: {e}",
                path.display()
            ))
        })?;
        let init: InitFn = symbol(&lib, b"baml_lib_init")?;
        let describe: DescribeFn = symbol(&lib, b"baml_lib_describe")?;
        let api = Api {
            call: symbol(&lib, b"baml_lib_call")?,
            call_sync: symbol(&lib, b"baml_lib_call_sync")?,
            take: symbol(&lib, b"baml_lib_take")?,
            cancel: symbol(&lib, b"baml_lib_cancel")?,
            wake_fd: symbol(&lib, b"baml_lib_wake_fd")?,
            next_event: symbol(&lib, b"baml_lib_next_event")?,
            stats: symbol(&lib, b"baml_lib_stats")?,
        };
        let config = Config {
            size: u32::try_from(size_of::<Config>()).unwrap_or(0),
            workers: 0,
            max_calls: 0,
        };
        let mut err = vec![0u8; 4096];
        let mut err_len = 0usize;
        // SAFETY: valid config and error buffer for the duration of the call.
        let rc = unsafe {
            init(
                &raw const config,
                err.as_mut_ptr(),
                err.len(),
                &raw mut err_len,
            )
        };
        if rc != OK && rc != ALREADY {
            err.truncate(err_len.min(err.len()));
            return Err(SdkError::new(format!(
                "the BAML library did not start (code {rc}): {}",
                String::from_utf8_lossy(&err)
            )));
        }
        // SAFETY: a null buffer asks for the length.
        let n = unsafe { describe(std::ptr::null_mut(), 0) };
        let mut doc = vec![0u8; n];
        // SAFETY: `doc` holds `n` writable bytes.
        let written = unsafe { describe(doc.as_mut_ptr(), n) };
        doc.truncate(written.min(n));
        let doc: Json = serde_json::from_slice(&doc)
            .map_err(|e| SdkError::new(format!("the BAML library's describe is not JSON: {e}")))?;
        Ok(Self {
            api,
            linked: Linked::new(program, &doc),
            pending: Mutex::new(HashMap::new()),
            reader: OnceLock::new(),
            _lib: lib,
        })
    }

    /// The library's counters as JSON (`calls_in_flight`, ...).
    pub fn stats(&self) -> String {
        // SAFETY: a null buffer asks for the length; then `out` has room.
        let n = unsafe { (self.api.stats)(std::ptr::null_mut(), 0) };
        let mut out = vec![0u8; n];
        // SAFETY: as above.
        let written = unsafe { (self.api.stats)(out.as_mut_ptr(), n) };
        out.truncate(written.min(n));
        String::from_utf8_lossy(&out).into_owned()
    }

    /// Why the SDK's function number `index` cannot be called, if it cannot.
    pub fn function_error(&self, index: usize) -> Option<String> {
        self.linked.function(index).err().map(|e| e.to_string())
    }

    /// Runs a call on the calling thread (`baml_lib_call_sync`).
    #[doc(hidden)]
    pub fn call_sync<T, E>(
        &self,
        function: usize,
        timeout_ms: u64,
        encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        let id = self.linked.function(function)?;
        BUFFERS.with(|cell| {
            // A decoder never calls back into BAML, so the buffers are free
            // here; a fresh pair keeps a nested use correct anyway.
            let mut fresh = Buffers::default();
            let mut borrowed = cell.try_borrow_mut();
            let buffers = match borrowed.as_deref_mut() {
                Ok(b) => b,
                Err(_) => &mut fresh,
            };
            let Buffers { args, out } = buffers;
            {
                let mut w = Writer::new(args, &self.linked);
                encode(&mut w)?;
                w.finish().map_err(|error| ArgumentError {
                    name: String::new(),
                    error,
                })?;
            }
            let mut res = CallResult::default();
            // SAFETY: `args` and `out` are valid for their lengths during the call.
            let rc = unsafe {
                (self.api.call_sync)(
                    TARGET_EXPORT,
                    id,
                    args.as_ptr(),
                    args.len(),
                    timeout_ms,
                    out.as_mut_ptr(),
                    out.len(),
                    &raw mut res,
                )
            };
            let len = usize::try_from(res.len).unwrap_or(usize::MAX);
            match rc {
                OK => self.finish(res.status, &out[..len.min(out.len())], decode, thrown),
                TOO_SMALL => {
                    let mut big = vec![0u8; len];
                    let mut got = 0usize;
                    // SAFETY: `big` holds `len` writable bytes.
                    let rc =
                        unsafe { (self.api.take)(res.call, big.as_mut_ptr(), len, &raw mut got) };
                    if rc != OK {
                        return Err(Error::Sdk(SdkError::new(format!(
                            "baml_lib_take returned {rc}"
                        ))));
                    }
                    big.truncate(got);
                    // Keep the larger buffer for the next call on this thread.
                    let result = self.finish(res.status, &big, decode, thrown);
                    if big.capacity() <= 1 << 20 {
                        big.resize(big.capacity(), 0);
                        *out = big;
                    }
                    result
                }
                rc => Err(Error::Sdk(SdkError::new(format!(
                    "baml_lib_call_sync returned {rc}"
                )))),
            }
        })
    }

    /// Runs a call on the library's workers; the future resolves when the
    /// reader thread sees the call finish. Dropping it cancels the call.
    #[doc(hidden)]
    pub async fn call<T, E>(
        &'static self,
        function: usize,
        timeout_ms: u64,
        encode: impl FnOnce(&mut Writer<'_>) -> Result<(), ArgumentError>,
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        let id = self.linked.function(function)?;
        let mut args = Vec::new();
        {
            let mut w = Writer::new(&mut args, &self.linked);
            encode(&mut w)?;
            w.finish().map_err(|error| ArgumentError {
                name: String::new(),
                error,
            })?;
        }
        self.start_reader()?;
        let (status, bytes) = CallFuture {
            library: self,
            target: id,
            args,
            timeout_ms,
            call: None,
        }
        .await?;
        self.finish(status, &bytes, decode, thrown)
    }

    fn start_reader(&'static self) -> Result<(), SdkError> {
        self.reader
            .get_or_init(|| {
                // SAFETY: plain query.
                let fd = unsafe { (self.api.wake_fd)() };
                if fd < 0 {
                    return Err(SdkError::new("the BAML library has no wake descriptor"));
                }
                std::thread::Builder::new()
                    .name("baml-native-events".to_string())
                    .spawn(move || self.read_events(fd))
                    .map(|_| ())
                    .map_err(|e| SdkError::new(format!("cannot start the event thread: {e}")))
            })
            .clone()
    }

    /// The reader thread: wait until the wake descriptor is readable, then
    /// take every queued event and wake the future of its call.
    fn read_events(&self, fd: c_int) {
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            loop {
                let mut ev = Event::default();
                // SAFETY: `buf` is valid for its length.
                let rc = unsafe { (self.api.next_event)(&raw mut ev, buf.as_mut_ptr(), buf.len()) };
                match rc {
                    OK => {
                        let len = usize::try_from(ev.len).unwrap_or(0).min(buf.len());
                        self.deliver(ev.call, ev.status, buf[..len].to_vec());
                    }
                    TOO_SMALL => buf.resize(usize::try_from(ev.len).unwrap_or(0), 0),
                    EMPTY => break,
                    _ => return,
                }
            }
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid pollfd.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, -1) };
            if rc < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            if pfd.revents & (libc::POLLNVAL | libc::POLLERR) != 0 {
                // Shut down: the descriptor was closed.
                return;
            }
        }
    }

    fn deliver(&self, call: u64, status: u32, bytes: Vec<u8>) {
        let waker = {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            match pending.get_mut(&call) {
                Some(slot @ Slot::Pending(_)) => {
                    match std::mem::replace(slot, Slot::Done(status, bytes)) {
                        Slot::Pending(waker) => waker,
                        Slot::Done(..) => None,
                    }
                }
                // Cancelled by drop, or not ours.
                _ => None,
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn finish<T, E>(
        &self,
        status: u32,
        bytes: &[u8],
        decode: impl FnOnce(&mut Reader<'_>) -> Result<T, DecodeError>,
        thrown: impl FnOnce(&mut Reader<'_>) -> Result<Option<E>, DecodeError>,
    ) -> Result<T, Error<E>> {
        match status {
            RETURNED => {
                let mut r = Reader::new(bytes, &self.linked);
                let value = decode(&mut r)?;
                r.finish()?;
                Ok(value)
            }
            THREW => {
                let value = self.dynamic(bytes);
                let mut r = Reader::new(bytes, &self.linked);
                match thrown(&mut r) {
                    Ok(Some(e)) if r.finish().is_ok() => Err(Error::Thrown {
                        value: Box::new(e),
                        trace: Vec::new(),
                        thrown: ThrownValue::new(value),
                    }),
                    _ => Err(Error::Runtime {
                        class_name: value.class_name().map(str::to_string),
                        message: value.message(),
                        trace: Vec::new(),
                        thrown: ThrownValue::new(value),
                    }),
                }
            }
            PANICKED => {
                let value = self.dynamic(bytes);
                Err(Error::Panic {
                    class_name: value.class_name().map(str::to_string),
                    message: value.message(),
                    trace: Vec::new(),
                    thrown: ThrownValue::new(value),
                })
            }
            EXITED => {
                let mut r = Reader::new(bytes, &self.linked);
                let code = r.i64().unwrap_or(1);
                // Today's back end ends the process on `baml.sys.exit` too.
                #[allow(clippy::exit, clippy::cast_possible_truncation)]
                std::process::exit(code as i32)
            }
            CANCELLED => Err(Error::Panic {
                class_name: Some("baml.panics.Cancelled".to_string()),
                message: "the call was cancelled".to_string(),
                trace: Vec::new(),
                thrown: ThrownValue::new(Value::Null),
            }),
            TIMED_OUT => Err(Error::Panic {
                class_name: Some("baml.panics.Timeout".to_string()),
                message: "the call ran out of time".to_string(),
                trace: Vec::new(),
                thrown: ThrownValue::new(Value::Null),
            }),
            REFUSED => Err(Error::Refused {
                message: String::from_utf8_lossy(bytes).into_owned(),
            }),
            other => Err(Error::Sdk(SdkError::new(format!(
                "unknown call status {other}"
            )))),
        }
    }

    fn dynamic(&self, bytes: &[u8]) -> Value {
        let mut r = Reader::new(bytes, &self.linked);
        decode_dynamic(&mut r).unwrap_or_else(|e| Value::String(format!("<undecodable: {e}>")))
    }
}

#[derive(Default)]
struct Buffers {
    args: Vec<u8>,
    out: Vec<u8>,
}

thread_local! {
    static BUFFERS: RefCell<Buffers> = RefCell::new(Buffers {
        args: Vec::with_capacity(4096),
        out: vec![0u8; 16 * 1024],
    });
}

/// The future of one async call. The call starts on the first poll.
struct CallFuture {
    library: &'static Library,
    target: u64,
    args: Vec<u8>,
    timeout_ms: u64,
    call: Option<u64>,
}

impl Future for CallFuture {
    type Output = Result<(u32, Vec<u8>), SdkError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let library = self.library;
        let mut pending = library
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(call) = self.call else {
            // Start under the lock, so the reader thread cannot see the
            // call finish before its slot exists.
            // SAFETY: `args` is valid for its length during the call.
            let call = unsafe {
                (library.api.call)(
                    TARGET_EXPORT,
                    self.target,
                    self.args.as_ptr(),
                    self.args.len(),
                    self.timeout_ms,
                )
            };
            if call == 0 {
                return Poll::Ready(Err(SdkError::new("the BAML library is not running")));
            }
            pending.insert(call, Slot::Pending(Some(cx.waker().clone())));
            drop(pending);
            self.call = Some(call);
            self.args = Vec::new();
            return Poll::Pending;
        };
        match pending.get_mut(&call) {
            Some(Slot::Pending(waker)) => {
                match waker {
                    Some(w) if w.will_wake(cx.waker()) => {}
                    _ => *waker = Some(cx.waker().clone()),
                }
                Poll::Pending
            }
            Some(Slot::Done(..)) => {
                let Some(Slot::Done(status, bytes)) = pending.remove(&call) else {
                    unreachable!("matched a finished slot above");
                };
                drop(pending);
                self.call = None;
                Poll::Ready(Ok((status, bytes)))
            }
            None => Poll::Ready(Err(SdkError::new("the call's result was lost"))),
        }
    }
}

impl Drop for CallFuture {
    fn drop(&mut self) {
        let Some(call) = self.call else { return };
        let was_pending = {
            let mut pending = self
                .library
                .pending
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            matches!(pending.remove(&call), Some(Slot::Pending(_)))
        };
        if was_pending {
            // SAFETY: plain call; an already finished call returns
            // BAML_LIB_UNKNOWN_CALL, which is fine.
            unsafe {
                (self.library.api.cancel)(call);
            }
        }
    }
}

/// The library a generated SDK calls, loaded on first use.
#[doc(hidden)]
pub struct LibrarySlot {
    program: &'static Program,
    /// File name stem: `baml_sdk` → `libbaml_sdk.dylib` / `.so`, `baml_sdk.dll`.
    stem: &'static str,
    /// Environment variable naming the library path.
    env: &'static str,
    path: Mutex<Option<PathBuf>>,
    library: OnceLock<Result<Library, SdkError>>,
}

impl LibrarySlot {
    pub const fn new(program: &'static Program, stem: &'static str, env: &'static str) -> Self {
        Self {
            program,
            stem,
            env,
            path: Mutex::new(None),
            library: OnceLock::new(),
        }
    }

    /// The loaded library, loading it on first use.
    #[inline]
    pub fn get(&'static self) -> Result<&'static Library, SdkError> {
        match self.library.get_or_init(|| self.load()) {
            Ok(library) => Ok(library),
            Err(e) => Err(e.clone()),
        }
    }

    /// Loads the library from `path`. Fails when a library is already loaded
    /// from another path.
    pub fn init_with_path(&'static self, path: &Path) -> Result<(), SdkError> {
        *self
            .path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path.to_path_buf());
        self.get().map(|_| ())
    }

    /// Where the library is looked for: the path given to
    /// [`init_with_path`](Self::init_with_path), else the environment
    /// variable, else the library's file name next to the executable.
    pub fn path(&self) -> PathBuf {
        if let Some(p) = self
            .path
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return p;
        }
        if let Some(p) = std::env::var_os(self.env) {
            return PathBuf::from(p);
        }
        let file = if cfg!(target_os = "macos") {
            format!("lib{}.dylib", self.stem)
        } else if cfg!(windows) {
            format!("{}.dll", self.stem)
        } else {
            format!("lib{}.so", self.stem)
        };
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .unwrap_or_default()
            .join(file)
    }

    fn load(&self) -> Result<Library, SdkError> {
        Library::load(&self.path(), self.program)
    }
}
